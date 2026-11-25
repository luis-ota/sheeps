//! Browser slice of the Sheeps `ToolGateway`.
//!
//! The gateway authorizes, canonicalizes, classifies, audits, and dispatches.
//! It does not expose Browse to the bot: requests contain only `browser.*`
//! names, opaque handles, artifact ids, and exact approval proofs.

mod guard;
#[cfg(test)]
mod tests;

use guard::{capture_outcome, require_running, session_origin};

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use sheeps_core::ids::BotId;
use sheeps_core::ports::Clock;
use sheeps_core::time::Timestamp;

use crate::adapter::{AdapterAction, BrowseAdapter, HandoffOutcome};
use crate::artifact::ArtifactStore;
use crate::audit::{AuditDecision, AuditEvent, AuditSink};
use crate::authorization::Principal;
use crate::class::{ApprovalClass, BrowserTool, ToolDescriptor};
use crate::error::{BrowserError, BrowserResult};
use crate::limits::{BrowserLimits, QuotaLedger};
use crate::origin::OriginPolicy;
use crate::profile::{DataClass, ProfileBinding, ProfileKind, ProfileRegistry};
use crate::protocol::*;
use crate::session::{HandleGenerator, SessionRegistry, SessionState};
use crate::text::{Provenance, sanitize_text};

/// The `ToolGateway` surface used by the coordinator.
pub trait ToolGateway {
    /// Authorize and dispatch one typed browser request.
    fn invoke(
        &mut self,
        principal: &Principal,
        request: BrowserRequest,
    ) -> BrowserResult<ToolOutcome>;

    /// Tools visible to this principal, already filtered by grant and ceiling.
    fn catalog(&self, principal: &Principal) -> BrowserResult<Vec<ToolDescriptor>>;
}

/// Browser implementation of the gateway.
pub struct BrowserGateway {
    adapter: Box<dyn BrowseAdapter>,
    sessions: SessionRegistry,
    profiles: ProfileRegistry,
    artifacts: Box<dyn ArtifactStore>,
    handles: Box<dyn HandleGenerator>,
    clock: Box<dyn Clock>,
    audit: Box<dyn AuditSink>,
    limits: BrowserLimits,
    quotas: QuotaLedger,
    policy_version: u64,
    origin_policy: OriginPolicy,
    idempotency: BTreeMap<(BotId, String), (BrowserTool, ToolOutcome)>,
}

impl BrowserGateway {
    /// Build a gateway. The adapter is private to the gateway from here on.
    pub fn new(
        adapter: Box<dyn BrowseAdapter>,
        artifacts: Box<dyn ArtifactStore>,
        handles: Box<dyn HandleGenerator>,
        clock: Box<dyn Clock>,
        audit: Box<dyn AuditSink>,
    ) -> Self {
        Self {
            adapter,
            sessions: SessionRegistry::default(),
            profiles: ProfileRegistry::default(),
            artifacts,
            handles,
            clock,
            audit,
            limits: BrowserLimits::default(),
            quotas: QuotaLedger::default(),
            policy_version: 1,
            origin_policy: OriginPolicy::public_web(),
            idempotency: BTreeMap::new(),
        }
    }

    /// Replace the limits.
    pub fn with_limits(mut self, limits: BrowserLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Replace the egress policy.
    pub fn with_origin_policy(mut self, policy: OriginPolicy) -> Self {
        self.origin_policy = policy;
        self
    }

    /// Set the policy version bound into approvals.
    pub const fn with_policy_version(mut self, version: u64) -> Self {
        self.policy_version = version;
        self
    }

    /// Register an already-approved profile binding.
    pub fn register_profile(&mut self, binding: ProfileBinding) -> BrowserResult<()> {
        self.profiles.insert(binding)
    }

    fn dispatch(
        &mut self,
        principal: &Principal,
        request: BrowserRequest,
    ) -> BrowserResult<ToolOutcome> {
        let tool = request.tool();
        if !principal.grant.allows_tool(tool) {
            return Err(BrowserError::UnknownTool);
        }
        let meta = request.meta();
        if let Some(key) = &meta.idempotency_key {
            if key.is_empty() || key.len() > 256 {
                return Err(BrowserError::InvalidRequest("idempotency_key"));
            }
            if tool.idempotent() {
                if let Some((cached_tool, outcome)) =
                    self.idempotency.get(&(principal.bot_id, key.clone()))
                {
                    if *cached_tool != tool {
                        return Err(BrowserError::Conflict);
                    }
                    return Ok(outcome.clone());
                }
            }
        }
        let outcome = self.dispatch_inner(principal, &request)?;
        if tool.idempotent() && !matches!(&outcome, ToolOutcome::NeedsApproval(_)) {
            if let Some(key) = meta.idempotency_key {
                self.idempotency
                    .insert((principal.bot_id, key), (tool, outcome.clone()));
            }
        }
        Ok(outcome)
    }

    fn dispatch_inner(
        &mut self,
        principal: &Principal,
        request: &BrowserRequest,
    ) -> BrowserResult<ToolOutcome> {
        let tool = request.tool();
        let now = self.clock.now();
        let meta = request.meta();
        let material = request.operation_material();
        match request {
            BrowserRequest::Status(_) => {
                let status = self.adapter.status()?;
                Ok(ToolOutcome::Status(status))
            }
            BrowserRequest::Open(request) => self.open(principal, request, &meta, now),
            BrowserRequest::Read(request) => {
                let (session, binding) = self.session_scope(principal, &request.handle, now)?;
                let class = self.class_for(principal, tool, &binding)?;
                self.require_clearance(principal, &binding, tool)?;
                if let Some(gate) = self.gate(
                    principal,
                    tool,
                    class,
                    &binding,
                    Some(&session),
                    Some(&request.handle),
                    session.page_digest(),
                    &material,
                    meta.approval.as_ref(),
                    now,
                )? {
                    return Ok(ToolOutcome::NeedsApproval(gate));
                }
                let text = self
                    .adapter
                    .read_text(session.browse_tab, self.limits.max_read_bytes)?;
                let clean = sanitize_text(&text.text, self.limits.max_read_bytes);
                let page = self.apply_page(&session, &text.page, now)?;
                let provenance = Provenance::new(page.origin, &clean.text, now);
                Ok(ToolOutcome::Text(ReadOutcome {
                    bytes: clean.bytes,
                    truncated: clean.truncated || text.truncated,
                    text: clean.text,
                    provenance,
                }))
            }
            BrowserRequest::Find(request) => {
                let (session, binding) = self.session_scope(principal, &request.handle, now)?;
                let class = self.class_for(principal, tool, &binding)?;
                self.require_clearance(principal, &binding, tool)?;
                if let Some(gate) = self.gate(
                    principal,
                    tool,
                    class,
                    &binding,
                    Some(&session),
                    Some(&request.handle),
                    session.page_digest(),
                    &material,
                    meta.approval.as_ref(),
                    now,
                )? {
                    return Ok(ToolOutcome::NeedsApproval(gate));
                }
                let snapshot = self
                    .adapter
                    .snapshot(session.browse_tab, request.max_items)?;
                let clean = sanitize_text(&snapshot.outline, self.limits.max_snapshot_bytes);
                let page = self.apply_page(&session, &snapshot.page, now)?;
                let provenance = Provenance::new(page.origin, &clean.text, now);
                Ok(ToolOutcome::Snapshot(SnapshotResult {
                    outline: clean.text,
                    truncated: clean.truncated || snapshot.truncated,
                    page_digest: page.digest,
                    url: page.url,
                    provenance,
                }))
            }
            BrowserRequest::Screenshot(request) => {
                let (session, binding) = self.session_scope(principal, &request.handle, now)?;
                let class = self.class_for(principal, tool, &binding)?;
                self.require_clearance(principal, &binding, tool)?;
                if let Some(gate) = self.gate(
                    principal,
                    tool,
                    class,
                    &binding,
                    Some(&session),
                    Some(&request.handle),
                    session.page_digest(),
                    &material,
                    meta.approval.as_ref(),
                    now,
                )? {
                    return Ok(ToolOutcome::NeedsApproval(gate));
                }
                let path = self.artifacts.stage_path(
                    principal.run_id,
                    &request.artifact_id,
                    request.format.extension(),
                )?;
                let shot = self.adapter.screenshot(
                    session.browse_tab,
                    &path,
                    request.format,
                    request.full_page,
                )?;
                let _ = self.apply_page(&session, &shot.page, now)?;
                let receipt = self.artifacts.commit(
                    principal.run_id,
                    &request.artifact_id,
                    &shot.path,
                    self.limits.max_screenshot_bytes,
                    binding.class,
                )?;
                Ok(ToolOutcome::Screenshot(receipt))
            }
            BrowserRequest::Wait(request) => {
                let (session, _) = self.session_scope(principal, &request.handle, now)?;
                let wait = self.adapter.wait(
                    session.browse_tab,
                    &request.condition,
                    request.timeout_ms,
                )?;
                let page = self.apply_page(&session, &wait.page, now)?;
                Ok(ToolOutcome::Wait(WaitOutcome {
                    matched: wait.matched,
                    url: page.url,
                    page_digest: page.digest,
                }))
            }
            BrowserRequest::Scroll(request) => {
                let (session, _) = self.session_scope(principal, &request.handle, now)?;
                let result =
                    self.adapter
                        .scroll(session.browse_tab, request.delta_x, request.delta_y)?;
                let page = self.apply_page(&session, &result.page, now)?;
                Ok(ToolOutcome::Action(ActionOutcome {
                    action: "scroll".to_owned(),
                    url: page.url,
                    page_digest: page.digest,
                }))
            }
            BrowserRequest::Hover(request) => {
                let (session, _) = self.session_scope(principal, &request.handle, now)?;
                let result = self.adapter.hover(session.browse_tab, &request.reference)?;
                let page = self.apply_page(&session, &result.page, now)?;
                Ok(ToolOutcome::Action(ActionOutcome {
                    action: "hover".to_owned(),
                    url: page.url,
                    page_digest: page.digest,
                }))
            }
            BrowserRequest::Act(request) => {
                let (session, binding) = self.session_scope(principal, &request.handle, now)?;
                require_running(&session)?;
                self.refuse_writes(&session, &binding)?;
                let class = self.class_for(principal, tool, &binding)?;
                if session.page_digest() != Some(request.page_digest) {
                    return Err(BrowserError::Conflict);
                }
                if let Some(gate) = self.gate(
                    principal,
                    tool,
                    class,
                    &binding,
                    Some(&session),
                    Some(&request.handle),
                    Some(request.page_digest),
                    &material,
                    meta.approval.as_ref(),
                    now,
                )? {
                    return Ok(ToolOutcome::NeedsApproval(gate));
                }
                self.quotas.charge_action(
                    principal.bot_id,
                    now,
                    self.limits.max_actions_per_minute,
                )?;
                let action = AdapterAction {
                    action: request.action,
                    reference: request.reference.clone(),
                    role: request.role.clone(),
                    name: request.name.clone(),
                    value: request.value.clone(),
                    key: request.key.clone(),
                };
                let result = self.adapter.act(session.browse_tab, &action)?;
                let page = self.apply_page(&session, &result.page, now)?;
                Ok(ToolOutcome::Action(ActionOutcome {
                    action: request.action.as_str().to_owned(),
                    url: page.url,
                    page_digest: page.digest,
                }))
            }
            BrowserRequest::Upload(request) => {
                let (session, binding) = self.session_scope(principal, &request.handle, now)?;
                require_running(&session)?;
                self.refuse_writes(&session, &binding)?;
                let class = self.class_for(principal, tool, &binding)?;
                let path = self.artifacts.upload_path(
                    principal.run_id,
                    &request.artifact_id,
                    self.limits.max_upload_bytes,
                )?;
                if let Some(gate) = self.gate(
                    principal,
                    tool,
                    class,
                    &binding,
                    Some(&session),
                    Some(&request.handle),
                    session.page_digest(),
                    &material,
                    meta.approval.as_ref(),
                    now,
                )? {
                    return Ok(ToolOutcome::NeedsApproval(gate));
                }
                let result = self
                    .adapter
                    .upload(session.browse_tab, &request.reference, &path)?;
                let page = self.apply_page(&session, &result.page, now)?;
                Ok(ToolOutcome::Action(ActionOutcome {
                    action: "upload".to_owned(),
                    url: page.url,
                    page_digest: page.digest,
                }))
            }
            BrowserRequest::Download(_) => Err(BrowserError::Unavailable("download")),
            BrowserRequest::Handoff(request) => {
                let (session, _) = self.session_scope(principal, &request.handle, now)?;
                self.sessions
                    .set_state(&request.handle, SessionState::BlockedHuman, now)?;
                let outcome = self.adapter.handoff(
                    session.browse_tab,
                    &request.reason,
                    request.timeout_ms,
                )?;
                match outcome {
                    HandoffOutcome::Continued => {
                        self.sessions
                            .set_state(&request.handle, SessionState::Running, now)?;
                        Ok(ToolOutcome::Handoff(HandoffReport {
                            outcome,
                            page_digest: session.page_digest(),
                        }))
                    }
                    HandoffOutcome::TimedOut => {
                        self.sessions
                            .set_state(&request.handle, SessionState::Unknown, now)?;
                        Err(BrowserError::HandoffTimeout)
                    }
                    HandoffOutcome::Closed => {
                        self.sessions
                            .set_state(&request.handle, SessionState::Unknown, now)?;
                        Err(BrowserError::TabGone)
                    }
                }
            }
            BrowserRequest::CaptureNetwork(request) => {
                let (session, binding) = self.session_scope(principal, &request.handle, now)?;
                let class = self.class_for(principal, tool, &binding)?;
                self.require_clearance(principal, &binding, tool)?;
                if let Some(gate) = self.gate(
                    principal,
                    tool,
                    class,
                    &binding,
                    Some(&session),
                    Some(&request.handle),
                    session.page_digest(),
                    &material,
                    meta.approval.as_ref(),
                    now,
                )? {
                    return Ok(ToolOutcome::NeedsApproval(gate));
                }
                let capture = self.adapter.capture_network(
                    session.browse_tab,
                    request.duration_ms,
                    self.limits.max_capture_bytes,
                )?;
                Ok(ToolOutcome::Capture(capture_outcome(
                    capture,
                    session_origin(&session)?,
                    self.limits.max_capture_bytes,
                )))
            }
            BrowserRequest::CaptureConsole(request) => {
                let (session, binding) = self.session_scope(principal, &request.handle, now)?;
                let class = self.class_for(principal, tool, &binding)?;
                self.require_clearance(principal, &binding, tool)?;
                if let Some(gate) = self.gate(
                    principal,
                    tool,
                    class,
                    &binding,
                    Some(&session),
                    Some(&request.handle),
                    session.page_digest(),
                    &material,
                    meta.approval.as_ref(),
                    now,
                )? {
                    return Ok(ToolOutcome::NeedsApproval(gate));
                }
                let capture = self
                    .adapter
                    .capture_console(session.browse_tab, self.limits.max_console_bytes)?;
                Ok(ToolOutcome::Capture(capture_outcome(
                    capture,
                    session_origin(&session)?,
                    self.limits.max_console_bytes,
                )))
            }
            BrowserRequest::Record(request) => {
                let (session, binding) = self.session_scope(principal, &request.handle, now)?;
                require_running(&session)?;
                self.refuse_writes(&session, &binding)?;
                let class = self.class_for(principal, tool, &binding)?;
                self.require_clearance(principal, &binding, tool)?;
                if let Some(gate) = self.gate(
                    principal,
                    tool,
                    class,
                    &binding,
                    Some(&session),
                    Some(&request.handle),
                    session.page_digest(),
                    &material,
                    meta.approval.as_ref(),
                    now,
                )? {
                    return Ok(ToolOutcome::NeedsApproval(gate));
                }
                let path =
                    self.artifacts
                        .stage_path(principal.run_id, &request.artifact_id, "webm")?;
                let capture =
                    self.adapter
                        .record(session.browse_tab, &path, request.duration_ms)?;
                let receipt = self.artifacts.commit(
                    principal.run_id,
                    &request.artifact_id,
                    &path,
                    self.limits.max_capture_bytes,
                    binding.class,
                )?;
                let _ = capture;
                Ok(ToolOutcome::Recording(receipt))
            }
            BrowserRequest::TabsClose(request) => {
                let (session, _) = self.session_scope(principal, &request.handle, now)?;
                require_running(&session)?;
                let result = self.adapter.close_tab(session.browse_tab);
                let _ = self.sessions.remove(&request.handle);
                result?;
                Ok(ToolOutcome::Closed(request.handle.clone()))
            }
            BrowserRequest::ProfileBind(request) => {
                if request.profile.workspace_id != principal.workspace_id {
                    return Err(BrowserError::ProfileDenied);
                }
                if request.profile.kind != ProfileKind::Pastor
                    && request.profile.bot_id != Some(principal.bot_id)
                {
                    return Err(BrowserError::ProfileDenied);
                }
                if !principal.grant.allows_profile(&request.profile.id) {
                    return Err(BrowserError::ProfileDenied);
                }
                let class = self.class_for(principal, tool, &request.profile)?;
                if let Some(gate) = self.gate(
                    principal,
                    tool,
                    class,
                    &request.profile,
                    None,
                    None,
                    None,
                    &material,
                    meta.approval.as_ref(),
                    now,
                )? {
                    return Ok(ToolOutcome::NeedsApproval(gate));
                }
                self.profiles.insert(request.profile.clone())?;
                Ok(ToolOutcome::ProfileBound(request.profile.id.clone()))
            }
            BrowserRequest::PastorLend(request) => {
                let (session, binding) = self.session_scope(principal, &request.handle, now)?;
                if binding.kind != ProfileKind::Pastor
                    || !binding.read_only
                    || !request.read_only
                    || !session.read_only
                {
                    return Err(BrowserError::ProfileDenied);
                }
                let class = self.class_for(principal, tool, &binding)?;
                if let Some(gate) = self.gate(
                    principal,
                    tool,
                    class,
                    &binding,
                    Some(&session),
                    Some(&request.handle),
                    session.page_digest(),
                    &material,
                    meta.approval.as_ref(),
                    now,
                )? {
                    return Ok(ToolOutcome::NeedsApproval(gate));
                }
                Ok(ToolOutcome::Lent(request.handle.clone()))
            }
        }
    }
}

impl ToolGateway for BrowserGateway {
    fn invoke(
        &mut self,
        principal: &Principal,
        request: BrowserRequest,
    ) -> BrowserResult<ToolOutcome> {
        let tool = request.tool();
        let class = tool.base_class();
        let profile_hint = request.profile_hint().cloned();
        let handle = request.handle().cloned();
        let result = self.dispatch(principal, request);
        let (decision, error_code, bytes_out) = match &result {
            Ok(ToolOutcome::NeedsApproval(_)) => (AuditDecision::NeedsApproval, None, 0),
            Ok(outcome) => (
                if class == ApprovalClass::A1 {
                    AuditDecision::Notified
                } else {
                    AuditDecision::Allowed
                },
                None,
                outcome.bytes_out(),
            ),
            Err(error) => (AuditDecision::Denied, Some(error.code()), 0),
        };
        self.audit.record(AuditEvent {
            occurred_at: self.clock.now(),
            tool,
            class,
            decision,
            bot_id: principal.bot_id,
            run_id: principal.run_id,
            workspace_id: principal.workspace_id.clone(),
            profile_id: profile_hint,
            tab_handle: handle,
            origin: None,
            page_digest: None,
            error_code,
            bytes_out,
        });
        result
    }

    fn catalog(&self, principal: &Principal) -> BrowserResult<Vec<ToolDescriptor>> {
        let data_class = principal
            .grant
            .profiles
            .iter()
            .filter_map(|profile| self.profiles.get(profile))
            .map(|binding| binding.class)
            .max()
            .unwrap_or(DataClass::Public);
        let mut catalog = Vec::new();
        for tool in &principal.grant.tools {
            let class = tool.class_for(data_class);
            if class.fits(principal.grant.max_class) {
                catalog.push(ToolDescriptor::new(*tool, class));
            }
        }
        catalog.sort_by_key(|descriptor| descriptor.name.clone());
        Ok(catalog)
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or_default();
        Timestamp::from_millis(millis as u64)
    }
}

/// Convenience clock backed by an atomic counter, for local tests.
#[derive(Debug, Clone)]
pub struct TestClock {
    millis: Arc<AtomicU64>,
}

impl TestClock {
    /// Start at a chosen millisecond.
    pub fn new(millis: u64) -> Self {
        Self {
            millis: Arc::new(AtomicU64::new(millis)),
        }
    }

    /// Advance the clock.
    pub fn advance(&self, millis: u64) {
        self.millis.fetch_add(millis, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_millis(self.millis.load(Ordering::SeqCst))
    }
}
