//! Edge composition: typed routes, authentication and durable acceptance.
//!
//! No route runs a shell, reads a host file, approves by token or starts a run
//! inline. `202` exists only after the delivery commits; the run is born
//! later, in the durable queue.

use std::sync::{Arc, Mutex};

use sheeps_core::secret::SecretValue;

use crate::auth::{Principal, TokenRegistry, require_workspace};
use crate::automation::{AutomationRegistry, json_depth_ok};
use crate::crypto::{constant_time_eq, token_hash};
use crate::error::{ServerError, ServerResult};
use crate::hooks::{HookRegistry, VerifiedHook};
use crate::http::{Headers, Request, Response};
use crate::store::approvals::{ApprovalDecision, ApprovalRecord, HumanPrincipal};
use crate::store::{ServerStore, Table, deliveries, new_id, now_ms};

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
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            worker_id: "worker-1".to_owned(),
            lease_ttl_ms: 30_000,
            approval_ttl_ms: 15 * 60_000,
            allow_local_approvals: false,
            tick_limit: 50,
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
    if request.method != "GET" {
        return false;
    }
    let segments: Vec<&str> = request
        .path
        .trim_start_matches('/')
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    matches!(
        segments.as_slice(),
        ["v1", "deliveries", _] | ["v1", "events"] | ["v1", "approvals"]
    )
}

/// Shared edge state.
pub struct ServerState {
    pub(crate) store: Mutex<ServerStore>,
    pub(crate) hooks: HookRegistry,
    pub(crate) tokens: TokenRegistry,
    pub(crate) automations: AutomationRegistry,
    pub(crate) sheep: crate::runtime::SheepRegistry,
    pub(crate) config: ServerConfig,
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
        Self {
            store: Mutex::new(store),
            hooks,
            tokens,
            automations,
            sheep,
            config,
        }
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
            ("POST", ["v1", "runs"]) => Err(ServerError::NotFound("run api")),
            (_, ["v1", "hooks", _]) | (_, ["v1", "deliveries", _]) => {
                Err(ServerError::MethodNotAllowed)
            }
            _ => Err(ServerError::NotFound("route")),
        }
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
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            accepted = listener.accept() => {
                let (mut stream, peer) = accepted?;
                let state = Arc::clone(&state);
                let policy = policy.clone();
                tokio::spawn(async move {
                    let loopback = peer.ip().is_loopback();
                    let request = crate::http::read_request(
                        &mut stream,
                        loopback,
                        std::time::Duration::from_secs(30),
                    )
                    .await;
                    let response = match request {
                        Ok(request)
                            if is_healthz(&request)
                                || policy.permits_with_tokens(&state.tokens, &request) =>
                        {
                            state.handle_http(&request, now_ms())
                        }
                        Ok(_) => Response::error(&ServerError::TokenInvalid, &new_id("req_")),
                        Err(error) => Response::error(&error, &new_id("req_")),
                    };
                    let _ = crate::http::write_response(&mut stream, &response).await;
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
