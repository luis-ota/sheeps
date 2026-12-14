//! Edge composition: typed routes, authentication and durable acceptance.
//!
//! No route runs a shell, reads a host file, approves by token or starts a run
//! inline. `202` exists only after the delivery commits; the run is born
//! later, in the durable queue.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::OptionalExtension;
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::model::{ActorId, HumanId, IdempotencyKey, NewRun, RunTrigger};
use sheeps_core::ports::{Clock, UlidIdGenerator};
use sheeps_core::secret::SecretValue;
use sheeps_core::service::{DomainService, RunCreation};
use sheeps_store::DomainStore;
use tokio::net::TcpStream;
use tokio::sync::broadcast;

use crate::auth::{Principal, TokenRegistry, require_workspace};
use crate::automation::{AutomationRegistry, json_depth_ok};
use crate::crypto::{constant_time_eq, token_hash};
use crate::error::{ServerError, ServerResult};
use crate::hooks::{HookRegistry, VerifiedHook};
use crate::http::{Headers, Request, Response};
use crate::runtime::SystemClock;
use crate::store::approvals::{ApprovalDecision, ApprovalRecord, HumanPrincipal};
use crate::store::audit::{self, AuditDecision, AuditEntry};
use crate::store::queue::{self, NewWorkItem};
use crate::store::{ServerStore, Table, deliveries, new_id, now_ms, wake};

/// Edge and worker configuration.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// Worker identity in the lease.
    pub worker_id: String,
    /// Work item lease TTL.
    pub lease_ttl_ms: i64,
    /// Default gate TTL.
    pub approval_ttl_ms: i64,
    /// Enables the loopback human decision route. Off by default: a gate is
    /// decided only when the composition root opts in explicitly.
    pub allow_local_approvals: bool,
    /// Items materialized per tick.
    pub tick_limit: u32,
    /// Broadcast ring buffer capacity for live SSE subscribers.
    pub sse_broadcast_capacity: usize,
    /// SSE heartbeat comment interval in milliseconds.
    pub sse_heartbeat_ms: u64,
    /// SSE idle connection close timeout in milliseconds.
    pub sse_idle_timeout_ms: u64,
    /// Maximum sequence lag behind head before returning `E_CURSOR_EXPIRED`
    /// (`0` disables the count-based retention check).
    pub sse_retention_window: i64,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            worker_id: "worker-1".to_owned(),
            lease_ttl_ms: 30_000,
            approval_ttl_ms: 15 * 60_000,
            allow_local_approvals: false,
            tick_limit: 50,
            sse_broadcast_capacity: 256,
            sse_heartbeat_ms: 15_000,
            sse_idle_timeout_ms: 300_000,
            sse_retention_window: 10_000,
        }
    }
}

/// Listener exposure policy.
///
/// The default is loopback-only. A non-loopback bind is refused
/// unless an operator credential is supplied; signed hook ingress remains
/// reachable remotely, while management routes require the operator bearer
/// token. The local approval route is always loopback-only.
#[derive(Clone, Default)]
pub enum ListenerPolicy {
    /// Only loopback binds and peers are accepted.
    #[default]
    LoopbackOnly,
    /// Allows a non-loopback bind and protects management routes with a token.
    OperatorToken(SecretValue),
}

impl std::fmt::Debug for ListenerPolicy {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LoopbackOnly => formatter.write_str("LoopbackOnly"),
            Self::OperatorToken(_) => formatter.write_str("OperatorToken([REDACTED])"),
        }
    }
}

impl ListenerPolicy {
    fn validate_bind(&self, address: std::net::SocketAddr) -> ServerResult<()> {
        if !address.ip().is_loopback() && matches!(self, Self::LoopbackOnly) {
            return Err(ServerError::BadRequest(
                "non-loopback listener requires an operator credential",
            ));
        }
        Ok(())
    }

    fn permits(&self, request: &Request) -> bool {
        if request.loopback {
            return true;
        }
        match self {
            Self::LoopbackOnly => false,
            Self::OperatorToken(token) => {
                // Hook ingress has its own HMAC credential. Every other route
                // requires the operator bearer token from a non-loopback peer.
                request.path.starts_with("/v1/hooks/")
                    || request.headers.get("authorization").is_some_and(|header| {
                        let provided = header
                            .strip_prefix("Bearer ")
                            .or_else(|| header.strip_prefix("bearer "))
                            .unwrap_or("")
                            .trim();
                        !provided.is_empty()
                            && provided.len() <= 512
                            && !provided.chars().any(char::is_control)
                            && constant_time_eq(
                                token_hash(provided).as_bytes(),
                                token_hash(token.expose()).as_bytes(),
                            )
                    })
            }
        }
    }

    fn permits_with_tokens(&self, tokens: &TokenRegistry, request: &Request) -> bool {
        if self.permits(request) {
            return true;
        }
        matches!(self, Self::OperatorToken(_))
            && is_workspace_token_route(request)
            && tokens
                .authenticate(request.headers.get("authorization"))
                .is_ok()
    }
}

fn is_healthz(request: &Request) -> bool {
    request.method == "GET" && request.path.trim_end_matches('/') == "/healthz"
}

fn is_workspace_token_route(request: &Request) -> bool {
    let segments: Vec<&str> = request
        .path
        .trim_start_matches('/')
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    match request.method.as_str() {
        "GET" => matches!(
            segments.as_slice(),
            ["v1", "deliveries", _]
                | ["v1", "events"]
                | ["v1", "events", "stream"]
                | ["v1", "approvals"]
                | ["v1", "runs", _]
                | ["v1", "runs", _, "events"]
                | ["v1", "runs", _, "result"]
        ),
        "POST" => matches!(
            segments.as_slice(),
            ["v1", "runs"] | ["v1", "runs", _, "cancel"]
        ),
        _ => false,
    }
}

/// Event broadcast to live SSE subscribers.
#[derive(Debug, Clone)]
pub struct StreamEvent {
    /// Owning workspace.
    pub workspace_id: String,
    /// Per-workspace sequence number.
    pub seq: i64,
    /// Event id.
    pub event_id: String,
    /// Event kind.
    pub kind: String,
    /// Originating aggregate id (e.g. `run_id`).
    pub aggregate_id: String,
    /// Redacted JSON payload.
    pub payload: serde_json::Value,
    /// Occurrence timestamp in milliseconds.
    pub occurred_at_ms: i64,
}

impl StreamEvent {
    /// Encodes the event as an SSE frame (`id: <ws>:<seq>`, `event:`, `data:`).
    pub fn to_sse_bytes(&self) -> Vec<u8> {
        let data = serde_json::json!({
            "seq": self.seq,
            "event_id": &self.event_id,
            "kind": &self.kind,
            "aggregate_id": &self.aggregate_id,
            "payload": &self.payload,
            "occurred_at_ms": self.occurred_at_ms,
        });
        crate::http::format_sse_event(&self.workspace_id, self.seq, &self.kind, &data)
    }
}

/// Shared edge state.
pub struct ServerState {
    pub(crate) store: Mutex<ServerStore>,
    pub(crate) hooks: HookRegistry,
    pub(crate) tokens: TokenRegistry,
    pub(crate) automations: AutomationRegistry,
    pub(crate) sheep: crate::runtime::SheepRegistry,
    pub(crate) config: ServerConfig,
    pub(crate) events_tx: broadcast::Sender<StreamEvent>,
}

impl std::fmt::Debug for ServerState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ServerState")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

/// Receipt returned by an accepted webhook.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WebhookReceipt {
    /// Delivery id.
    pub delivery_id: String,
    /// Status (`accepted`).
    pub status: &'static str,
    /// Idempotent replay.
    pub duplicate: bool,
}

impl ServerState {
    /// Builds the edge with an already open store.
    pub fn new(
        store: ServerStore,
        hooks: HookRegistry,
        tokens: TokenRegistry,
        automations: AutomationRegistry,
        sheep: crate::runtime::SheepRegistry,
        config: ServerConfig,
    ) -> Self {
        let (events_tx, _) = broadcast::channel(config.sse_broadcast_capacity.max(1));
        Self {
            store: Mutex::new(store),
            hooks,
            tokens,
            automations,
            sheep,
            config,
            events_tx,
        }
    }

    /// Broadcasts an already committed event to live SSE subscribers.
    pub fn broadcast_event(&self, event: StreamEvent) {
        let _ = self.events_tx.send(event);
    }

    /// Publishes an event to `automation_events` and broadcasts it to live SSE
    /// subscribers.
    pub fn publish_event(
        &self,
        workspace_id: &str,
        kind: &str,
        aggregate_id: &str,
        payload: &serde_json::Value,
        occurred_at_ms: i64,
    ) -> ServerResult<wake::PublishedEvent> {
        let published = {
            let mut store = self.lock_store()?;
            wake::publish(
                &mut store,
                wake::EventInput {
                    workspace_id,
                    kind,
                    aggregate_id,
                    payload,
                    occurred_at_ms,
                },
                &[],
            )?
        };
        self.broadcast_event(StreamEvent {
            workspace_id: workspace_id.to_owned(),
            seq: published.workspace_seq,
            event_id: published.event_id.clone(),
            kind: kind.to_owned(),
            aggregate_id: aggregate_id.to_owned(),
            payload: payload.clone(),
            occurred_at_ms,
        });
        Ok(published)
    }

    pub(crate) fn lock_store(&self) -> ServerResult<std::sync::MutexGuard<'_, ServerStore>> {
        self.store.lock().map_err(|_| ServerError::Unavailable)
    }

    /// Runs an operation on the single writer connection.
    ///
    /// Kept for in-process composition code. [`crate::StoreCoordinator`] uses
    /// the same writer through `lock_store`, so run creation and edge state
    /// share one commit path.
    pub fn with_store<R>(&self, operation: impl FnOnce(&mut ServerStore) -> R) -> ServerResult<R> {
        let mut store = self.lock_store()?;
        Ok(operation(&mut store))
    }

    /// Webhook acceptance: verification, JSON, idempotency and commit.
    pub fn accept_webhook(
        &self,
        hook_id: &str,
        headers: &Headers,
        raw_body: &[u8],
        now_ms: i64,
    ) -> ServerResult<WebhookReceipt> {
        if !headers
            .get("content-type")
            .map(|value| {
                let value = value.to_ascii_lowercase();
                value == "application/json" || value.starts_with("application/json;")
            })
            .unwrap_or(false)
        {
            return Err(ServerError::UnsupportedMediaType);
        }
        let verified = match crate::hooks::verify(&self.hooks, hook_id, headers, raw_body, now_ms) {
            Ok(verified) => verified,
            Err(error) => {
                self.audit_rejection(hook_id, &error, now_ms);
                return Err(error);
            }
        };
        let value: serde_json::Value = serde_json::from_slice(raw_body)
            .map_err(|_| ServerError::BadRequest("invalid json body"))?;
        if !json_depth_ok(&value, 16) {
            return Err(ServerError::BadRequest("json limits exceeded"));
        }
        let receipt = self.persist_delivery(&verified, raw_body.len(), now_ms)?;
        Ok(receipt)
    }

    fn persist_delivery(
        &self,
        verified: &VerifiedHook,
        body_len: usize,
        now_ms: i64,
    ) -> ServerResult<WebhookReceipt> {
        let mut store = self.lock_store()?;
        let acceptance = deliveries::accept(
            &mut store,
            deliveries::NewDelivery {
                workspace_id: &verified.workspace_id,
                hook_id: &verified.hook_id,
                event: &verified.event,
                idempotency_key: &verified.idempotency_key,
                body_sha256: &verified.body_sha256,
                body_len,
                received_at_ms: now_ms,
                expires_at_ms: now_ms + 7 * 86_400_000,
            },
        )?;
        Ok(match acceptance {
            deliveries::DeliveryAcceptance::Created(record) => WebhookReceipt {
                delivery_id: record.delivery_id,
                status: "accepted",
                duplicate: false,
            },
            deliveries::DeliveryAcceptance::Duplicate(record) => WebhookReceipt {
                delivery_id: record.delivery_id,
                status: "accepted",
                duplicate: true,
            },
        })
    }

    fn audit_rejection(&self, hook_id: &str, error: &ServerError, now_ms: i64) {
        let Some(hook) = self.hooks.get(hook_id) else {
            return;
        };
        let Ok(mut store) = self.lock_store() else {
            return;
        };
        let Ok(tx) = store.transaction() else {
            return;
        };
        let detail = serde_json::json!({"code": error.code()});
        let _ = crate::store::audit::append(
            &tx,
            crate::store::audit::AuditEntry {
                workspace_id: &hook.workspace_id,
                actor: &format!("hook:{hook_id}"),
                action: "webhook.rejected",
                decision: crate::store::audit::AuditDecision::Denied,
                object_kind: "hook",
                object_id: hook_id,
                reason_code: Some(error.code()),
                detail: &detail,
                occurred_at_ms: now_ms,
            },
        );
        let _ = tx.commit();
    }

    /// Decides a gate only when the principal is a local human.
    pub fn decide_approval(
        &self,
        principal: &Principal,
        approval_id: &str,
        decision: ApprovalDecision,
        reason: &str,
        now_ms: i64,
    ) -> ServerResult<ApprovalRecord> {
        match principal {
            Principal::Human(human) => {
                let mut store = self.lock_store()?;
                crate::store::approvals::decide(
                    &mut store,
                    human,
                    approval_id,
                    decision,
                    reason,
                    now_ms,
                )
            }
            _ => {
                self.audit_principal_denial(principal, "approval.decided", approval_id, now_ms);
                Err(ServerError::ApprovalHumanOnly)
            }
        }
    }

    fn audit_principal_denial(
        &self,
        principal: &Principal,
        action: &str,
        object_id: &str,
        now_ms: i64,
    ) {
        let Some(workspace) = principal.workspace_id() else {
            return;
        };
        let Ok(mut store) = self.lock_store() else {
            return;
        };
        let Ok(tx) = store.transaction() else {
            return;
        };
        let detail = serde_json::json!({"principal": principal.actor()});
        let _ = crate::store::audit::append(
            &tx,
            crate::store::audit::AuditEntry {
                workspace_id: workspace,
                actor: &principal.actor(),
                action,
                decision: crate::store::audit::AuditDecision::Denied,
                object_kind: "approval",
                object_id,
                reason_code: Some("approval_human_only"),
                detail: &detail,
                occurred_at_ms: now_ms,
            },
        );
        let _ = tx.commit();
    }

    /// Routes an already framed HTTP request.
    pub fn handle_http(&self, request: &Request, now_ms: i64) -> Response {
        let request_id = request
            .headers
            .get("x-request-id")
            .filter(|value| {
                !value.is_empty()
                    && value.len() <= 128
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            })
            .map(str::to_owned)
            .unwrap_or_else(|| new_id("req_"));
        let mut response = match self.route(request, now_ms) {
            Ok(response) => response,
            Err(error) => {
                tracing::debug!(code = error.code(), request_id, "request rejected");
                Response::error(&error, &request_id)
            }
        };
        response
            .headers
            .push(("X-Request-Id".to_owned(), request_id));
        response
    }

    fn route(&self, request: &Request, now_ms: i64) -> ServerResult<Response> {
        let segments: Vec<&str> = request
            .path
            .trim_start_matches('/')
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        match (request.method.as_str(), segments.as_slice()) {
            ("GET", ["healthz"]) => Ok(Response::text(200, "ok")),
            ("GET", ["readyz"]) => {
                if !request.loopback {
                    return Err(ServerError::NotFound("readyz"));
                }
                let store = self.lock_store()?;
                store.ping()?;
                Ok(Response::text(200, "ready"))
            }
            ("POST", ["v1", "hooks", hook_id]) => {
                if !request.query.is_empty() {
                    return Err(ServerError::BadRequest("query not allowed"));
                }
                let receipt =
                    self.accept_webhook(hook_id, &request.headers, &request.body, now_ms)?;
                let status = if receipt.duplicate { 200 } else { 202 };
                let mut response = Response::json(status, &serde_json::to_value(&receipt)?);
                response.headers.push((
                    "Location".to_owned(),
                    format!("/v1/deliveries/{id}", id = receipt.delivery_id),
                ));
                Ok(response)
            }
            ("GET", ["v1", "deliveries", delivery_id]) => {
                let principal = self
                    .tokens
                    .authenticate(request.headers.get("authorization"))?;
                principal.require_read()?;
                let store = self.lock_store()?;
                let record = deliveries::get(&store, delivery_id)?
                    .ok_or(ServerError::NotFound("delivery"))?;
                require_workspace(&principal, &record.workspace_id)?;
                Ok(Response::json(200, &serde_json::to_value(&record)?))
            }
            ("GET", ["v1", "events"]) => {
                let principal = self
                    .tokens
                    .authenticate(request.headers.get("authorization"))?;
                principal.require_read()?;
                let workspace = principal
                    .workspace_id()
                    .ok_or(ServerError::WorkspaceMismatch)?;
                let after = parse_after(&request.query)?;
                let store = self.lock_store()?;
                let events = crate::store::wake::events_after(
                    store.connection(),
                    workspace,
                    after,
                    self.config.tick_limit,
                )?;
                let next = events
                    .last()
                    .and_then(|event| event.get("seq"))
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(after);
                Ok(Response::json(
                    200,
                    &serde_json::json!({"events": events, "next_seq": next}),
                ))
            }
            ("GET", ["v1", "approvals"]) => {
                let principal = self
                    .tokens
                    .authenticate(request.headers.get("authorization"))?;
                principal.require_read()?;
                let workspace = principal
                    .workspace_id()
                    .ok_or(ServerError::WorkspaceMismatch)?;
                let store = self.lock_store()?;
                let pending = crate::store::approvals::pending(
                    store.connection(),
                    workspace,
                    self.config.tick_limit,
                )?;
                Ok(Response::json(
                    200,
                    &serde_json::json!({"approvals": pending}),
                ))
            }
            ("POST", ["v1", "approvals", approval_id, "decision"]) => {
                self.local_approval(request, approval_id, now_ms)
            }
            ("POST", ["v1", "runs"]) => self.create_run(request, now_ms),
            ("GET", ["v1", "runs", run_id]) => self.get_run(request, run_id),
            ("GET", ["v1", "runs", run_id, "result"]) => self.get_run_result(request, run_id),
            ("POST", ["v1", "runs", run_id, "cancel"]) => self.cancel_run(request, run_id, now_ms),
            ("GET", ["v1", "events", "stream"]) | ("GET", ["v1", "runs", _, "events"]) => {
                Err(ServerError::BadRequest("sse requires streaming connection"))
            }
            (_, ["v1", "hooks", _])
            | (_, ["v1", "deliveries", _])
            | (_, ["v1", "runs"])
            | (_, ["v1", "runs", _])
            | (_, ["v1", "runs", _, "result"])
            | (_, ["v1", "runs", _, "cancel"])
            | (_, ["v1", "runs", _, "events"])
            | (_, ["v1", "events", "stream"]) => Err(ServerError::MethodNotAllowed),
            _ => Err(ServerError::NotFound("route")),
        }
    }

    fn create_run(&self, request: &Request, now_ms: i64) -> ServerResult<Response> {
        if !request.query.is_empty() {
            return Err(ServerError::BadRequest("query not allowed"));
        }
        if !request.is_json() {
            return Err(ServerError::UnsupportedMediaType);
        }
        let principal = self
            .tokens
            .authenticate(request.headers.get("authorization"))?;
        principal.require_run_create()?;
        let workspace_id = principal
            .workspace_id()
            .ok_or(ServerError::WorkspaceMismatch)?
            .to_owned();
        let idempotency_key = request
            .headers
            .get("idempotency-key")
            .map(str::trim)
            .filter(|value| {
                !value.is_empty() && value.len() <= 200 && !value.chars().any(char::is_control)
            })
            .ok_or(ServerError::BadRequest("missing idempotency-key"))?
            .to_owned();

        let body: serde_json::Value = serde_json::from_slice(&request.body)
            .map_err(|_| ServerError::BadRequest("invalid json body"))?;
        if !json_depth_ok(&body, 16) {
            return Err(ServerError::BadRequest("json limits exceeded"));
        }
        if let Some(body_ws) = body.get("workspace_id").and_then(serde_json::Value::as_str) {
            require_workspace(&principal, body_ws)?;
        }
        let sheep_name = body
            .get("sheep")
            .or_else(|| body.get("bot"))
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty() && value.len() <= 200)
            .ok_or(ServerError::BadRequest("missing sheep"))?
            .to_owned();
        let task = body
            .get("task")
            .or_else(|| body.get("prompt"))
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty() && value.len() <= 65_536)
            .ok_or(ServerError::BadRequest("missing task"))?
            .to_owned();
        let requires_approval = body
            .get("requires_approval")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let automation_id = body
            .get("automation_id")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty() && value.len() <= 128)
            .unwrap_or("manual")
            .to_owned();

        let sheep = self
            .sheep
            .get(&workspace_id, &sheep_name)
            .ok_or(ServerError::NotFound("sheep"))?
            .clone();
        let body_sha256 = crate::crypto::sha256_hex(&request.body);
        let dedupe_key = format!("api:{idempotency_key}");
        let run_idem_key_str = format!("api:{workspace_id}:{idempotency_key}");
        let run_idem_key = IdempotencyKey::new(run_idem_key_str.clone())
            .map_err(|_| ServerError::BadRequest("invalid idempotency-key"))?;

        let (run_id_str, work_item_id, duplicate, event_payload) = {
            let mut store = self.lock_store()?;
            let existing_wi: Option<(String, String, String)> = store
                .connection()
                .query_row(
                    "SELECT work_item_id, state, payload_json
                     FROM work_items
                     WHERE workspace_id = ?1 AND kind = 'manual' AND dedupe_key = ?2
                     ORDER BY created_at_ms DESC LIMIT 1",
                    rusqlite::params![workspace_id, dedupe_key],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            if let Some((wi_id, wi_state, payload_json)) = existing_wi {
                let existing_payload: serde_json::Value =
                    serde_json::from_str(&payload_json).unwrap_or(serde_json::Value::Null);
                if existing_payload
                    .get("body_sha256")
                    .and_then(serde_json::Value::as_str)
                    != Some(body_sha256.as_str())
                {
                    return Err(ServerError::IdempotencyConflict);
                }
                let run_id = existing_payload
                    .get("run_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                return Ok(Response::json(
                    200,
                    &serde_json::json!({
                        "run_id": run_id,
                        "work_item_id": wi_id,
                        "state": wi_state,
                        "duplicate": true,
                        "poll": format!("/v1/runs/{run_id}"),
                        "events_url": format!("/v1/runs/{run_id}/events"),
                    }),
                ));
            }

            let bot_raw: Option<String> = store
                .connection()
                .query_row(
                    "SELECT bot_id FROM bots WHERE name = ?1 AND archived_at_ms IS NULL",
                    [&sheep.name],
                    |row| row.get(0),
                )
                .optional()?;
            let bot_id = BotId::parse(&bot_raw.ok_or(ServerError::NotFound("bot"))?)
                .map_err(|_| ServerError::Internal)?;

            let clock = SystemClock;
            let mut ids = UlidIdGenerator;
            let mut service = DomainService::new(&clock, &mut ids);
            let mut domain_port = DomainStore::new(store.connection_mut());
            let new_run = NewRun {
                idempotency_key: run_idem_key,
                trigger: RunTrigger::Manual,
                task: task.clone(),
                acceptance_criteria: vec!["complete the requested task".to_owned()],
            };
            let run = match service.create_run(&mut domain_port, bot_id, new_run) {
                Ok(RunCreation::Created(run) | RunCreation::Existing(run)) => run,
                Err(sheeps_core::DomainError::Conflict(
                    sheeps_core::error::ConflictCode::IdempotencyMismatch,
                )) => return Err(ServerError::IdempotencyConflict),
                Err(sheeps_core::DomainError::Conflict(_)) => {
                    return Err(ServerError::Conflict("bot busy"));
                }
                Err(sheeps_core::DomainError::NotFound { entity, .. }) => {
                    return Err(ServerError::NotFound(entity));
                }
                Err(_) => return Err(ServerError::Internal),
            };
            let run_id_str = run.id.to_string();
            let work_payload = serde_json::json!({
                "sheep": &sheep.name,
                "task": &task,
                "run_id": &run_id_str,
                "run_idempotency_key": &run_idem_key_str,
                "requires_approval": requires_approval || sheep.fence == crate::runtime::Fence::Act,
                "body_sha256": &body_sha256,
            });
            let tx = store.transaction()?;
            let outcome = queue::insert(
                &tx,
                NewWorkItem {
                    workspace_id: &workspace_id,
                    automation_id: &automation_id,
                    kind: "manual",
                    priority: 1,
                    dedupe_key: &dedupe_key,
                    available_at_ms: now_ms,
                    start_deadline_at_ms: Some(now_ms + 15 * 60_000),
                    deadline_at_ms: Some(now_ms + 60 * 60_000),
                    max_attempts: 3,
                    payload: &work_payload,
                    now_ms,
                },
            )?;
            let work_item_id = outcome.id().to_owned();
            audit::append(
                &tx,
                AuditEntry {
                    workspace_id: &workspace_id,
                    actor: &principal.actor(),
                    action: "run.created",
                    decision: AuditDecision::Accepted,
                    object_kind: "run",
                    object_id: &run_id_str,
                    reason_code: None,
                    detail: &serde_json::json!({
                        "work_item_id": &work_item_id,
                        "sheep": &sheep.name,
                        "fence": sheep.fence.as_str(),
                    }),
                    occurred_at_ms: now_ms,
                },
            )?;
            tx.commit()?;
            let event_payload = serde_json::json!({
                "run_id": &run_id_str,
                "work_item_id": &work_item_id,
                "sheep": &sheep.name,
                "state": "queued",
            });
            (run_id_str, work_item_id, false, event_payload)
        };

        let _ = self.publish_event(
            &workspace_id,
            "run.created",
            &run_id_str,
            &event_payload,
            now_ms,
        );

        let mut response = Response::json(
            if duplicate { 200 } else { 202 },
            &serde_json::json!({
                "run_id": &run_id_str,
                "work_item_id": &work_item_id,
                "state": "queued",
                "duplicate": duplicate,
                "poll": format!("/v1/runs/{run_id_str}"),
                "events_url": format!("/v1/runs/{run_id_str}/events"),
            }),
        );
        response
            .headers
            .push(("Location".to_owned(), format!("/v1/runs/{run_id_str}")));
        Ok(response)
    }

    fn get_run(&self, request: &Request, run_id: &str) -> ServerResult<Response> {
        let principal = self
            .tokens
            .authenticate(request.headers.get("authorization"))?;
        principal.require_read()?;
        let workspace_id = principal
            .workspace_id()
            .ok_or(ServerError::WorkspaceMismatch)?;
        let store = self.lock_store()?;
        let row = load_run_for_workspace(&store, &self.sheep, workspace_id, run_id)?;
        let mut body = serde_json::json!({
            "run_id": row.run_id,
            "bot_id": row.bot_id,
            "sheep": row.bot_name,
            "desired_state": row.desired_state,
            "observed_state": row.observed_state,
            "attempt_count": row.attempt_count,
            "created_at_ms": row.created_at_ms,
            "updated_at_ms": row.updated_at_ms,
            "started_at_ms": row.started_at_ms,
            "finished_at_ms": row.finished_at_ms,
            "exit_code": row.exit_code,
            "error_code": row.error_code,
        });
        if let Some((wi_id, wi_state)) = row.work_item {
            body["work_item_id"] = serde_json::Value::String(wi_id);
            body["work_item_state"] = serde_json::Value::String(wi_state);
        }
        Ok(Response::json(200, &body))
    }

    fn get_run_result(&self, request: &Request, run_id: &str) -> ServerResult<Response> {
        let principal = self
            .tokens
            .authenticate(request.headers.get("authorization"))?;
        principal.require_read()?;
        let workspace_id = principal
            .workspace_id()
            .ok_or(ServerError::WorkspaceMismatch)?;
        let store = self.lock_store()?;
        let row = load_run_for_workspace(&store, &self.sheep, workspace_id, run_id)?;
        if !matches!(
            row.observed_state.as_str(),
            "succeeded" | "failed" | "cancelled"
        ) {
            return Err(ServerError::Conflict("run not terminal"));
        }
        let outcome = row
            .outcome_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
            .unwrap_or(serde_json::Value::Null);
        Ok(Response::json(
            200,
            &serde_json::json!({
                "run_id": row.run_id,
                "state": row.observed_state,
                "exit_code": row.exit_code,
                "error_code": row.error_code,
                "finished_at_ms": row.finished_at_ms,
                "outcome": outcome,
            }),
        ))
    }

    fn cancel_run(&self, request: &Request, run_id: &str, now_ms: i64) -> ServerResult<Response> {
        if !request.query.is_empty() {
            return Err(ServerError::BadRequest("query not allowed"));
        }
        let principal = self
            .tokens
            .authenticate(request.headers.get("authorization"))?;
        principal.require_run_control()?;
        let workspace_id = principal
            .workspace_id()
            .ok_or(ServerError::WorkspaceMismatch)?
            .to_owned();
        let _idempotency_key = request
            .headers
            .get("idempotency-key")
            .map(str::trim)
            .filter(|value| {
                !value.is_empty() && value.len() <= 200 && !value.chars().any(char::is_control)
            })
            .ok_or(ServerError::BadRequest("missing idempotency-key"))?;

        {
            let mut store = self.lock_store()?;
            let row = load_run_for_workspace(&store, &self.sheep, &workspace_id, run_id)?;
            if row.observed_state == "cancelled" {
                return Ok(Response::json(
                    200,
                    &serde_json::json!({
                        "run_id": row.run_id,
                        "state": "cancelled",
                        "duplicate": true,
                    }),
                ));
            }
            if matches!(row.observed_state.as_str(), "succeeded" | "failed") {
                return Err(ServerError::Conflict("run already terminal"));
            }
            let parsed_run_id =
                RunId::parse(&row.run_id).map_err(|_| ServerError::NotFound("run"))?;
            let human_id = HumanId::new(principal.actor())
                .unwrap_or_else(|_| HumanId::new("operator").expect("valid fallback actor"));
            let actor = ActorId::Human(human_id);

            let mut ids = UlidIdGenerator;
            let clock = SystemClock;
            let event_id = sheeps_core::ports::IdGenerator::event_id(&mut ids)
                .map_err(|_| ServerError::Internal)?;
            let correlation_id = sheeps_core::ports::IdGenerator::correlation_id(&mut ids)
                .map_err(|_| ServerError::Internal)?;
            let meta = sheeps_core::events::EventMeta {
                event_id,
                occurred_at: clock.now(),
                correlation_id,
            };

            let mut domain_port = DomainStore::new(store.connection_mut());
            let mut dtx = sheeps_core::ports::store::StorePort::transaction(&mut domain_port)
                .map_err(|_| ServerError::Internal)?;
            let mut domain_run = dtx
                .load_run(parsed_run_id)
                .map_err(|_| ServerError::Internal)?
                .ok_or(ServerError::NotFound("run"))?;
            let event = domain_run
                .cancel(actor, meta)
                .map_err(|_| ServerError::Conflict("run cannot be cancelled"))?;
            dtx.save_run(&domain_run)
                .map_err(|_| ServerError::Internal)?;
            dtx.append_events(std::slice::from_ref(&event))
                .map_err(|_| ServerError::Internal)?;
            dtx.commit().map_err(|_| ServerError::Internal)?;

            let tx = store.transaction()?;
            tx.execute(
                "UPDATE work_items
                 SET state = 'cancelled', lease_owner = NULL, lease_until_ms = NULL,
                     last_error = 'cancelled_by_user', updated_at_ms = ?2
                 WHERE workspace_id = ?1
                   AND json_extract(payload_json, '$.run_id') = ?3
                   AND state IN ('queued', 'claimed', 'running', 'blocked')",
                rusqlite::params![workspace_id, now_ms, row.run_id],
            )?;
            audit::append(
                &tx,
                AuditEntry {
                    workspace_id: &workspace_id,
                    actor: &principal.actor(),
                    action: "run.cancelled",
                    decision: AuditDecision::Accepted,
                    object_kind: "run",
                    object_id: &row.run_id,
                    reason_code: Some("cancelled_by_user"),
                    detail: &serde_json::json!({"state": "cancelled"}),
                    occurred_at_ms: now_ms,
                },
            )?;
            tx.commit()?;
        }

        let _ = self.publish_event(
            &workspace_id,
            "run.cancelled",
            run_id,
            &serde_json::json!({
                "run_id": run_id,
                "state": "cancelled",
            }),
            now_ms,
        );

        Ok(Response::json(
            202,
            &serde_json::json!({
                "run_id": run_id,
                "state": "cancelled",
                "duplicate": false,
            }),
        ))
    }

    /// Streams SSE events for `/v1/events/stream`, `/v1/events` (with
    /// `Accept: text/event-stream`), or `/v1/runs/{id}/events`.
    pub async fn handle_sse(
        &self,
        stream: &mut TcpStream,
        request: &Request,
        shutdown: Arc<tokio::sync::Notify>,
    ) {
        let request_id = request
            .headers
            .get("x-request-id")
            .filter(|value| {
                !value.is_empty()
                    && value.len() <= 128
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            })
            .map(str::to_owned)
            .unwrap_or_else(|| new_id("req_"));

        let setup = self.prepare_sse(request);
        let prepared = match setup {
            Ok(prepared) => prepared,
            Err(error) => {
                let mut response = Response::error(&error, &request_id);
                response
                    .headers
                    .push(("X-Request-Id".to_owned(), request_id));
                let _ = crate::http::write_response(stream, &response).await;
                return;
            }
        };

        let write_timeout = Duration::from_secs(5);
        if crate::http::write_sse_bytes(
            stream,
            &crate::http::sse_response_head(&request_id),
            write_timeout,
        )
        .await
        .is_err()
        {
            return;
        }

        let mut last_sent_seq = prepared.after_seq;
        let mut last_activity = Instant::now();
        for event in prepared.backlog {
            let seq = event
                .get("seq")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0);
            let kind = event
                .get("kind")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("event");
            let frame = crate::http::format_sse_event(&prepared.workspace_id, seq, kind, &event);
            if crate::http::write_sse_bytes(stream, &frame, write_timeout)
                .await
                .is_err()
            {
                return;
            }
            if seq > last_sent_seq {
                last_sent_seq = seq;
            }
            last_activity = Instant::now();
        }

        let mut rx = prepared.rx;
        let heartbeat_period = Duration::from_millis(self.config.sse_heartbeat_ms.max(50));
        let mut heartbeat = tokio::time::interval_at(
            tokio::time::Instant::now() + heartbeat_period,
            heartbeat_period,
        );
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let idle_timeout = Duration::from_millis(self.config.sse_idle_timeout_ms.max(100));

        loop {
            tokio::select! {
                _ = shutdown.notified() => {
                    let _ = crate::http::write_sse_bytes(
                        stream,
                        b"event: server.shutdown\ndata: {}\n\n",
                        write_timeout,
                    )
                    .await;
                    break;
                }
                recv = rx.recv() => {
                    match recv {
                        Ok(event) => {
                            if event.workspace_id != prepared.workspace_id || event.seq <= last_sent_seq {
                                continue;
                            }
                            if let Some(ref run_id) = prepared.run_filter
                                && event.aggregate_id != *run_id
                            {
                                continue;
                            }
                            last_sent_seq = event.seq;
                            last_activity = Instant::now();
                            if crate::http::write_sse_bytes(
                                stream,
                                &event.to_sse_bytes(),
                                write_timeout,
                            )
                            .await
                            .is_err()
                            {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_))
                        | Err(broadcast::error::RecvError::Closed) => {
                            // Slow or closed subscriber: disconnect cleanly without
                            // stalling other subscribers.
                            break;
                        }
                    }
                }
                _ = heartbeat.tick() => {
                    if last_activity.elapsed() >= idle_timeout {
                        break;
                    }
                    if crate::http::write_sse_bytes(stream, b": keepalive\n\n", write_timeout)
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
    }

    fn prepare_sse(&self, request: &Request) -> ServerResult<PreparedSse> {
        let principal = self
            .tokens
            .authenticate(request.headers.get("authorization"))?;
        principal.require_read()?;
        let workspace_id = principal
            .workspace_id()
            .ok_or(ServerError::WorkspaceMismatch)?
            .to_owned();

        let segments: Vec<&str> = request
            .path
            .trim_start_matches('/')
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        let run_filter = match segments.as_slice() {
            ["v1", "runs", run_id, "events"] => Some((*run_id).to_owned()),
            _ => None,
        };

        let explicit_cursor = if let Some(last_id) = request.headers.get("last-event-id") {
            let (ws, seq_str) = last_id
                .split_once(':')
                .ok_or(ServerError::BadRequest("invalid last-event-id"))?;
            if ws != workspace_id {
                return Err(ServerError::WorkspaceMismatch);
            }
            let seq = seq_str
                .parse::<i64>()
                .map_err(|_| ServerError::BadRequest("invalid last-event-id"))?;
            if seq < 0 {
                return Err(ServerError::BadRequest("invalid last-event-id"));
            }
            Some(seq)
        } else if !request.query.is_empty() {
            Some(parse_after(&request.query)?)
        } else {
            None
        };
        let after_seq = explicit_cursor.unwrap_or(0);

        // Subscribe before reading the backlog so no event published concurrently
        // is missed between the SQLite query and the live stream.
        let rx = self.events_tx.subscribe();
        let store = self.lock_store()?;
        if let Some(ref run_id) = run_filter {
            load_run_for_workspace(&store, &self.sheep, &workspace_id, run_id)?;
        }

        if let Some(cursor) = explicit_cursor {
            let (min_seq, max_seq) = wake::retention_bounds(store.connection(), &workspace_id)?;
            if let Some(min) = min_seq
                && cursor + 1 < min
            {
                return Err(ServerError::CursorExpired);
            }
            if self.config.sse_retention_window > 0
                && let Some(max) = max_seq
                && max - cursor > self.config.sse_retention_window
            {
                return Err(ServerError::CursorExpired);
            }
        }

        let limit = self.config.tick_limit.max(1000);
        let backlog = match run_filter.as_deref() {
            Some(run_id) => wake::events_after_for_aggregate(
                store.connection(),
                &workspace_id,
                run_id,
                after_seq,
                limit,
            )?,
            None => wake::events_after(store.connection(), &workspace_id, after_seq, limit)?,
        };

        Ok(PreparedSse {
            workspace_id,
            run_filter,
            after_seq,
            backlog,
            rx,
        })
    }

    fn local_approval(
        &self,
        request: &Request,
        approval_id: &str,
        now_ms: i64,
    ) -> ServerResult<Response> {
        if !self.config.allow_local_approvals
            || !request.loopback
            || request.headers.get("authorization").is_some()
        {
            return Err(ServerError::ApprovalHumanOnly);
        }
        if !request.query.is_empty() || !request.is_json() {
            return Err(ServerError::BadRequest("json required"));
        }
        let body: serde_json::Value = serde_json::from_slice(&request.body)?;
        let decision = match body.get("decision").and_then(serde_json::Value::as_str) {
            Some("approve") => ApprovalDecision::Approve,
            Some("deny") => ApprovalDecision::Deny,
            _ => return Err(ServerError::BadRequest("invalid decision")),
        };
        let reason = body
            .get("reason")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let actor = request
            .headers
            .get("x-sheeps-actor")
            .filter(|value| value.starts_with("human:"))
            .unwrap_or("human:local");
        let human = HumanPrincipal::from_local_session(actor)?;
        let principal = Principal::Human(human);
        let record = self.decide_approval(&principal, approval_id, decision, reason, now_ms)?;
        Ok(Response::json(200, &serde_json::to_value(&record)?))
    }

    /// Table count for diagnostics/tests.
    pub fn count(&self, table: Table) -> ServerResult<i64> {
        self.lock_store()?.count(table)
    }

    /// Looks up a work item by id.
    pub fn work_item(
        &self,
        work_item_id: &str,
    ) -> ServerResult<Option<crate::store::queue::WorkItem>> {
        let store = self.lock_store()?;
        crate::store::queue::get(&store, work_item_id)
    }

    /// Looks up a gate by id.
    pub fn approval(&self, approval_id: &str) -> ServerResult<Option<ApprovalRecord>> {
        let store = self.lock_store()?;
        crate::store::approvals::get(&store, approval_id)
    }

    /// Verifies the audit chain.
    pub fn audit_intact(&self) -> ServerResult<bool> {
        self.lock_store()?.audit_intact()
    }

    /// Runs an autonomy runtime tick with the given invoker.
    pub fn tick<P: crate::runtime::SheepInvoker>(
        &self,
        invoker: &P,
        now: i64,
    ) -> ServerResult<crate::worker::TickReport> {
        crate::worker::tick(self, invoker, now)
    }
}

fn parse_after(query: &str) -> ServerResult<i64> {
    if query.is_empty() {
        return Ok(0);
    }
    let value = query
        .strip_prefix("after=")
        .ok_or(ServerError::BadRequest("unknown query"))?;
    if value.contains('&') {
        return Err(ServerError::BadRequest("unknown query"));
    }
    value
        .parse::<i64>()
        .map_err(|_| ServerError::BadRequest("invalid cursor"))
        .and_then(|value| {
            if value < 0 {
                Err(ServerError::BadRequest("invalid cursor"))
            } else {
                Ok(value)
            }
        })
}

struct PreparedSse {
    workspace_id: String,
    run_filter: Option<String>,
    after_seq: i64,
    backlog: Vec<serde_json::Value>,
    rx: broadcast::Receiver<StreamEvent>,
}

struct RunRow {
    run_id: String,
    bot_id: String,
    bot_name: String,
    desired_state: String,
    observed_state: String,
    attempt_count: i64,
    created_at_ms: i64,
    updated_at_ms: i64,
    started_at_ms: Option<i64>,
    finished_at_ms: Option<i64>,
    exit_code: Option<i64>,
    error_code: Option<String>,
    outcome_json: Option<String>,
    work_item: Option<(String, String)>,
}

fn load_run_for_workspace(
    store: &ServerStore,
    sheep: &crate::runtime::SheepRegistry,
    workspace_id: &str,
    run_id: &str,
) -> ServerResult<RunRow> {
    let row = store
        .connection()
        .query_row(
            "SELECT r.run_id, r.bot_id, b.name, r.desired_state, r.observed_state,
                    r.attempt_count, r.created_at_ms, r.updated_at_ms,
                    r.started_at_ms, r.finished_at_ms, r.exit_code, r.error_code,
                    r.outcome_json
             FROM runs r
             JOIN bots b ON b.bot_id = r.bot_id
             WHERE r.run_id = ?1",
            [run_id],
            |row| {
                Ok(RunRow {
                    run_id: row.get(0)?,
                    bot_id: row.get(1)?,
                    bot_name: row.get(2)?,
                    desired_state: row.get(3)?,
                    observed_state: row.get(4)?,
                    attempt_count: row.get(5)?,
                    created_at_ms: row.get(6)?,
                    updated_at_ms: row.get(7)?,
                    started_at_ms: row.get(8)?,
                    finished_at_ms: row.get(9)?,
                    exit_code: row.get(10)?,
                    error_code: row.get(11)?,
                    outcome_json: row.get(12)?,
                    work_item: None,
                })
            },
        )
        .optional()?
        .ok_or(ServerError::NotFound("run"))?;

    let wi: Option<(String, String, String)> = store
        .connection()
        .query_row(
            "SELECT work_item_id, workspace_id, state
             FROM work_items
             WHERE json_extract(payload_json, '$.run_id') = ?1
             LIMIT 1",
            [run_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;

    let mut row = row;
    if let Some((wi_id, wi_ws, wi_state)) = wi {
        if wi_ws != workspace_id {
            return Err(ServerError::NotFound("run"));
        }
        row.work_item = Some((wi_id, wi_state));
    } else if sheep.get(workspace_id, &row.bot_name).is_none() {
        return Err(ServerError::NotFound("run"));
    }
    Ok(row)
}

fn is_sse_request(request: &Request) -> bool {
    if request.method != "GET" {
        return false;
    }
    let segments: Vec<&str> = request
        .path
        .trim_start_matches('/')
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    match segments.as_slice() {
        ["v1", "events", "stream"] | ["v1", "runs", _, "events"] => true,
        ["v1", "events"] => request
            .headers
            .get("accept")
            .is_some_and(|accept| accept.to_ascii_lowercase().contains("text/event-stream")),
        _ => false,
    }
}

/// Runs the HTTP listener until cancelled.
pub async fn serve(
    state: Arc<ServerState>,
    listener: tokio::net::TcpListener,
    policy: ListenerPolicy,
) -> ServerResult<()> {
    serve_with_shutdown(state, listener, policy, std::future::pending()).await
}

/// Runs the HTTP listener until `shutdown` resolves, then checkpoints the store.
pub async fn serve_with_shutdown<F>(
    state: Arc<ServerState>,
    listener: tokio::net::TcpListener,
    policy: ListenerPolicy,
    shutdown: F,
) -> ServerResult<()>
where
    F: std::future::Future<Output = ()>,
{
    policy.validate_bind(listener.local_addr()?)?;
    let shutdown_notify = Arc::new(tokio::sync::Notify::new());
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => {
                shutdown_notify.notify_waiters();
                break;
            }
            accepted = listener.accept() => {
                let (mut stream, peer) = accepted?;
                let state = Arc::clone(&state);
                let policy = policy.clone();
                let shutdown_notify = Arc::clone(&shutdown_notify);
                tokio::spawn(async move {
                    let loopback = peer.ip().is_loopback();
                    let request = crate::http::read_request(
                        &mut stream,
                        loopback,
                        std::time::Duration::from_secs(30),
                    )
                    .await;
                    match request {
                        Ok(request)
                            if is_healthz(&request)
                                || policy.permits_with_tokens(&state.tokens, &request) =>
                        {
                            if is_sse_request(&request) {
                                state.handle_sse(&mut stream, &request, shutdown_notify).await;
                            } else {
                                let response = state.handle_http(&request, now_ms());
                                let _ = crate::http::write_response(&mut stream, &response).await;
                            }
                        }
                        Ok(_) => {
                            let response = Response::error(&ServerError::TokenInvalid, &new_id("req_"));
                            let _ = crate::http::write_response(&mut stream, &response).await;
                        }
                        Err(error) => {
                            let response = Response::error(&error, &new_id("req_"));
                            let _ = crate::http::write_response(&mut stream, &response).await;
                        }
                    }
                });
            }
        }
    }
    state.lock_store()?.checkpoint()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_query_accepts_only_a_cursor() {
        assert_eq!(parse_after("").unwrap(), 0);
        assert_eq!(parse_after("after=12").unwrap(), 12);
        assert!(parse_after("token=abc").is_err());
        assert!(parse_after("after=-1").is_err());
        assert!(parse_after("after=1&token=x").is_err());
    }

    #[tokio::test]
    async fn loopback_policy_refuses_a_non_loopback_bind() {
        let listener = tokio::net::TcpListener::bind("0.0.0.0:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        assert!(ListenerPolicy::LoopbackOnly.validate_bind(address).is_err());
        assert!(
            ListenerPolicy::OperatorToken(SecretValue::new("operator-token"))
                .validate_bind(address)
                .is_ok()
        );
    }

    #[test]
    fn operator_token_protects_remote_management_but_not_signed_hooks() {
        let policy = ListenerPolicy::OperatorToken(SecretValue::new("operator-token"));
        let hook = Request {
            method: "POST".to_owned(),
            path: "/v1/hooks/hk_1".to_owned(),
            query: String::new(),
            headers: Headers::new(),
            body: Vec::new(),
            loopback: false,
        };
        assert!(policy.permits(&hook));

        let mut headers = Headers::new();
        headers.insert("authorization", "Bearer operator-token");
        let management = Request {
            method: "GET".to_owned(),
            path: "/v1/events".to_owned(),
            query: String::new(),
            headers,
            body: Vec::new(),
            loopback: false,
        };
        assert!(policy.permits(&management));
        let mut wrong = management.clone();
        wrong.headers.insert("authorization", "Bearer wrong");
        assert!(!policy.permits(&wrong));
        assert!(!ListenerPolicy::LoopbackOnly.permits(&management));
        assert!(!format!("{policy:?}").contains("operator-token"));
    }

    #[test]
    fn operator_token_allows_workspace_tokens_on_workspace_routes_and_healthz() {
        let policy = ListenerPolicy::OperatorToken(SecretValue::new("operator-token"));
        let mut tokens = TokenRegistry::new();
        tokens.add(crate::auth::ApiToken::new(
            "ci",
            "tok_ws_1",
            "ws",
            vec![crate::auth::Scope::Read],
        ));

        let healthz = Request {
            method: "GET".to_owned(),
            path: "/healthz".to_owned(),
            query: String::new(),
            headers: Headers::new(),
            body: Vec::new(),
            loopback: false,
        };
        assert!(is_healthz(&healthz));

        let mut ws_headers = Headers::new();
        ws_headers.insert("authorization", "Bearer tok_ws_1");
        for path in ["/v1/events", "/v1/deliveries/del_1", "/v1/approvals"] {
            let req = Request {
                method: "GET".to_owned(),
                path: path.to_owned(),
                query: String::new(),
                headers: ws_headers.clone(),
                body: Vec::new(),
                loopback: false,
            };
            assert!(policy.permits_with_tokens(&tokens, &req), "{path}");
        }

        // Operator-only / unauthenticated routes still require the operator token.
        let readyz = Request {
            method: "GET".to_owned(),
            path: "/readyz".to_owned(),
            query: String::new(),
            headers: ws_headers,
            body: Vec::new(),
            loopback: false,
        };
        assert!(!policy.permits_with_tokens(&tokens, &readyz));
    }
}
