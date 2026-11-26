//! Composition-root-facing adapter for the `browser.*` tool family.
//!
//! **Not wired into the `sheeps` binary.** This module is the seam the
//! composition root will use: it turns a model-facing `ToolCall` into a typed
//! [`BrowserRequest`], asks an injected session port for an explicit grant,
//! and dispatches through the existing [`BrowserGateway`]. The binary still
//! has to construct and register every dependency; see `RUNTIME.md`.
//!
//! Neither the model nor this module ever sees a Browse relay token, a browser
//! id, a real tab id, a cookie, a header, or a profile path. Model calls are
//! JSON objects with an allowlisted field set; provider keys and coordinator
//! approvals never enter `arguments`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value};
use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::ports::Clock;
use sheeps_core::time::Timestamp;

use crate::adapter::{ActAction, BrowseAdapter, ScreenshotFormat, SensitiveString, WaitCondition};
use crate::approval::ApprovalKey;
use crate::artifact::ArtifactStore;
use crate::authorization::Principal;
use crate::class::{BrowserTool, ToolDescriptor};
use crate::error::{BrowserError, BrowserResult};
use crate::gateway::{BrowserGateway, RunEnd, ToolGateway as Gateway};
use crate::origin::Origin;
use crate::profile::{ProfileFiles, ProfileId};
use crate::protocol::*;
use crate::session::{HandleGenerator, TabHandle};

/// One model-facing call: a canonical tool name and a JSON argument object.
///
/// The contract is shared with the public-web family; `Debug` redaction is
/// defined once in `sheeps-tools-contracts`.
pub use sheeps_tools_contracts::ToolCall;

/// Explicit human-approved grant over the pastor's live browser session.
///
/// The gateway does not own this record: the composition root injects a port
/// that resolves it from its own durable, human-controlled store. A grant is
/// bound to one bot, one run, one profile, exact origins and verbs, and an
/// expiry; revocation takes effect on the next call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionGrant {
    /// Opaque grant id known to the coordinator and the pastor.
    pub grant_id: String,
    /// Bot the session was lent to.
    pub bot_id: BotId,
    /// Run the session was lent to.
    pub run_id: RunId,
    /// Profile that holds the live session.
    pub profile_id: ProfileId,
    /// Optional opaque handle pin. When present, calls must match it exactly;
    /// when absent, profile and origin still scope the grant.
    pub tab_handle: Option<TabHandle>,
    /// Origins the model may read or act on under this grant.
    pub origins: BTreeSet<Origin>,
    /// Verbs the pastor approved. `read` is never implied by `act` or vice
    /// versa; a read-only first grant stays read-only.
    pub verbs: BTreeSet<SessionVerb>,
    /// When the grant stops being valid.
    pub expires_at: Timestamp,
    /// Revocation time, when the pastor or an incident policy revoked it.
    pub revoked_at: Option<Timestamp>,
    /// Human approval that created the grant.
    pub approval_id: String,
}

/// Verb of one granted browser operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SessionVerb {
    /// Read page-derived content.
    Read,
    /// Change page or remote state.
    Act,
}

impl SessionVerb {
    /// Stable lowercase name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Act => "act",
        }
    }
}

impl SessionGrant {
    /// Whether the grant covers this tool at `now`.
    ///
    /// A revoked, expired, foreign, or out-of-scope grant is simply absent;
    /// the caller fails closed rather than widening the session.
    #[allow(clippy::too_many_arguments)]
    pub fn covers(
        &self,
        now: Timestamp,
        bot: BotId,
        run: RunId,
        profile: &ProfileId,
        handle: Option<&TabHandle>,
        tool: BrowserTool,
        origin: &Origin,
    ) -> bool {
        self.bot_id == bot
            && self.run_id == run
            && &self.profile_id == profile
            && self
                .tab_handle
                .as_ref()
                .is_none_or(|expected| Some(expected) == handle)
            && self.revoked_at.is_none()
            && now <= self.expires_at
            && self.origins.contains(origin)
            && self.verbs.contains(&if tool.writes() {
                SessionVerb::Act
            } else {
                SessionVerb::Read
            })
    }
}

/// Injected port over coordinator-owned browser sessions and grants.
///
/// The composition root implements this over its durable grant store. It is
/// consulted for every model-facing call, including reads and `a0` tools, so
/// a sheep never inherits a session just because its profile is connected.
pub trait BrowserSessionPort: Send {
    /// Authorize one call against the grants that are live right now.
    /// Profile, origin, and any handle are resolved from gateway-owned state
    /// before this port is called; model-supplied hints are never trusted.
    fn authorize(
        &self,
        principal: &Principal,
        tool: BrowserTool,
        _handle: Option<&TabHandle>,
        profile: Option<&ProfileId>,
        origin: Option<&Origin>,
        now: Timestamp,
    ) -> BrowserResult<()>;

    /// Active grant for one run and profile, when one exists. Used by the
    /// coordinator to revoke or report session state; the model cannot call it.
    fn grant(
        &self,
        bot: BotId,
        run: RunId,
        profile: &ProfileId,
    ) -> BrowserResult<Option<SessionGrant>>;
}

/// Storage boundary for session grants. Production implements this with its
/// durable coordinator store; this adapter never caches grants, so revocation
/// and expiry are observed on every call.
pub trait SessionGrantRepository: Send + Sync {
    /// Load the current record for exactly this principal and profile.
    fn load(
        &self,
        bot: BotId,
        run: RunId,
        profile: &ProfileId,
    ) -> BrowserResult<Option<SessionGrant>>;
}

/// Grant-checking implementation for the runtime session port.
pub struct GrantSessionPort {
    repository: Arc<dyn SessionGrantRepository>,
}

impl GrantSessionPort {
    /// Build over the coordinator's durable grant repository.
    pub fn new(repository: Arc<dyn SessionGrantRepository>) -> Self {
        Self { repository }
    }
}

impl BrowserSessionPort for GrantSessionPort {
    fn authorize(
        &self,
        principal: &Principal,
        tool: BrowserTool,
        handle: Option<&TabHandle>,
        profile: Option<&ProfileId>,
        origin: Option<&Origin>,
        now: Timestamp,
    ) -> BrowserResult<()> {
        // Every model-facing call that resolves to a profile needs a live
        // grant, including calls with no origin (status and profile binding).
        // Without this, a bot could borrow a profile simply because the call
        // had no URL. status alone resolves no profile and stays on the
        // standing capability fence.
        let Some(profile) = profile else {
            return Ok(());
        };
        let grant = self
            .repository
            .load(principal.bot_id, principal.run_id, profile)?
            .ok_or(BrowserError::SessionGrantRequired)?;
        let in_scope = grant.bot_id == principal.bot_id
            && grant.run_id == principal.run_id
            && &grant.profile_id == profile
            && grant
                .tab_handle
                .as_ref()
                .is_none_or(|expected| Some(expected) == handle)
            && grant.revoked_at.is_none()
            && now <= grant.expires_at
            && grant.verbs.contains(&if tool.writes() {
                SessionVerb::Act
            } else {
                SessionVerb::Read
            })
            && origin.is_none_or(|origin| grant.origins.contains(origin));
        if in_scope {
            Ok(())
        } else {
            Err(BrowserError::SessionGrantRequired)
        }
    }

    fn grant(
        &self,
        bot: BotId,
        run: RunId,
        profile: &ProfileId,
    ) -> BrowserResult<Option<SessionGrant>> {
        self.repository.load(bot, run, profile)
    }
}

/// Exact scope key of one stored grant.
type GrantKey = (BotId, RunId, ProfileId);

/// Durable in-memory grant repository for tests and diagnostics.
///
/// Records live behind an `Arc`, so every `GrantSessionPort` built from the
/// same repository sees revocations and expiry immediately. Production uses a
/// store-backed implementation of [`SessionGrantRepository`] instead.
#[derive(Debug, Default, Clone)]
pub struct MemoryGrantRepository {
    grants: Arc<Mutex<BTreeMap<GrantKey, SessionGrant>>>,
}

impl MemoryGrantRepository {
    /// Create an empty repository.
    pub fn new() -> Self {
        Self::default()
    }

    /// Store or replace one grant for exactly its bot, run, and profile.
    pub fn put(&self, grant: SessionGrant) {
        let key = (grant.bot_id, grant.run_id, grant.profile_id.clone());
        let mut grants = self
            .grants
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        grants.insert(key, grant);
    }

    /// Revoke a grant. Revocation is observed on the very next call.
    pub fn revoke(&self, bot: BotId, run: RunId, profile: &ProfileId, at: Timestamp) -> bool {
        let mut grants = self
            .grants
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let Some(grant) = grants.get_mut(&(bot, run, profile.clone())) else {
            return false;
        };
        grant.revoked_at = Some(at);
        true
    }
}

impl SessionGrantRepository for MemoryGrantRepository {
    fn load(
        &self,
        bot: BotId,
        run: RunId,
        profile: &ProfileId,
    ) -> BrowserResult<Option<SessionGrant>> {
        let grants = self
            .grants
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        Ok(grants.get(&(bot, run, profile.clone())).cloned())
    }
}

/// Fail-closed port for composition tests and for placements with no grants.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoSessionGrants;

impl BrowserSessionPort for NoSessionGrants {
    fn authorize(
        &self,
        _principal: &Principal,
        _tool: BrowserTool,
        _handle: Option<&TabHandle>,
        _profile: Option<&ProfileId>,
        _origin: Option<&Origin>,
        _now: Timestamp,
    ) -> BrowserResult<()> {
        Err(BrowserError::SessionGrantRequired)
    }

    fn grant(
        &self,
        _bot: BotId,
        _run: RunId,
        _profile: &ProfileId,
    ) -> BrowserResult<Option<SessionGrant>> {
        Ok(None)
    }
}

/// The browser family as the composition root sees it.
///
/// `invoke` is the only path from a model-facing call to Browse. Typed calls
/// from the trusted coordinator use `invoke_typed` (for example to attach a
/// human approval proof, which a model argument can never carry).
pub struct BrowserRuntime {
    gateway: BrowserGateway,
    sessions: Box<dyn BrowserSessionPort>,
}

impl BrowserRuntime {
    /// Wrap an already-constructed gateway and the injected session port.
    pub fn new(gateway: BrowserGateway, sessions: Box<dyn BrowserSessionPort>) -> Self {
        Self { gateway, sessions }
    }

    /// Build a composition-ready runtime with every port injected explicitly.
    ///
    /// The durable audit sink and the per-run profile directory are required
    /// here; a caller that omits them cannot construct a runtime. This does
    /// **not** wire the runtime into the binary (see `RUNTIME.md`).
    #[allow(clippy::too_many_arguments)]
    pub fn composition_ready(
        adapter: Box<dyn BrowseAdapter>,
        artifacts: Box<dyn ArtifactStore>,
        handles: Box<dyn HandleGenerator>,
        clock: Box<dyn Clock>,
        durable_audit: Box<dyn crate::audit::AuditSink>,
        approval_key: ApprovalKey,
        profile_files: ProfileFiles,
        sessions: Box<dyn BrowserSessionPort>,
    ) -> Self {
        let gateway = BrowserGateway::new(
            adapter,
            artifacts,
            handles,
            clock,
            durable_audit,
            approval_key,
        )
        .with_profile_files(profile_files);
        Self::new(gateway, sessions)
    }

    /// Tools visible to this principal, with effective `a0`–`a3` classes.
    pub fn catalog(&self, principal: &Principal) -> BrowserResult<Vec<ToolDescriptor>> {
        self.gateway.catalog(principal)
    }

    /// Dispatch one model-facing call.
    pub fn invoke(&mut self, principal: &Principal, call: ToolCall) -> BrowserResult<ToolOutcome> {
        let request = match parse_call(&call) {
            Ok(request) => request,
            Err(error) => {
                // Audit the tool the caller actually named; only a name that
                // is not a browser tool at all falls back to status.
                let tool = BrowserTool::parse(&call.name).unwrap_or(BrowserTool::Status);
                self.gateway
                    .record_runtime_denial(principal, tool, error.code())?;
                return Err(error);
            }
        };
        self.invoke_typed(principal, request)
    }

    /// Dispatch one typed call from the trusted coordinator.
    pub fn invoke_typed(
        &mut self,
        principal: &Principal,
        request: BrowserRequest,
    ) -> BrowserResult<ToolOutcome> {
        let (profile, origin) = match self.gateway.resolve_runtime_target(principal, &request) {
            Ok(target) => target,
            Err(error) => {
                self.gateway
                    .record_runtime_denial(principal, request.tool(), error.code())?;
                return Err(error);
            }
        };
        if let Err(error) = self.sessions.authorize(
            principal,
            request.tool(),
            request.handle(),
            profile.as_ref(),
            origin.as_ref(),
            self.gateway.now(),
        ) {
            self.gateway
                .record_runtime_denial(principal, request.tool(), error.code())?;
            return Err(error);
        }
        self.gateway.invoke(principal, request)
    }

    /// Trusted side of the gateway: registrations, approvals, and run cleanup.
    /// Never expose this mutable handle to a model-facing bridge.
    pub fn gateway_mut(&mut self) -> &mut BrowserGateway {
        &mut self.gateway
    }

    /// Finish a run after the session port has revoked its grants.
    pub fn end_run(&mut self, bot: BotId, run: RunId) -> RunEnd {
        self.gateway.end_run(bot, run)
    }
}

/// Keys a model may supply. Everything else is refused before parsing.
const FORBIDDEN: &[&str] = &[
    "approval",
    "cookie",
    "token",
    "password",
    "passwd",
    "secret",
    "credential",
    "credentials",
    "authorization",
    "header",
    "headers",
    "browser",
    "browser_id",
    "tab",
    "tab_id",
    "path",
    "file",
    "file_path",
    "profile",
    "profile_path",
    "eval",
    "execute",
    "expression",
    "code",
    "script",
    "webmcp",
];

/// Parse a canonical name and a strict JSON object into a typed request.
///
/// Unknown or forbidden fields, missing fields, and wrong types are refused
/// with `E_INVALID_REQUEST`; raw Browse primitives are `E_UNKNOWN_TOOL`.
/// Value caps and credential heuristics are re-applied by
/// [`BrowserRequest::validate`] inside the gateway.
pub fn parse_call(call: &ToolCall) -> BrowserResult<BrowserRequest> {
    let tool = BrowserTool::parse(&call.name)?;
    let args = call
        .arguments
        .as_object()
        .ok_or(BrowserError::InvalidRequest("arguments"))?;
    let meta = || -> BrowserResult<RequestMeta> {
        Ok(RequestMeta {
            idempotency_key: opt_string(args, "idempotency_key")?,
            approval: None,
        })
    };
    let out = match tool {
        BrowserTool::Status => {
            fields(args, &["idempotency_key"])?;
            BrowserRequest::Status(StatusRequest { meta: meta()? })
        }
        BrowserTool::Open => {
            fields(
                args,
                &["url", "read_only", "group", "profile_id", "idempotency_key"],
            )?;
            BrowserRequest::Open(OpenRequest {
                url: string(args, "url")?,
                read_only: boolean(args, "read_only")?,
                group: opt_string(args, "group")?,
                profile_id: opt_string(args, "profile_id")?
                    .map(|raw| ProfileId::parse(&raw))
                    .transpose()?,
                meta: meta()?,
            })
        }
        BrowserTool::Read => {
            fields(args, &["handle", "idempotency_key"])?;
            BrowserRequest::Read(ReadRequest {
                handle: handle(args, "handle")?,
                meta: meta()?,
            })
        }
        BrowserTool::Find => {
            fields(args, &["handle", "query", "max_items", "idempotency_key"])?;
            BrowserRequest::Find(FindRequest {
                handle: handle(args, "handle")?,
                query: opt_string(args, "query")?,
                max_items: number_u16(args, "max_items")?,
                meta: meta()?,
            })
        }
        BrowserTool::Screenshot => {
            fields(
                args,
                &[
                    "handle",
                    "artifact_id",
                    "format",
                    "full_page",
                    "idempotency_key",
                ],
            )?;
            BrowserRequest::Screenshot(ScreenshotRequest {
                handle: handle(args, "handle")?,
                artifact_id: string(args, "artifact_id")?,
                format: format(args, "format")?,
                full_page: boolean(args, "full_page")?,
                meta: meta()?,
            })
        }
        BrowserTool::Wait => {
            fields(
                args,
                &[
                    "handle",
                    "condition",
                    "value",
                    "timeout_ms",
                    "idempotency_key",
                ],
            )?;
            let condition = match string(args, "condition")?.as_str() {
                "load" => WaitCondition::Load,
                "text" => WaitCondition::Text(string(args, "value")?),
                "url_contains" => WaitCondition::UrlContains(string(args, "value")?),
                "selector" => WaitCondition::Selector(string(args, "value")?),
                _ => return Err(BrowserError::InvalidRequest("condition")),
            };
            BrowserRequest::Wait(WaitRequest {
                handle: handle(args, "handle")?,
                condition,
                timeout_ms: number_u64(args, "timeout_ms")?,
                meta: meta()?,
            })
        }
        BrowserTool::Scroll => {
            fields(args, &["handle", "delta_x", "delta_y", "idempotency_key"])?;
            BrowserRequest::Scroll(ScrollRequest {
                handle: handle(args, "handle")?,
                delta_x: number_i32(args, "delta_x")?,
                delta_y: number_i32(args, "delta_y")?,
                meta: meta()?,
            })
        }
        BrowserTool::Hover => {
            fields(args, &["handle", "reference", "idempotency_key"])?;
            BrowserRequest::Hover(HoverRequest {
                handle: handle(args, "handle")?,
                reference: string(args, "reference")?,
                meta: meta()?,
            })
        }
        BrowserTool::Act => {
            fields(
                args,
                &[
                    "handle",
                    "action",
                    "reference",
                    "role",
                    "name",
                    "value",
                    "key",
                    "page_digest",
                    "idempotency_key",
                ],
            )?;
            BrowserRequest::Act(ActRequest {
                handle: handle(args, "handle")?,
                action: action(args, "action")?,
                reference: string(args, "reference")?,
                role: opt_string(args, "role")?,
                name: opt_string(args, "name")?,
                value: opt_string(args, "value")?.map(SensitiveString::new),
                key: opt_string(args, "key")?,
                page_digest: digest(args, "page_digest")?,
                meta: meta()?,
            })
        }
        BrowserTool::Upload => {
            fields(
                args,
                &["handle", "reference", "artifact_id", "idempotency_key"],
            )?;
            BrowserRequest::Upload(UploadRequest {
                handle: handle(args, "handle")?,
                reference: string(args, "reference")?,
                artifact_id: string(args, "artifact_id")?,
                meta: meta()?,
            })
        }
        BrowserTool::Handoff => {
            fields(args, &["handle", "reason", "timeout_ms", "idempotency_key"])?;
            BrowserRequest::Handoff(HandoffRequest {
                handle: handle(args, "handle")?,
                reason: string(args, "reason")?,
                timeout_ms: number_u64(args, "timeout_ms")?,
                meta: meta()?,
            })
        }
        BrowserTool::CaptureNetwork => {
            fields(args, &["handle", "duration_ms", "idempotency_key"])?;
            BrowserRequest::CaptureNetwork(CaptureNetworkRequest {
                handle: handle(args, "handle")?,
                duration_ms: number_u64(args, "duration_ms")?,
                meta: meta()?,
            })
        }
        BrowserTool::CaptureConsole => {
            fields(args, &["handle", "idempotency_key"])?;
            BrowserRequest::CaptureConsole(CaptureConsoleRequest {
                handle: handle(args, "handle")?,
                meta: meta()?,
            })
        }
        BrowserTool::Record => {
            fields(
                args,
                &["handle", "artifact_id", "duration_ms", "idempotency_key"],
            )?;
            BrowserRequest::Record(RecordRequest {
                handle: handle(args, "handle")?,
                artifact_id: string(args, "artifact_id")?,
                duration_ms: number_u64(args, "duration_ms")?,
                meta: meta()?,
            })
        }
        BrowserTool::TabsClose => {
            fields(args, &["handle", "idempotency_key"])?;
            BrowserRequest::TabsClose(TabsCloseRequest {
                handle: handle(args, "handle")?,
                meta: meta()?,
            })
        }
        BrowserTool::ProfileBind => {
            fields(args, &["profile_id", "idempotency_key"])?;
            BrowserRequest::ProfileBind(ProfileBindRequest {
                profile_id: ProfileId::parse(&string(args, "profile_id")?)?,
                meta: meta()?,
            })
        }
    };
    out.validate()?;
    Ok(out)
}

fn fields(args: &Map<String, Value>, allowed: &[&str]) -> BrowserResult<()> {
    for key in args.keys() {
        if !allowed.contains(&key.as_str())
            || FORBIDDEN.iter().any(|bad| key.eq_ignore_ascii_case(bad))
        {
            return Err(BrowserError::InvalidRequest("argument"));
        }
    }
    Ok(())
}

fn string(args: &Map<String, Value>, key: &'static str) -> BrowserResult<String> {
    let value = args
        .get(key)
        .and_then(Value::as_str)
        .ok_or(BrowserError::InvalidRequest(key))?;
    if value.is_empty() {
        return Err(BrowserError::InvalidRequest(key));
    }
    Ok(value.to_owned())
}

fn opt_string(args: &Map<String, Value>, key: &'static str) -> BrowserResult<Option<String>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => string(args, key).map(Some),
    }
}

fn boolean(args: &Map<String, Value>, key: &'static str) -> BrowserResult<bool> {
    args.get(key)
        .and_then(Value::as_bool)
        .ok_or(BrowserError::InvalidRequest(key))
}

fn number_u64(args: &Map<String, Value>, key: &'static str) -> BrowserResult<u64> {
    args.get(key)
        .and_then(Value::as_u64)
        .ok_or(BrowserError::InvalidRequest(key))
}

fn number_i32(args: &Map<String, Value>, key: &'static str) -> BrowserResult<i32> {
    args.get(key)
        .and_then(Value::as_i64)
        .and_then(|value| i32::try_from(value).ok())
        .ok_or(BrowserError::InvalidRequest(key))
}

fn number_u16(args: &Map<String, Value>, key: &'static str) -> BrowserResult<u16> {
    args.get(key)
        .and_then(Value::as_u64)
        .and_then(|value| u16::try_from(value).ok())
        .ok_or(BrowserError::InvalidRequest(key))
}

fn handle(args: &Map<String, Value>, key: &'static str) -> BrowserResult<TabHandle> {
    TabHandle::parse(&string(args, key)?)
}

fn digest(args: &Map<String, Value>, key: &'static str) -> BrowserResult<ContentHash> {
    ContentHash::from_hex(&string(args, key)?).map_err(|_| BrowserError::InvalidRequest(key))
}

fn action(args: &Map<String, Value>, key: &'static str) -> BrowserResult<ActAction> {
    match string(args, key)?.as_str() {
        "click" => Ok(ActAction::Click),
        "fill" => Ok(ActAction::Fill),
        "type" => Ok(ActAction::Type),
        "press" => Ok(ActAction::Press),
        "select" => Ok(ActAction::Select),
        "drag" => Ok(ActAction::Drag),
        _ => Err(BrowserError::InvalidRequest(key)),
    }
}

fn format(args: &Map<String, Value>, key: &'static str) -> BrowserResult<ScreenshotFormat> {
    match string(args, key)?.as_str() {
        "jpeg" => Ok(ScreenshotFormat::Jpeg),
        "png" => Ok(ScreenshotFormat::Png),
        "webp" => Ok(ScreenshotFormat::Webp),
        _ => Err(BrowserError::InvalidRequest(key)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::class::ApprovalClass;
    use serde_json::json;

    #[test]
    fn descriptors_keep_the_web_family_and_class_shape() {
        let descriptor = ToolDescriptor::new(BrowserTool::Read, ApprovalClass::A2);
        assert_eq!(descriptor.name, "browser.read");
        assert_eq!(descriptor.family, crate::class::BrowserFamily::Browser);
        assert_eq!(descriptor.class, ApprovalClass::A2);
        assert!(descriptor.idempotent);
        assert_eq!(
            ToolDescriptor::new(BrowserTool::Act, ApprovalClass::A2).class,
            ApprovalClass::A2
        );
        assert!(!ToolDescriptor::new(BrowserTool::Act, ApprovalClass::A2).idempotent);
    }

    #[test]
    fn a_model_call_parses_only_allowlisted_fields() {
        let call = ToolCall::new(
            "browser.act",
            json!({
                "handle": TabHandle::from_u128(1).as_str(),
                "action": "click",
                "reference": "e42",
                "page_digest": ContentHash::compute_bytes(b"page").to_string()
            }),
        );
        let request = parse_call(&call).unwrap();
        assert_eq!(request.tool(), BrowserTool::Act);
    }

    #[test]
    fn raw_primitives_and_credential_fields_are_refused() {
        for name in ["eval", "browser.eval", "browser.raw_eval", "settings"] {
            assert_eq!(
                parse_call(&ToolCall::new(name, json!({}))),
                Err(BrowserError::UnknownTool)
            );
        }
        let handle = TabHandle::from_u128(1).as_str().to_owned();
        for extra in [
            json!({ "cookie": "session=abc" }),
            json!({ "token": "abc" }),
            json!({ "password": "hunter2" }),
            json!({ "browser_id": "chrome-1" }),
            json!({ "tab_id": 7 }),
            json!({ "path": "/home/pastor/profile" }),
            json!({ "approval": {} }),
            json!({ "unexpected": 1 }),
        ] {
            let mut args = json!({
                "handle": handle,
                "action": "click",
                "reference": "e42",
                "page_digest": ContentHash::compute_bytes(b"page").to_string()
            });
            let object = args.as_object_mut().unwrap();
            for (key, value) in extra.as_object().unwrap() {
                object.insert(key.clone(), value.clone());
            }
            assert_eq!(
                parse_call(&ToolCall::new("browser.act", args)),
                Err(BrowserError::InvalidRequest("argument"))
            );
        }
    }

    #[test]
    fn a_missing_session_grant_fails_closed_before_dispatch() {
        let bot = BotId::from_ulid(ulid::Ulid::new());
        let run = RunId::from_ulid(ulid::Ulid::new());
        let principal =
            Principal::new(bot, run, "ws", crate::authorization::BrowserGrant::empty()).unwrap();
        assert_eq!(
            NoSessionGrants.authorize(
                &principal,
                BrowserTool::Read,
                None,
                None,
                None,
                Timestamp::from_millis(1)
            ),
            Err(BrowserError::SessionGrantRequired)
        );
    }

    fn grant_fixture() -> (
        Principal,
        ProfileId,
        TabHandle,
        Origin,
        MemoryGrantRepository,
        GrantSessionPort,
    ) {
        let bot = BotId::from_ulid(ulid::Ulid::new());
        let run = RunId::from_ulid(ulid::Ulid::new());
        let profile = ProfileId::for_run(run);
        let handle = TabHandle::from_u128(7);
        let origin = Origin::parse("https://example.com").unwrap();
        let grant = SessionGrant {
            grant_id: "grant-test".into(),
            bot_id: bot,
            run_id: run,
            profile_id: profile.clone(),
            tab_handle: Some(handle.clone()),
            origins: [origin.clone()].into_iter().collect(),
            verbs: [SessionVerb::Read, SessionVerb::Act].into_iter().collect(),
            expires_at: Timestamp::from_millis(100),
            revoked_at: None,
            approval_id: "approval-test".into(),
        };
        let repository = MemoryGrantRepository::new();
        repository.put(grant);
        let principal =
            Principal::new(bot, run, "ws", crate::authorization::BrowserGrant::empty()).unwrap();
        (
            principal,
            profile,
            handle,
            origin,
            repository.clone(),
            GrantSessionPort::new(Arc::new(repository)),
        )
    }

    #[test]
    fn grant_port_checks_revocation_and_pinned_handle() {
        let (principal, profile, handle, origin, repository, port) = grant_fixture();
        let now = Timestamp::from_millis(50);
        assert_eq!(
            port.authorize(
                &principal,
                BrowserTool::Read,
                Some(&handle),
                Some(&profile),
                Some(&origin),
                now,
            ),
            Ok(())
        );
        assert_eq!(
            port.authorize(
                &principal,
                BrowserTool::Read,
                None,
                Some(&profile),
                Some(&origin),
                now,
            ),
            Err(BrowserError::SessionGrantRequired)
        );
        assert_eq!(
            port.authorize(
                &principal,
                BrowserTool::Read,
                Some(&handle),
                Some(&profile),
                Some(&origin),
                Timestamp::from_millis(101),
            ),
            Err(BrowserError::SessionGrantRequired)
        );
        assert!(repository.revoke(
            principal.bot_id,
            principal.run_id,
            &profile,
            Timestamp::from_millis(60)
        ));
        assert_eq!(
            port.authorize(
                &principal,
                BrowserTool::Read,
                Some(&handle),
                Some(&profile),
                Some(&origin),
                now,
            ),
            Err(BrowserError::SessionGrantRequired)
        );
    }

    #[test]
    fn grant_port_checks_origin_and_profile_without_origin() {
        let (principal, profile, handle, _origin, _repository, port) = grant_fixture();
        let now = Timestamp::from_millis(50);
        let other = Origin::parse("https://other.example").unwrap();
        assert_eq!(
            port.authorize(
                &principal,
                BrowserTool::Read,
                Some(&handle),
                Some(&profile),
                Some(&other),
                now,
            ),
            Err(BrowserError::SessionGrantRequired)
        );
        // A missing origin still needs a live grant for the resolved profile;
        // status stays on the capability fence (no profile resolved).
        assert_eq!(
            port.authorize(&principal, BrowserTool::Status, None, None, None, now,),
            Ok(())
        );
        assert_eq!(
            port.authorize(
                &principal,
                BrowserTool::ProfileBind,
                Some(&handle),
                Some(&profile),
                None,
                now,
            ),
            Ok(())
        );
    }

    #[test]
    fn tool_call_debug_never_formats_arguments() {
        let call = ToolCall::new("browser.act", json!({"value": "sentinel-secret"}));
        let rendered = format!("{call:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains("sentinel-secret"));
    }

    #[test]
    fn session_grant_is_bound_to_profile_and_scope() {
        let bot = BotId::from_ulid(ulid::Ulid::new());
        let run = RunId::from_ulid(ulid::Ulid::new());
        let profile = ProfileId::for_run(run);
        let other_profile = ProfileId::for_bot(bot);
        let origin = Origin::parse("https://example.com").unwrap();
        let pinned_handle = TabHandle::from_u128(1);
        let grant = SessionGrant {
            grant_id: "grant-1".into(),
            bot_id: bot,
            run_id: run,
            profile_id: profile.clone(),
            tab_handle: Some(pinned_handle.clone()),
            origins: [origin.clone()].into_iter().collect(),
            verbs: [SessionVerb::Read].into_iter().collect(),
            expires_at: Timestamp::from_millis(100),
            revoked_at: None,
            approval_id: "approval-1".into(),
        };
        assert!(grant.covers(
            Timestamp::from_millis(50),
            bot,
            run,
            &profile,
            Some(&pinned_handle),
            BrowserTool::Read,
            &origin
        ));
        assert!(!grant.covers(
            Timestamp::from_millis(50),
            bot,
            run,
            &other_profile,
            Some(&pinned_handle),
            BrowserTool::Read,
            &origin
        ));
        assert!(!grant.covers(
            Timestamp::from_millis(101),
            bot,
            run,
            &profile,
            Some(&pinned_handle),
            BrowserTool::Read,
            &origin
        ));
        assert!(!grant.covers(
            Timestamp::from_millis(50),
            bot,
            run,
            &profile,
            Some(&pinned_handle),
            BrowserTool::Act,
            &origin
        ));
        assert!(!grant.covers(
            Timestamp::from_millis(50),
            bot,
            run,
            &profile,
            None,
            BrowserTool::Read,
            &origin
        ));
    }
}
