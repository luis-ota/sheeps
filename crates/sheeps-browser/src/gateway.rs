//! Browser slice of the Sheeps `ToolGateway`.
//!
//! The gateway authorizes, canonicalizes, classifies, audits, and dispatches.
//! It does not expose Browse to the bot: requests contain only `browser.*`
//! names, opaque handles, artifact ids, and exact approval proofs, and no
//! adapter type appears in an outcome.
//!
//! Scope: F0 (public read-only) and F1 (login by human handoff) are **partial**
//! until the real Browse wire is validated end-to-end.
//!
//! `runtime::SessionGrant` is a distinct, revocable record checked from the
//! coordinator's repository on every call. Every dispatch writes a durable
//! content-free audit intent before the adapter call and a terminal event
//! after it; an orphaned intent is reconciled as `Unknown`. Real profiles are
//! opened only when the adapter proves exclusive browser storage, and capture
//! tools fail closed with `Unavailable("capture_disabled")` until a local
//! sanitizer exists. See `GAPS.md` for the remaining hardening items.

mod clocks;
mod guard;
mod idempotency;
mod runtime;
#[cfg(test)]
mod tests;

pub use clocks::{SystemClock, TestClock};

use std::collections::{BTreeMap, BTreeSet};

use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::ports::Clock;
use sheeps_core::time::Timestamp;

use crate::adapter::{AdapterAction, AdapterSnapshot, BrowseAdapter, HandoffTicket};
use crate::approval::{ApprovalKey, ApprovalLedger};
use crate::artifact::{ArtifactMetadata, ArtifactStore};
use crate::audit::{AuditDecision, AuditEvent, AuditSink};
use crate::authorization::{ContentTaint, Principal};
use crate::class::{ApprovalClass, BrowserTool, ToolDescriptor};
use crate::error::{BrowserError, BrowserResult};
use crate::limits::{BrowserLimits, QuotaLedger};
use crate::origin::{AddressResolver, OriginPolicy, PageUrl, SystemResolver};
use crate::profile::{
    DataClass, MemoryProfileAuthStore, ProfileAuthStore, ProfileBinding, ProfileFiles, ProfileId,
    ProfileRegistry, open_ephemeral,
};
use crate::protocol::*;
use crate::session::{BrowserSession, HandleGenerator, SessionRegistry, TabHandle};
use crate::text::{OpaqueText, Provenance, sanitize_text};
use guard::{Authorization, Gate, Target, Trace, capture_outcome, session_origin, status_report};
use idempotency::{CacheKey, IdempotentEntry};

/// Extra time a handoff may run past the human timeout before it is lost.
const HANDOFF_GRACE_MS: u64 = 5_000;

/// Most idempotency entries one run may keep; each can hold page text.
const MAX_IDEMPOTENT_KEYS_PER_RUN: usize = 256;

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

/// Local step-up verifier. The gateway accepts no boolean assertion as proof;
/// the composition root verifies an operator-authenticated assertion tied to
/// this exact operation hash and consumes it (single use) before the `a3`
/// decision is recorded. Replaying the same assertion for another operation
/// must fail in the verifier.
pub trait StepUpVerifier: Send {
    /// Verify and consume a one-time assertion for this human, run, and op.
    fn verify(
        &mut self,
        human: &str,
        bot: BotId,
        run: RunId,
        op_hash: ContentHash,
        assertion: &str,
        now: Timestamp,
    ) -> BrowserResult<()>;
}

/// What `end_run` cleaned up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunEnd {
    /// Tabs closed in Browse and forgotten.
    pub closed_tabs: usize,
    /// Tabs that could not be closed; they stay `unknown` for reconciliation.
    pub failed_tabs: usize,
    /// Whether the run's ephemeral profile was erased.
    pub profile_erased: bool,
}

#[derive(Debug, Clone, Copy)]
struct PendingHandoff {
    ticket: HandoffTicket,
    deadline: Timestamp,
}

struct Ctx<'a> {
    principal: &'a Principal,
    meta: &'a RequestMeta,
    now: Timestamp,
}

macro_rules! proceed {
    ($gate:expr) => {
        match $gate? {
            Gate::Proceed(authorized) => authorized,
            Gate::Approval(request) => return Ok(ToolOutcome::NeedsApproval(request)),
        }
    };
}

/// Browser implementation of the gateway.
pub struct BrowserGateway {
    adapter: Box<dyn BrowseAdapter>,
    sessions: SessionRegistry,
    profiles: ProfileRegistry,
    offers: BTreeMap<ProfileId, ProfileBinding>,
    profile_files: Option<ProfileFiles>,
    artifacts: Box<dyn ArtifactStore>,
    handles: Box<dyn HandleGenerator>,
    clock: Box<dyn Clock>,
    audit: Box<dyn AuditSink>,
    step_up: Option<Box<dyn StepUpVerifier>>,
    limits: BrowserLimits,
    quotas: QuotaLedger,
    policy_version: u64,
    origin_policy: OriginPolicy,
    resolver: Box<dyn AddressResolver>,
    approval_key: ApprovalKey,
    approvals: ApprovalLedger,
    idempotency: BTreeMap<CacheKey, IdempotentEntry>,
    handoffs: BTreeMap<TabHandle, PendingHandoff>,
    dns_cache: BTreeMap<(String, u16), (Vec<std::net::IpAddr>, Timestamp)>,
    /// Profiles whose browser session was authenticated by a human handoff.
    /// The mark is per profile, not per tab: every tab opened later in the
    /// same profile inherits it until the profile itself is gone.
    authenticated_profiles: BTreeSet<ProfileId>,
    /// Durable persistence port for `authenticated_profiles`.
    auth_store: Box<dyn ProfileAuthStore>,
    /// Runs whose next URL came from authenticated content. A tainted URL is
    /// refused before any gate, DNS lookup, or adapter call.
    tainted_runs: BTreeSet<(BotId, RunId)>,
    open_sequence: u64,
    /// Monotonic, content-free correlation id for audit intents.
    call_sequence: u64,
    /// Pending intents not yet finalized; reconciliation turns these `Unknown`.
    pending_calls: BTreeMap<String, AuditEvent>,
    /// Whether the durable sink has been reconciled after (re)start.
    pending_reconciled: bool,
    /// Durable intents already finalized as `Unknown` in this process.
    reconciled_calls: BTreeSet<String>,
    trace: Trace,
}

impl BrowserGateway {
    /// Build a gateway. The adapter is private to the gateway from here on.
    ///
    /// The approval key is required, so a gateway can never start with a
    /// process-local key chosen inside this crate: the coordinator passes a
    /// key from its key store, and a test that wants an ephemeral one must ask
    /// for [`ApprovalKey::ephemeral`] explicitly.
    pub fn new(
        adapter: Box<dyn BrowseAdapter>,
        artifacts: Box<dyn ArtifactStore>,
        handles: Box<dyn HandleGenerator>,
        clock: Box<dyn Clock>,
        audit: Box<dyn AuditSink>,
        approval_key: ApprovalKey,
    ) -> Self {
        Self {
            adapter,
            sessions: SessionRegistry::default(),
            profiles: ProfileRegistry::default(),
            offers: BTreeMap::new(),
            profile_files: None,
            artifacts,
            handles,
            clock,
            audit,
            step_up: None,
            limits: BrowserLimits::default(),
            quotas: QuotaLedger::default(),
            policy_version: 1,
            origin_policy: OriginPolicy::public_web(),
            resolver: Box::new(SystemResolver),
            approval_key,
            approvals: ApprovalLedger::default(),
            idempotency: BTreeMap::new(),
            handoffs: BTreeMap::new(),
            dns_cache: BTreeMap::new(),
            authenticated_profiles: BTreeSet::new(),
            auth_store: Box::new(MemoryProfileAuthStore::default()),
            tainted_runs: BTreeSet::new(),
            open_sequence: 0,
            call_sequence: 0,
            pending_calls: BTreeMap::new(),
            pending_reconciled: false,
            reconciled_calls: BTreeSet::new(),
            trace: Trace::default(),
        }
    }

    /// Replace the limits. The approval TTL is clamped to one hour.
    pub fn with_limits(mut self, mut limits: BrowserLimits) -> Self {
        limits.approval_ttl_ms = limits.approval_ttl_ms.clamp(1, 60 * 60 * 1_000);
        self.limits = limits;
        self
    }

    /// Replace the egress policy.
    pub fn with_origin_policy(mut self, policy: OriginPolicy) -> Self {
        self.origin_policy = policy;
        self
    }

    /// Replace the DNS resolver used to classify a host before it is opened.
    pub fn with_resolver(mut self, resolver: Box<dyn AddressResolver>) -> Self {
        self.resolver = resolver;
        self.dns_cache.clear();
        self
    }

    /// Set the policy version bound into approvals.
    pub const fn with_policy_version(mut self, version: u64) -> Self {
        self.policy_version = version;
        self
    }

    /// Give the gateway the directory for per-run profile data.
    pub fn with_profile_files(mut self, files: ProfileFiles) -> Self {
        self.profile_files = Some(files);
        self
    }

    /// Inject the operator's local step-up verifier. Without it, every `a3`
    /// approval fails closed.
    pub fn with_step_up_verifier(mut self, verifier: Box<dyn StepUpVerifier>) -> Self {
        self.step_up = Some(verifier);
        self
    }

    /// Inject a durable profile authentication store and load any persisted
    /// authenticated profile marks across restarts.
    pub fn with_profile_auth_store(
        mut self,
        store: Box<dyn ProfileAuthStore>,
    ) -> BrowserResult<Self> {
        self.authenticated_profiles = store.load_authenticated()?;
        self.auth_store = store;
        Ok(self)
    }

    /// Gateway clock for the session-grant boundary.
    pub(crate) fn now(&self) -> Timestamp {
        self.clock.now()
    }

    /// A content-free, monotonic call id. It never contains a URL, handle, or
    /// model value; the composition root may prefix it with a run id.
    pub(crate) fn next_call_id(&mut self) -> String {
        self.call_sequence = self.call_sequence.wrapping_add(1);
        format!("call-{}", self.call_sequence)
    }

    /// Reconcile intents that never reached a terminal event (for example after
    /// a crash). Every orphan is finalized as `Unknown`: the browser effect may
    /// have happened, so the call must never be retried as if it were clean.
    pub fn reconcile_pending_calls(&mut self) -> BrowserResult<usize> {
        let orphans = std::mem::take(&mut self.pending_calls);
        let count = orphans.len();
        for (_call_id, mut intent) in orphans {
            intent.decision = AuditDecision::Unknown;
            intent.error_code = Some("E_UNKNOWN_EFFECT");
            self.audit.record(intent)?;
        }
        Ok(count)
    }

    /// Reconcile durable intents left `Pending` by a crash or an unfinished
    /// dispatch. The sink exposes them from its own durable index; each one is
    /// finalized as `Unknown` so a retry cannot silently repeat a real effect.
    pub fn reconcile_durable_pending(&mut self) -> BrowserResult<usize> {
        let orphans = self.audit.pending_intents()?;
        let mut count = 0;
        for mut intent in orphans {
            if self.pending_calls.contains_key(&intent.call_id)
                || self.reconciled_calls.contains(&intent.call_id)
            {
                continue;
            }
            intent.decision = AuditDecision::Unknown;
            intent.error_code = Some("E_UNKNOWN_EFFECT");
            self.audit.record(intent.clone())?;
            self.reconciled_calls.insert(intent.call_id);
            count += 1;
        }
        Ok(count)
    }

    /// Effective class known before dispatch: the tool class raised by the
    /// highest cleared profile in this principal's grant, capped by the grant.
    /// This is what the `Pending` intent records; dispatch may refine it from
    /// the live tab, and the terminal event records the final class.
    fn pending_class_for(&self, principal: &Principal, tool: BrowserTool) -> ApprovalClass {
        let data_class = principal
            .grant
            .profiles
            .iter()
            .filter_map(|profile| self.profiles.get(profile))
            .map(|binding| binding.class())
            .max()
            .unwrap_or(DataClass::Public);
        tool.class_for(data_class).min(principal.grant.max_class)
    }

    /// Register an already-approved profile binding (operator side).
    pub fn register_profile(&mut self, binding: ProfileBinding) -> BrowserResult<()> {
        self.profiles.insert(binding)
    }

    /// Record a decision from the trusted human coordinator, never from a bot.
    pub fn record_human_approval(
        &mut self,
        bot: BotId,
        run: RunId,
        op_hash: ContentHash,
        step_up_assertion: Option<&str>,
    ) -> BrowserResult<()> {
        let step_up = match step_up_assertion {
            Some(assertion) => {
                self.step_up
                    .as_mut()
                    .ok_or(BrowserError::Unavailable("step_up_verifier"))?
                    .verify("pastor", bot, run, op_hash, assertion, self.clock.now())?;
                true
            }
            None => false,
        };
        self.approvals
            .record_human_decision(bot, run, op_hash, step_up, self.clock.now())
    }

    /// Offer a profile a bot may later bind by id, after a human approves.
    pub fn offer_profile(&mut self, binding: ProfileBinding) -> BrowserResult<()> {
        if self.offers.contains_key(binding.id()) || self.profiles.get(binding.id()).is_some() {
            return Err(BrowserError::ProfileDenied);
        }
        self.offers.insert(binding.id().clone(), binding);
        Ok(())
    }

    /// Create the run's ephemeral profile in the gateway's one registry.
    pub fn open_run_profile(
        &mut self,
        bot: BotId,
        run: RunId,
        workspace_id: &str,
        class: DataClass,
    ) -> BrowserResult<ProfileBinding> {
        let files = self
            .profile_files
            .as_ref()
            .ok_or(BrowserError::Unavailable("profile_files"))?;
        Ok(open_ephemeral(files, &mut self.profiles, bot, run, workspace_id, class)?.binding)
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
        // A URL that came from an authenticated read is tainted. It is never
        // a grant, an origin approval, or a new public navigation, whatever
        // its host looks like. The check runs before DNS and before the gate.
        if tool == BrowserTool::Open
            && (principal.taint == ContentTaint::Authenticated
                || self
                    .tainted_runs
                    .contains(&(principal.bot_id, principal.run_id)))
        {
            return Err(BrowserError::TaintedUrl);
        }
        request.validate()?;
        let meta = request.meta();
        let cache_key = match &meta.idempotency_key {
            Some(key) => {
                if key.is_empty() || key.len() > 256 {
                    return Err(BrowserError::InvalidRequest("idempotency_key"));
                }
                Some((principal.bot_id, principal.run_id, key.clone()))
            }
            None => None,
        };
        let fingerprint = ContentHash::compute_json(&request.operation_spec(None))
            .map_err(|_| BrowserError::Internal("fingerprint"))?;
        if let (true, Some(key)) = (tool.idempotent(), &cache_key) {
            // Bound what one run can pin in memory. A key that is already
            // cached is still served; a new one past the cap is refused before
            // anything runs, so a retry can never duplicate an effect.
            if !self.idempotency.contains_key(key) && !self.has_idempotency_capacity(principal) {
                return Err(BrowserError::Quota("idempotency"));
            }
            if let Some(cached) = self.replay(principal, &request, tool, fingerprint, key)? {
                return Ok(cached);
            }
        }
        let outcome = self.dispatch_inner(principal, &request)?;
        self.note_content_taint(principal, &request, &outcome);
        if let (true, Some(key)) = (tool.idempotent(), cache_key) {
            if !matches!(outcome, ToolOutcome::NeedsApproval(_)) {
                let class = self.trace.class.unwrap_or_else(|| tool.base_class());
                self.remember(
                    principal,
                    &request,
                    tool,
                    fingerprint,
                    key,
                    outcome.clone(),
                    class,
                );
            }
        }
        Ok(outcome)
    }

    /// Content returned from an authenticated tab taints the run: the model
    /// now holds data the human only approved inside the browser, so a later
    /// `browser.open` cannot turn a URL derived from it into public egress.
    fn note_content_taint(
        &mut self,
        principal: &Principal,
        request: &BrowserRequest,
        outcome: &ToolOutcome,
    ) {
        if !request.tool().exposes_page_metadata()
            || matches!(outcome, ToolOutcome::NeedsApproval(_))
        {
            return;
        }
        let handle = request.handle().or(match outcome {
            ToolOutcome::Opened(opened) => Some(&opened.handle),
            _ => None,
        });
        let Some(handle) = handle else {
            return;
        };
        let Ok(session) =
            self.sessions
                .resolve(handle, principal.bot_id, principal.run_id, self.clock.now())
        else {
            return;
        };
        let persistent = self
            .profiles
            .get(session.profile_id())
            .is_some_and(|binding| {
                matches!(
                    binding.kind(),
                    crate::profile::ProfileKind::Bot | crate::profile::ProfileKind::Pastor
                )
            });
        if session.authenticated()
            || persistent
            || self.authenticated_profiles.contains(session.profile_id())
        {
            self.tainted_runs
                .insert((principal.bot_id, principal.run_id));
        }
    }

    fn gate(
        &mut self,
        ctx: &Ctx<'_>,
        request: &BrowserRequest,
        target: Target<'_>,
        expected_digest: Option<ContentHash>,
        artifact: Option<&ArtifactMetadata>,
    ) -> BrowserResult<Gate> {
        self.authorize(
            ctx.principal,
            Authorization {
                tool: request.tool(),
                target,
                spec: request.operation_spec(artifact),
                summary: request.summary(artifact),
                expected_digest,
                approval: ctx.meta.approval.as_ref(),
            },
            ctx.now,
        )
    }

    /// Effective data class for one tab.
    ///
    /// A handoff authenticates the whole profile, so any tab of that profile
    /// is Restricted even if only one tab went through the handoff. A session
    /// marked directly is still honored for compatibility.
    pub(super) fn effective_data_class(
        &self,
        session: &BrowserSession,
        binding: &ProfileBinding,
    ) -> DataClass {
        let class = binding.class();
        let persistent = matches!(
            binding.kind(),
            crate::profile::ProfileKind::Bot | crate::profile::ProfileKind::Pastor
        );
        if persistent
            || session.authenticated()
            || self.authenticated_profiles.contains(binding.id())
        {
            class.max(DataClass::Restricted)
        } else {
            class
        }
    }

    /// A gated content tool must still see the exact page the human approved.
    fn require_live_if_gated(
        &mut self,
        session: &BrowserSession,
        class: ApprovalClass,
        now: Timestamp,
    ) -> BrowserResult<()> {
        if !class.needs_human() {
            return Ok(());
        }
        let expected = session.page_digest().ok_or(BrowserError::Conflict)?;
        self.require_live(session, expected, now)?;
        Ok(())
    }

    fn dispatch_inner(
        &mut self,
        principal: &Principal,
        request: &BrowserRequest,
    ) -> BrowserResult<ToolOutcome> {
        let tool = request.tool();
        let now = self.clock.now();
        let meta = request.meta();
        let ctx = Ctx {
            principal,
            meta: &meta,
            now,
        };
        match request {
            BrowserRequest::Status(_) => {
                proceed!(self.gate(&ctx, request, Target::None, None, None));
                let status = self.adapter.status()?;
                Ok(ToolOutcome::Status(status_report(&status)))
            }
            BrowserRequest::Open(open) => {
                let page = PageUrl::parse(&open.url)?;
                let auth = proceed!(self.gate(
                    &ctx,
                    request,
                    Target::Open {
                        page: &page,
                        profile: open.profile_id.as_ref(),
                    },
                    None,
                    None,
                ));
                self.open_tab(principal, open, &page, &auth, now)
            }
            BrowserRequest::Read(read) => {
                let auth =
                    proceed!(self.gate(&ctx, request, Target::Tab(&read.handle), None, None));
                let (session, _) = auth.tab()?;
                self.quotas
                    .charge_read(principal.bot_id, now, self.limits.max_reads_per_minute)?;
                self.require_live_if_gated(session, auth.class, now)?;
                let text = self
                    .adapter
                    .read_text(session.browse_tab, self.limits.max_read_bytes)
                    .map_err(|error| self.tab_error(session.handle(), error))?;
                // The adapter returns text and digest from one stable
                // observation; the gateway does not take a second snapshot.
                let snapshot = AdapterSnapshot {
                    page: text.page,
                    outline: text.text.clone(),
                    truncated: text.truncated,
                    digest: text.digest,
                };
                let observed = self.apply_snapshot(session, &snapshot, now)?;
                let clean = sanitize_text(&text.text, self.limits.max_read_bytes);
                let provenance = Provenance::new(observed.origin, &clean.text, now);
                Ok(ToolOutcome::Text(ReadOutcome {
                    bytes: clean.bytes,
                    truncated: clean.truncated || text.truncated,
                    text: OpaqueText::new(clean.text),
                    page_digest: observed.digest,
                    provenance,
                }))
            }
            BrowserRequest::Find(find) => {
                let auth =
                    proceed!(self.gate(&ctx, request, Target::Tab(&find.handle), None, None));
                let (session, _) = auth.tab()?;
                self.require_live_if_gated(session, auth.class, now)?;
                // The digest is always computed over the same 200-item
                // snapshot; `max_items` only limits what is shown afterwards.
                let snapshot = self
                    .adapter
                    .snapshot(session.browse_tab, crate::adapter::OBSERVE_ITEMS)
                    .map_err(|error| self.tab_error(session.handle(), error))?;
                let observed = self.apply_snapshot(session, &snapshot, now)?;
                let filtered = filter_outline(&snapshot.outline, find.query.as_deref());
                let filtered = filtered
                    .lines()
                    .take(usize::from(find.max_items))
                    .collect::<Vec<_>>()
                    .join("\n");
                let clean = sanitize_text(&filtered, self.limits.max_snapshot_bytes);
                let provenance = Provenance::new(observed.origin, &clean.text, now);
                Ok(ToolOutcome::Snapshot(SnapshotResult {
                    truncated: clean.truncated || snapshot.truncated,
                    outline: OpaqueText::new(clean.text),
                    page_digest: observed.digest,
                    url: OpaqueText::new(observed.url),
                    provenance,
                }))
            }
            BrowserRequest::Screenshot(shot) => {
                let auth =
                    proceed!(self.gate(&ctx, request, Target::Tab(&shot.handle), None, None));
                let (session, binding) = auth.tab()?;
                self.require_live_if_gated(session, auth.class, now)?;
                let extension = shot.format.extension();
                let path = self.artifacts.stage_path(
                    principal.bot_id,
                    principal.run_id,
                    &shot.artifact_id,
                    extension,
                )?;
                let taken = match self.adapter.screenshot(
                    session.browse_tab,
                    &path,
                    shot.format,
                    shot.full_page,
                ) {
                    Ok(taken) => taken,
                    Err(error) => {
                        // The adapter may have written a partial file before
                        // failing; never leave it behind.
                        let _ = self.artifacts.discard_staged(
                            principal.bot_id,
                            principal.run_id,
                            &shot.artifact_id,
                            extension,
                        );
                        return Err(self.tab_error(session.handle(), error));
                    }
                };
                // The adapter must write exactly the path the gateway chose.
                // Only this staging file is discarded; earlier artifacts of
                // the run stay intact.
                if taken.path != path {
                    let _ = self.artifacts.discard_staged(
                        principal.bot_id,
                        principal.run_id,
                        &shot.artifact_id,
                        extension,
                    );
                    return Err(BrowserError::ArtifactDenied("path"));
                }
                if let Err(error) = self.apply_url(session, &taken.page, now) {
                    let _ = self.artifacts.discard_staged(
                        principal.bot_id,
                        principal.run_id,
                        &shot.artifact_id,
                        extension,
                    );
                    return Err(error);
                }
                let observed = match self.observe(session, now) {
                    Ok(observed) => observed,
                    Err(error) => {
                        let _ = self.artifacts.discard_staged(
                            principal.bot_id,
                            principal.run_id,
                            &shot.artifact_id,
                            extension,
                        );
                        return Err(error);
                    }
                };
                let class = self.effective_data_class(session, binding);
                let mut receipt = match self.artifacts.commit(
                    principal.bot_id,
                    principal.run_id,
                    &shot.artifact_id,
                    &path,
                    self.limits.max_screenshot_bytes,
                    class,
                ) {
                    Ok(receipt) => receipt,
                    Err(error) => {
                        let _ = self.artifacts.discard_staged(
                            principal.bot_id,
                            principal.run_id,
                            &shot.artifact_id,
                            extension,
                        );
                        return Err(error);
                    }
                };
                receipt.page_digest = Some(observed.digest);
                Ok(ToolOutcome::Screenshot(receipt))
            }
            BrowserRequest::Wait(wait) => {
                let auth =
                    proceed!(self.gate(&ctx, request, Target::Tab(&wait.handle), None, None));
                let (session, _) = auth.tab()?;
                self.require_live_if_gated(session, auth.class, now)?;
                let waited = self
                    .adapter
                    .wait(session.browse_tab, &wait.condition, wait.timeout_ms)
                    .map_err(|error| self.tab_error(session.handle(), error))?;
                let observed = self.observe(session, now)?;
                Ok(ToolOutcome::Wait(WaitOutcome {
                    matched: waited.matched,
                    url: OpaqueText::new(observed.url),
                    page_digest: observed.digest,
                }))
            }
            BrowserRequest::Scroll(scroll) => {
                let auth =
                    proceed!(self.gate(&ctx, request, Target::Tab(&scroll.handle), None, None));
                let (session, _) = auth.tab()?;
                // A scroll is a non-idempotent page effect: a failure after
                // send is ambiguous, not a plain error.
                if let Err(error) =
                    self.adapter
                        .scroll(session.browse_tab, scroll.delta_x, scroll.delta_y)
                {
                    return Err(self.mutation_failed(session.handle(), tool, error, now));
                }
                let observed = self.observe(session, now)?;
                Ok(ToolOutcome::Action(ActionOutcome {
                    action: "scroll".to_owned(),
                    url: OpaqueText::new(observed.url),
                    page_digest: observed.digest,
                }))
            }
            BrowserRequest::Hover(hover) => {
                let auth =
                    proceed!(self.gate(&ctx, request, Target::Tab(&hover.handle), None, None));
                let (session, _) = auth.tab()?;
                // Hover can open a menu or trigger a page effect; treat a
                // post-send failure the same way as `act`.
                if let Err(error) = self.adapter.hover(session.browse_tab, &hover.reference) {
                    return Err(self.mutation_failed(session.handle(), tool, error, now));
                }
                let observed = self.observe(session, now)?;
                Ok(ToolOutcome::Action(ActionOutcome {
                    action: "hover".to_owned(),
                    url: OpaqueText::new(observed.url),
                    page_digest: observed.digest,
                }))
            }
            BrowserRequest::Act(act) => {
                let auth = proceed!(self.gate(
                    &ctx,
                    request,
                    Target::Tab(&act.handle),
                    Some(act.page_digest),
                    None,
                ));
                let (session, _) = auth.tab()?;
                // Re-verify against the live page immediately before the effect.
                self.require_live(session, act.page_digest, now)?;
                self.quotas.charge_action(
                    principal.bot_id,
                    now,
                    self.limits.max_actions_per_minute,
                )?;
                let action = AdapterAction {
                    action: act.action,
                    reference: act.reference.clone(),
                    role: act.role.clone(),
                    name: act.name.clone(),
                    value: act.value.clone(),
                    key: act.key.clone(),
                };
                if let Err(error) = self.adapter.act(session.browse_tab, &action) {
                    return Err(self.mutation_failed(session.handle(), tool, error, now));
                }
                let observed = self.observe_after_effect(session, tool, now)?;
                Ok(ToolOutcome::Action(ActionOutcome {
                    action: act.action.as_str().to_owned(),
                    url: OpaqueText::new(observed.url),
                    page_digest: observed.digest,
                }))
            }
            BrowserRequest::Upload(upload) => {
                // Read only the persisted metadata before any human decision;
                // the bytes are not opened, copied, or sealed yet.
                let metadata = self.artifacts.inspect(
                    principal.bot_id,
                    principal.run_id,
                    &upload.artifact_id,
                )?;
                if metadata.classification > principal.grant.upload_clearance {
                    return Err(BrowserError::DataClearance);
                }
                let auth = proceed!(self.gate(
                    &ctx,
                    request,
                    Target::Tab(&upload.handle),
                    None,
                    Some(&metadata),
                ));
                let (session, _) = auth.tab()?;
                let origin = session_origin(session)?.ok_or(BrowserError::Conflict)?;
                // A destination must be declared for this origin and class; a
                // global clearance alone never authorizes a page.
                if !principal
                    .grant
                    .allows_upload_destination(&origin, metadata.classification)
                {
                    return Err(BrowserError::DataClearance);
                }
                // Seal only after authorization, then verify the sealed bytes
                // are still the ones the human approved.
                let sealed = self.artifacts.seal_upload(
                    principal.bot_id,
                    principal.run_id,
                    &upload.artifact_id,
                    self.limits.max_upload_bytes,
                )?;
                if sealed.content_hash != metadata.content_hash
                    || sealed.size_bytes != metadata.size_bytes
                    || sealed.classification != metadata.classification
                {
                    return Err(BrowserError::Conflict);
                }
                self.require_live_if_gated(session, auth.class, now)?;
                self.quotas.charge_action(
                    principal.bot_id,
                    now,
                    self.limits.max_actions_per_minute,
                )?;
                if let Err(error) =
                    self.adapter
                        .upload(session.browse_tab, &upload.reference, &sealed.path)
                {
                    return Err(self.mutation_failed(session.handle(), tool, error, now));
                }
                let observed = self.observe_after_effect(session, tool, now)?;
                Ok(ToolOutcome::Action(ActionOutcome {
                    action: "upload".to_owned(),
                    url: OpaqueText::new(observed.url),
                    page_digest: observed.digest,
                }))
            }
            BrowserRequest::Handoff(handoff) => {
                let auth =
                    proceed!(self.gate(&ctx, request, Target::Tab(&handoff.handle), None, None));
                self.handoff(principal, handoff, &auth, now)
            }
            BrowserRequest::CaptureNetwork(capture) => {
                let auth =
                    proceed!(self.gate(&ctx, request, Target::Tab(&capture.handle), None, None));
                let (session, _) = auth.tab()?;
                self.require_live_if_gated(session, auth.class, now)?;
                let taken = self
                    .adapter
                    .capture_network(
                        session.browse_tab,
                        capture.duration_ms,
                        self.limits.max_capture_bytes,
                    )
                    .map_err(|error| self.tab_error(session.handle(), error))?;
                let observed = self.observe(session, now)?;
                crate::capture::validate_capture_egress(
                    &taken.text,
                    &self.origin_policy,
                    &principal.grant,
                )
                .map_err(|error| self.tab_error(session.handle(), error))?;
                Ok(ToolOutcome::Capture(capture_outcome(
                    taken,
                    session_origin(session)?,
                    self.limits.max_capture_bytes,
                    observed.digest,
                )))
            }
            BrowserRequest::CaptureConsole(capture) => {
                let auth =
                    proceed!(self.gate(&ctx, request, Target::Tab(&capture.handle), None, None));
                let (session, _) = auth.tab()?;
                self.require_live_if_gated(session, auth.class, now)?;
                let taken = self
                    .adapter
                    .capture_console(session.browse_tab, self.limits.max_console_bytes)
                    .map_err(|error| self.tab_error(session.handle(), error))?;
                let observed = self.observe(session, now)?;
                Ok(ToolOutcome::Capture(capture_outcome(
                    taken,
                    session_origin(session)?,
                    self.limits.max_console_bytes,
                    observed.digest,
                )))
            }
            BrowserRequest::Record(record) => {
                let auth =
                    proceed!(self.gate(&ctx, request, Target::Tab(&record.handle), None, None));
                let (session, _) = auth.tab()?;
                let expected = session.page_digest().ok_or(BrowserError::Conflict)?;
                let observed_before = self.require_live(session, expected, now)?;
                let path = self.artifacts.stage_path(
                    principal.bot_id,
                    principal.run_id,
                    &record.artifact_id,
                    "webm",
                )?;
                if let Err(error) =
                    self.adapter
                        .record(session.browse_tab, &path, record.duration_ms)
                {
                    // A failed recording may still have created a partial file.
                    let _ = self.artifacts.discard_staged(
                        principal.bot_id,
                        principal.run_id,
                        &record.artifact_id,
                        "webm",
                    );
                    return Err(self.mutation_failed(session.handle(), tool, error, now));
                }
                // A recording can contain an authenticated session, so it is
                // always stored as the most restricted class.
                let mut receipt = match self.artifacts.commit(
                    principal.bot_id,
                    principal.run_id,
                    &record.artifact_id,
                    &path,
                    self.limits.max_capture_bytes,
                    DataClass::Restricted,
                ) {
                    Ok(receipt) => receipt,
                    Err(error) => {
                        let _ = self.artifacts.discard_staged(
                            principal.bot_id,
                            principal.run_id,
                            &record.artifact_id,
                            "webm",
                        );
                        return Err(error);
                    }
                };
                receipt.page_digest_before = Some(observed_before.digest);
                receipt.page_digest = Some(self.observe(session, now)?.digest);
                Ok(ToolOutcome::Recording(receipt))
            }
            BrowserRequest::TabsClose(close) => {
                proceed!(self.gate(&ctx, request, Target::Tab(&close.handle), None, None));
                self.close_session(&close.handle, now)?;
                Ok(ToolOutcome::Closed(close.handle.clone()))
            }
            BrowserRequest::ProfileBind(bind) => {
                let auth = proceed!(self.gate(
                    &ctx,
                    request,
                    Target::Profile(&bind.profile_id),
                    None,
                    None,
                ));
                // Only the operator-offered binding is ever registered; the
                // request carried an id and nothing else.
                let binding = auth.profile()?.clone();
                if self.profiles.get(binding.id()).is_none() {
                    self.profiles.insert(binding.clone())?;
                }
                Ok(ToolOutcome::ProfileBound(binding.id().clone()))
            }
        }
    }
}

/// Keep only outline lines that contain `query`, case-insensitively.
fn filter_outline(outline: &str, query: Option<&str>) -> String {
    let Some(query) = query.filter(|query| !query.is_empty()) else {
        return outline.to_owned();
    };
    let needle = query.to_lowercase();
    outline
        .lines()
        .filter(|line| line.to_lowercase().contains(&needle))
        .collect::<Vec<_>>()
        .join("\n")
}

impl ToolGateway for BrowserGateway {
    fn invoke(
        &mut self,
        principal: &Principal,
        request: BrowserRequest,
    ) -> BrowserResult<ToolOutcome> {
        let tool = request.tool();
        if !self.pending_reconciled {
            // Set the flag only after reconciliation succeeds: a failed sweep
            // must be retried on the next call, not silently skipped.
            self.reconcile_durable_pending()?;
            self.pending_reconciled = true;
        }
        self.trace = Trace::default();
        self.trace.handle = request.handle().cloned();
        self.trace.profile = request.profile_hint().cloned();
        self.trace.action = match &request {
            BrowserRequest::Act(act) => Some(act.action.as_str().to_owned()),
            BrowserRequest::Upload(_) => Some("upload".to_owned()),
            BrowserRequest::Record(_) => Some("record".to_owned()),
            _ => None,
        };
        // A durable, content-free intent precedes idle cleanup and dispatch.
        // If the process crashes after a remote effect, recovery sees Pending
        // rather than silently losing the call.
        let call_id = self.next_call_id();
        // The class is already the ceiling-intersected base here; dispatch may
        // raise it from the resolved profile (effective class). The terminal
        // event records the final class; a crash leaves this intent to
        // reconciliation as `Unknown`.
        let intent = AuditEvent {
            call_id: call_id.clone(),
            occurred_at: self.clock.now(),
            tool,
            class: self.pending_class_for(principal, tool),
            decision: AuditDecision::Pending,
            bot_id: principal.bot_id,
            run_id: principal.run_id,
            workspace_id: principal.workspace_id.clone(),
            profile_id: self.trace.profile.clone(),
            tab_handle: self.trace.handle.clone(),
            origin_digest: None,
            page_digest: None,
            op_hash: None,
            action: self.trace.action.clone(),
            error_code: None,
            bytes_out: 0,
        };
        self.audit.record(intent.clone())?;
        self.pending_calls.insert(call_id.clone(), intent);
        // A tab that has been idle past its limit is retired before the next
        // call, so a bot cannot pin browser resources indefinitely.
        self.retire_idle_tabs(self.clock.now());
        let result = self.dispatch(principal, request);
        // Audit the effective class and the page the decision was made on.
        let class = self.trace.class.unwrap_or_else(|| tool.base_class());
        let (decision, error_code, bytes_out) = match &result {
            Ok(ToolOutcome::NeedsApproval(_)) => (AuditDecision::NeedsApproval, None, 0),
            Ok(outcome) => (
                if self.trace.approved {
                    AuditDecision::Approved
                } else if class == ApprovalClass::A1 {
                    AuditDecision::Notified
                } else {
                    AuditDecision::Allowed
                },
                None,
                outcome.bytes_out(),
            ),
            Err(error) => (AuditDecision::Denied, Some(error.code()), 0),
        };
        let audit_handle = self.trace.handle.clone();
        let trace = std::mem::take(&mut self.trace);
        let audit_result = self.audit.record(AuditEvent {
            call_id: call_id.clone(),
            occurred_at: self.clock.now(),
            tool,
            class,
            decision,
            bot_id: principal.bot_id,
            run_id: principal.run_id,
            workspace_id: principal.workspace_id.clone(),
            profile_id: trace.profile,
            tab_handle: trace.handle,
            origin_digest: trace
                .origin
                .as_ref()
                .map(|origin| self.approval_key.mac(origin.to_string().as_bytes())),
            page_digest: trace.page_digest,
            op_hash: trace.op_hash,
            action: trace.action,
            error_code,
            bytes_out,
        });
        let finalized = self.pending_calls.remove(&call_id);
        if audit_result.is_err() {
            // The effect may already have happened. Finalize the intent as
            // `Unknown` so a crash or retry cannot silently lose the call.
            if let Some(mut intent) = finalized {
                intent.decision = AuditDecision::Unknown;
                intent.error_code = Some("E_UNKNOWN_EFFECT");
                let _ = self.audit.record(intent);
            }
            if let Some(handle) = audit_handle {
                self.mark_unknown(&handle, self.clock.now());
            }
            return Err(
                if matches!(
                    tool,
                    BrowserTool::Open
                        | BrowserTool::Scroll
                        | BrowserTool::Hover
                        | BrowserTool::Act
                        | BrowserTool::Upload
                        | BrowserTool::Handoff
                        | BrowserTool::Record
                        | BrowserTool::TabsClose
                        | BrowserTool::ProfileBind
                ) {
                    BrowserError::AmbiguousResult("audit_finalize")
                } else {
                    BrowserError::Internal("audit_finalize")
                },
            );
        }
        result
    }

    fn catalog(&self, principal: &Principal) -> BrowserResult<Vec<ToolDescriptor>> {
        let data_class = principal
            .grant
            .profiles
            .iter()
            .filter_map(|profile| self.profiles.get(profile))
            .map(|binding| binding.class())
            .max()
            .unwrap_or(DataClass::Public);
        let mut catalog = Vec::new();
        for tool in &principal.grant.tools {
            let class = tool.class_for(data_class);
            if !class.fits(principal.grant.max_class) {
                continue;
            }
            // Do not advertise a content-reading tool that every call would
            // deny because the provider is not cleared for the profile.
            if tool.reads_content() && data_class > principal.grant.provider_clearance {
                continue;
            }
            catalog.push(ToolDescriptor::new(*tool, class));
        }
        catalog.sort_by_key(|descriptor| descriptor.name.clone());
        Ok(catalog)
    }
}
