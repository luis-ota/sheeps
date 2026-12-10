//! The single authorization path and page-observation helpers.
//!
//! Every tool, including `status`, goes through [`BrowserGateway::authorize`].
//! It resolves the target, applies the tool x state and tool x clearance
//! matrices, applies the grant ceiling to the effective class, checks the
//! digest the caller saw, and finally asks for or consumes a human approval
//! bound to an HMAC of a structured operation description.

use serde_json::{Value, json};
use sheeps_core::hash::ContentHash;
use sheeps_core::time::Timestamp;

use crate::adapter::{AdapterCapture, AdapterPage, AdapterSnapshot, BrowseStatus};
use crate::authorization::{ApprovalProof, ApprovalRequest, ApprovalSummary, Principal};
use crate::class::{ApprovalClass, BrowserTool};
use crate::error::{BrowserError, BrowserResult};
use crate::gateway::BrowserGateway;
use crate::origin::{Origin, PageUrl};
use crate::profile::{DataClass, ProfileBinding, ProfileId};
use crate::protocol::{BrowserRequest, CaptureOutcome, StatusReport};
use crate::session::{BrowserSession, SessionState, TabHandle};
use crate::text::{OpaqueText, sanitize_text};

pub(crate) use crate::adapter::OBSERVE_ITEMS;

/// What a call is aimed at.
pub(crate) enum Target<'a> {
    /// No tab or profile (`browser.status`).
    None,
    /// An existing tab, by opaque handle.
    Tab(&'a TabHandle),
    /// A tab that does not exist yet.
    Open {
        page: &'a PageUrl,
        profile: Option<&'a ProfileId>,
    },
    /// A profile the operator offered.
    Profile(&'a ProfileId),
}

/// Everything `authorize` needs to decide one call.
pub(crate) struct Authorization<'a> {
    pub(crate) tool: BrowserTool,
    pub(crate) target: Target<'a>,
    pub(crate) spec: Value,
    pub(crate) summary: ApprovalSummary,
    pub(crate) expected_digest: Option<ContentHash>,
    pub(crate) approval: Option<&'a ApprovalProof>,
}

/// A call that passed every check.
#[derive(Debug)]
pub(crate) struct Authorized {
    pub(crate) session: Option<BrowserSession>,
    pub(crate) binding: Option<ProfileBinding>,
    /// Effective class, after the profile, authentication, and grant.
    pub(crate) class: ApprovalClass,
    /// Addresses the open target resolved to, pinned before Browse sees it.
    pub(crate) resolved: Option<Vec<std::net::IpAddr>>,
}

impl Authorized {
    pub(crate) fn tab(&self) -> BrowserResult<(&BrowserSession, &ProfileBinding)> {
        match (&self.session, &self.binding) {
            (Some(session), Some(binding)) => Ok((session, binding)),
            _ => Err(BrowserError::Internal("authorized_tab")),
        }
    }

    pub(crate) fn profile(&self) -> BrowserResult<&ProfileBinding> {
        self.binding
            .as_ref()
            .ok_or(BrowserError::Internal("authorized_profile"))
    }
}

/// Outcome of `authorize`.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Gate {
    /// Run the operation.
    Proceed(Authorized),
    /// A human must decide first.
    Approval(ApprovalRequest),
}

/// What audit records about the call in flight.
#[derive(Debug, Clone, Default)]
pub(crate) struct Trace {
    pub(crate) class: Option<ApprovalClass>,
    pub(crate) profile: Option<ProfileId>,
    pub(crate) handle: Option<TabHandle>,
    pub(crate) origin: Option<Origin>,
    pub(crate) page_digest: Option<ContentHash>,
    /// Whether a human approval was consumed for this call.
    pub(crate) approved: bool,
    /// Operation hash of the consumed approval.
    pub(crate) op_hash: Option<ContentHash>,
    /// Effect or input action, when the tool has one.
    pub(crate) action: Option<String>,
}

/// Page location and the snapshot digest observed just now.
pub(crate) struct Observed {
    pub(crate) origin: Origin,
    pub(crate) url: String,
    pub(crate) digest: ContentHash,
}

struct Resolved {
    session: Option<BrowserSession>,
    binding: Option<ProfileBinding>,
    floor: ApprovalClass,
    origin: Option<Origin>,
    resolved: Option<Vec<std::net::IpAddr>>,
}

impl BrowserGateway {
    /// Resolve the port authorization target from gateway-owned state. Model
    /// handles and profile hints are never treated as proof of ownership.
    pub(crate) fn resolve_runtime_target(
        &mut self,
        principal: &Principal,
        request: &BrowserRequest,
    ) -> BrowserResult<(Option<ProfileId>, Option<Origin>)> {
        match request {
            BrowserRequest::Open(open) => {
                let binding = self.resolve_profile(principal, open.profile_id.as_ref())?;
                Ok((
                    Some(binding.id().clone()),
                    Some(PageUrl::parse(&open.url)?.origin()?),
                ))
            }
            BrowserRequest::ProfileBind(bind) => Ok((Some(bind.profile_id.clone()), None)),
            BrowserRequest::Status(_) => Ok((None, None)),
            _ => {
                let handle = request
                    .handle()
                    .ok_or(BrowserError::Internal("runtime_target"))?;
                let now = self.clock.now();
                let (session, binding) = self.session_scope(principal, handle, now)?;
                let origin = session_origin(&session)?.ok_or(BrowserError::Conflict)?;
                Ok((Some(binding.id().clone()), Some(origin)))
            }
        }
    }

    /// Content-free audit for failures at the runtime parsing/grant boundary.
    /// No argument, URL, handle, or model value is accepted here.
    pub(crate) fn record_runtime_denial(
        &mut self,
        principal: &Principal,
        tool: BrowserTool,
        code: &'static str,
    ) -> BrowserResult<()> {
        let call_id = self.next_call_id();
        self.audit.record(crate::audit::AuditEvent {
            call_id,
            occurred_at: self.clock.now(),
            tool,
            class: tool.base_class(),
            decision: crate::audit::AuditDecision::Denied,
            bot_id: principal.bot_id,
            run_id: principal.run_id,
            workspace_id: principal.workspace_id.clone(),
            profile_id: None,
            tab_handle: None,
            origin_digest: None,
            page_digest: None,
            op_hash: None,
            action: Some("runtime_boundary".to_owned()),
            error_code: Some(code),
            bytes_out: 0,
        })
    }

    pub(crate) fn authorize(
        &mut self,
        principal: &Principal,
        input: Authorization<'_>,
        now: Timestamp,
    ) -> BrowserResult<Gate> {
        let tool = input.tool;
        let Resolved {
            session,
            binding,
            floor,
            origin,
            resolved,
        } = self.resolve_target(principal, tool, &input.target, now)?;
        // A human handoff authenticates the profile: the browser now holds
        // whatever the operator logged into, so every tab of that profile is
        // treated as `Restricted` even when the profile was declared public.
        // The mark is inherited by tabs opened later, not only the tab that
        // was in front of the human.
        let mut data_class = binding.as_ref().map_or(DataClass::Public, |b| b.class());
        let persistent_profile = binding.as_ref().is_some_and(|binding| {
            matches!(
                binding.kind(),
                crate::profile::ProfileKind::Bot | crate::profile::ProfileKind::Pastor
            )
        });
        let authenticated = persistent_profile
            || session.as_ref().is_some_and(BrowserSession::authenticated)
            || binding
                .as_ref()
                .is_some_and(|b| self.authenticated_profiles.contains(b.id()));
        if authenticated {
            data_class = data_class.max(DataClass::Restricted);
        }
        let class = tool.class_for(data_class).max(floor);
        self.trace.class = Some(class);
        self.trace.profile = binding.as_ref().map(|b| b.id().clone());
        self.trace.origin = origin.clone();
        self.trace.page_digest = session.as_ref().and_then(BrowserSession::page_digest);

        // The grant ceiling applies to every tool, not only to gated ones.
        if !class.fits(principal.grant.max_class) {
            return Err(BrowserError::Scope);
        }
        // Tool x clearance: page metadata never reaches a provider cleared
        // below it, even when the tool is not a bulk read.
        if tool.exposes_page_metadata() && data_class > principal.grant.provider_clearance {
            return Err(BrowserError::DataClearance);
        }
        // The page the caller saw must still be the page the gateway knows.
        if let Some(expected) = input.expected_digest {
            let known = session.as_ref().and_then(BrowserSession::page_digest);
            if known != Some(expected) {
                return Err(BrowserError::Conflict);
            }
        }
        if !class.needs_human() {
            return Ok(Gate::Proceed(Authorized {
                session,
                binding,
                class,
                resolved,
            }));
        }

        let binding_ref = binding
            .as_ref()
            .ok_or(BrowserError::Internal("approval_profile"))?;
        let handle = match &input.target {
            Target::Tab(handle) => Some((*handle).clone()),
            _ => None,
        };
        let page_digest = session.as_ref().and_then(BrowserSession::page_digest);
        let material = json!({
            "v": 1,
            "workspace": principal.workspace_id,
            "bot": principal.bot_id.to_string(),
            "run": principal.run_id.to_string(),
            "tool": tool.as_str(),
            "class": class.as_str(),
            "profile": binding_ref.canonical(),
            "handle": handle.as_ref().map(TabHandle::as_str),
            "origin": origin.as_ref().map(Origin::to_string),
            "page_digest": page_digest.map(|digest| digest.to_string()),
            "spec": input.spec,
            "policy_version": self.policy_version,
            "grant_version": principal.grant.version,
        });
        let bytes =
            serde_json::to_vec(&material).map_err(|_| BrowserError::Internal("approval_encode"))?;
        let op_hash = self.approval_key.mac(&bytes);
        match input.approval {
            Some(proof) => {
                if proof.op_hash != op_hash {
                    return Err(BrowserError::ApprovalMismatch);
                }
                self.approvals
                    .consume(principal.bot_id, principal.run_id, proof, now)?;
                self.trace.approved = true;
                self.trace.op_hash = Some(op_hash);
                Ok(Gate::Proceed(Authorized {
                    session,
                    binding,
                    class,
                    resolved,
                }))
            }
            None => {
                let expires_at = now
                    .checked_add(self.limits.approval_ttl_ms)
                    .ok_or(BrowserError::Internal("approval_ttl"))?;
                let summary = match &origin {
                    Some(origin) => input.summary.detail("origin", &origin.to_string()),
                    None => input.summary,
                };
                // The human sees the exact page state the decision is bound
                // to, not only the model-supplied description.
                let summary = match page_digest {
                    Some(digest) => {
                        let text = digest.to_string();
                        summary.detail("page", &format!("sha256:{}", &text[..12]))
                    }
                    None => summary,
                };
                let request = ApprovalRequest {
                    tool,
                    class,
                    op_hash,
                    profile_id: binding_ref.id().clone(),
                    tab_handle: handle,
                    origin,
                    page_digest,
                    policy_version: self.policy_version,
                    grant_version: principal.grant.version,
                    expires_at,
                    summary,
                };
                Ok(Gate::Approval(self.approvals.issue(
                    principal.bot_id,
                    principal.run_id,
                    request,
                    now,
                )?))
            }
        }
    }

    fn resolve_target(
        &mut self,
        principal: &Principal,
        tool: BrowserTool,
        target: &Target<'_>,
        now: Timestamp,
    ) -> BrowserResult<Resolved> {
        match target {
            Target::None => Ok(Resolved {
                session: None,
                binding: None,
                floor: ApprovalClass::A0,
                origin: None,
                resolved: None,
            }),
            Target::Tab(handle) => {
                let (session, binding) = self.session_scope(principal, handle, now)?;
                // Tool x state matrix.
                if !tool.allowed_in(session.state()) {
                    return Err(BrowserError::SessionBlocked(match session.state() {
                        SessionState::BlockedHuman => "blocked_human",
                        SessionState::Unknown => "unknown",
                        SessionState::Running | SessionState::Closed => "closed",
                    }));
                }
                if tool.writes() && (session.read_only() || binding.read_only()) {
                    return Err(BrowserError::ReadOnly);
                }
                let origin = session_origin(&session)?;
                Ok(Resolved {
                    session: Some(session),
                    binding: Some(binding),
                    floor: ApprovalClass::A0,
                    origin,
                    resolved: None,
                })
            }
            Target::Open { page, profile } => {
                let binding = self.resolve_profile(principal, *profile)?;
                let origin = page.origin()?;
                // Resolve once, before Browse sees the URL, and pin the
                // answers on the session. A short-lived cache avoids a lookup
                // per open without trusting stale answers forever.
                let resolved = self.resolve_origin_cached(&origin, now)?;
                let mut floor = ApprovalClass::A0;
                if !principal.grant.allows_origin(&origin) {
                    if !principal.grant.allow_new_origins {
                        return Err(BrowserError::DeniedOrigin(origin.to_string()));
                    }
                    floor = ApprovalClass::A2;
                }
                Ok(Resolved {
                    session: None,
                    binding: Some(binding),
                    floor,
                    origin: Some(origin),
                    resolved: Some(resolved),
                })
            }
            Target::Profile(id) => {
                if !principal.grant.allows_profile(id) {
                    return Err(BrowserError::ProfileDenied);
                }
                let offered = self
                    .offers
                    .get(*id)
                    .cloned()
                    .ok_or(BrowserError::ProfileDenied)?;
                if !offered.belongs_to(principal.bot_id, &principal.workspace_id) {
                    return Err(BrowserError::ProfileDenied);
                }
                Ok(Resolved {
                    session: None,
                    binding: Some(offered),
                    floor: ApprovalClass::A0,
                    origin: None,
                    resolved: None,
                })
            }
        }
    }

    /// Resolve `origin` once, caching the answers for a short window.
    ///
    /// Every open still stores its own pinned copy on the session; the cache
    /// only avoids repeated lookups when a run opens several tabs on one host.
    fn resolve_origin_cached(
        &mut self,
        origin: &Origin,
        now: Timestamp,
    ) -> BrowserResult<Vec<std::net::IpAddr>> {
        const DNS_CACHE_MS: u64 = 30_000;
        let key = (origin.host().to_owned(), origin.effective_port());
        if let Some((addresses, at)) = self.dns_cache.get(&key) {
            if now
                .duration_since(*at)
                .is_some_and(|age| age < DNS_CACHE_MS)
            {
                self.origin_policy.validate_addresses(origin, addresses)?;
                return Ok(addresses.clone());
            }
        }
        let addresses = self
            .origin_policy
            .validate_resolved(origin, self.resolver.as_ref())?;
        self.dns_cache.insert(key, (addresses.clone(), now));
        Ok(addresses)
    }

    pub(crate) fn resolve_profile(
        &self,
        principal: &Principal,
        hint: Option<&ProfileId>,
    ) -> BrowserResult<ProfileBinding> {
        let profile = match hint {
            Some(profile) => profile.clone(),
            None => {
                if principal.grant.profiles.len() != 1 {
                    return Err(BrowserError::ProfileDenied);
                }
                principal
                    .grant
                    .profiles
                    .iter()
                    .next()
                    .cloned()
                    .ok_or(BrowserError::ProfileDenied)?
            }
        };
        if !principal.grant.allows_profile(&profile) {
            return Err(BrowserError::ProfileDenied);
        }
        self.profiles
            .bind(&profile, principal.bot_id, &principal.workspace_id)
    }

    pub(crate) fn session_scope(
        &mut self,
        principal: &Principal,
        handle: &TabHandle,
        now: Timestamp,
    ) -> BrowserResult<(BrowserSession, ProfileBinding)> {
        let session = self
            .sessions
            .resolve(handle, principal.bot_id, principal.run_id, now)?;
        if !principal.grant.allows_profile(session.profile_id()) {
            return Err(BrowserError::ProfileDenied);
        }
        let binding = self.profiles.bind(
            session.profile_id(),
            principal.bot_id,
            &principal.workspace_id,
        )?;
        if binding.id() != session.profile_id() {
            return Err(BrowserError::ProfileDenied);
        }
        Ok((session, binding))
    }

    pub(crate) fn mark_unknown(&mut self, handle: &TabHandle, now: Timestamp) {
        let _ = self.sessions.set_state(handle, SessionState::Unknown, now);
    }

    /// Parse and police a URL a page reported.
    ///
    /// The origin is classified against the addresses pinned when the tab was
    /// opened; a landing never triggers a new DNS lookup. A page that left its
    /// origin, or reports something unparseable, makes the tab `unknown`. An
    /// origin whose answers were never pinned is refused without changing the
    /// tab state: that is a resolution gap, not evidence the page moved.
    fn validate_landing(
        &mut self,
        session: &BrowserSession,
        url: &str,
        now: Timestamp,
    ) -> BrowserResult<(PageUrl, Origin)> {
        let verdict = PageUrl::parse(url).and_then(|page| {
            let origin = page.origin()?;
            if !session.allows_origin(&origin) {
                return Err(BrowserError::DeniedOrigin(origin.to_string()));
            }
            let addresses = session
                .resolved_for(&origin)
                .ok_or_else(|| BrowserError::DeniedOrigin("unresolved".to_owned()))?;
            self.origin_policy.validate_addresses(&origin, addresses)?;
            Ok((page, origin))
        });
        if let Err(error) = &verdict {
            if !matches!(error, BrowserError::DeniedOrigin(reason) if reason == "unresolved") {
                self.mark_unknown(session.handle(), now);
            }
        }
        verdict
    }

    /// Apply the location an action or read reported; keep the last digest.
    pub(crate) fn apply_url(
        &mut self,
        session: &BrowserSession,
        page: &AdapterPage,
        now: Timestamp,
    ) -> BrowserResult<()> {
        self.verify_page_browser(session, page, now)?;
        if page.url.is_empty() {
            session_origin(session)?.ok_or(BrowserError::Internal("session_origin"))?;
            return Ok(());
        }
        let (page_url, _origin) = self.validate_landing(session, &page.url, now)?;
        self.sessions
            .set_url(session.handle(), page_url.clone(), now)?;
        // A challenge seen in any adapter response blocks the tab until a human
        // hands it off; it is not only an `open` concern.
        if page.challenge.is_some() {
            self.sessions
                .set_state(session.handle(), SessionState::BlockedHuman, now)?;
        }
        Ok(())
    }

    /// Apply a snapshot: the only way a session digest is ever set.
    pub(crate) fn apply_snapshot(
        &mut self,
        session: &BrowserSession,
        snapshot: &AdapterSnapshot,
        now: Timestamp,
    ) -> BrowserResult<Observed> {
        self.verify_page_browser(session, &snapshot.page, now)?;
        if snapshot.page.url.is_empty() {
            // Without a URL the origin cannot be verified: fail closed.
            self.mark_unknown(session.handle(), now);
            return Err(BrowserError::AdapterFailure {
                operation: "snapshot",
                retryable: false,
            });
        }
        let (page_url, origin) = self.validate_landing(session, &snapshot.page.url, now)?;
        self.sessions
            .set_page(session.handle(), page_url.clone(), snapshot.digest, now)?;
        if snapshot.page.challenge.is_some() {
            self.sessions
                .set_state(session.handle(), SessionState::BlockedHuman, now)?;
        }
        Ok(Observed {
            origin,
            url: page_url.as_str().to_owned(),
            digest: snapshot.digest,
        })
    }

    /// Take a fresh snapshot and make it the session's page identity.
    pub(crate) fn observe(
        &mut self,
        session: &BrowserSession,
        now: Timestamp,
    ) -> BrowserResult<Observed> {
        let snapshot = self
            .adapter
            .snapshot(session.browse_tab, OBSERVE_ITEMS)
            .map_err(|error| self.tab_error(session.handle(), error))?;
        self.apply_snapshot(session, &snapshot, now)
    }

    /// A page that reports a different browser than the one the tab was
    /// opened in is a cross-profile leak, not a navigation: fail closed.
    fn verify_page_browser(
        &mut self,
        session: &BrowserSession,
        page: &AdapterPage,
        now: Timestamp,
    ) -> BrowserResult<()> {
        if let Some(reported) = &page.browser_id {
            if reported != session.browser_id() {
                self.mark_unknown(session.handle(), now);
                return Err(BrowserError::ProfileDenied);
            }
        }
        Ok(())
    }

    /// A tab Browse reports as gone is forgotten; any other error passes on.
    pub(crate) fn tab_error(&mut self, handle: &TabHandle, error: BrowserError) -> BrowserError {
        match error {
            BrowserError::TabGone => {
                self.forget_session(handle);
                BrowserError::TabGone
            }
            // With Browse offline no tab can still be assumed to exist. The
            // handles stay for reconciliation but no operation may treat them
            // as running.
            BrowserError::BrowserOffline => {
                self.sessions.invalidate_all(self.clock.now());
                BrowserError::BrowserOffline
            }
            other => other,
        }
    }

    /// Re-verify against the live page immediately before an effect.
    ///
    /// Browse offers no atomic precondition, so a window remains between this
    /// snapshot and the action (see `GAPS.md`); this closes everything wider.
    pub(crate) fn require_live(
        &mut self,
        session: &BrowserSession,
        expected: ContentHash,
        now: Timestamp,
    ) -> BrowserResult<Observed> {
        let observed = self.observe(session, now)?;
        if observed.digest != expected {
            return Err(BrowserError::Conflict);
        }
        Ok(observed)
    }

    /// Classify a failure of a state-changing adapter call.
    ///
    /// A failure that may have reached Browse leaves the effect unknown: the
    /// tab becomes `unknown` and the error says to reconcile, not to retry.
    pub(crate) fn mutation_failed(
        &mut self,
        handle: &TabHandle,
        tool: BrowserTool,
        error: BrowserError,
        now: Timestamp,
    ) -> BrowserError {
        if matches!(error, BrowserError::TabGone) {
            self.forget_session(handle);
            return error;
        }
        if definite_failure(&error) {
            return error;
        }
        self.mark_unknown(handle, now);
        match error {
            BrowserError::AmbiguousResult(_) | BrowserError::HandoffTimeout => error,
            _ => BrowserError::AmbiguousResult(tool.as_str()),
        }
    }
}

/// Whether a failure is known to have happened before Browse received the call.
///
/// These errors cannot have changed anything, so they must never turn a live
/// tab `unknown`; a read-only refusal is not an ambiguous close.
pub(crate) fn definite_failure(error: &BrowserError) -> bool {
    matches!(
        error,
        BrowserError::BrowserOffline
            | BrowserError::Busy
            | BrowserError::Unavailable(_)
            | BrowserError::InvalidRequest(_)
            | BrowserError::ReadOnly
            | BrowserError::ArtifactDenied(_)
    )
}

pub(crate) fn session_origin(session: &BrowserSession) -> BrowserResult<Option<Origin>> {
    match session.page() {
        Some(page) => Ok(Some(page.origin()?)),
        None => Ok(None),
    }
}

/// Pick the Browse browser id for a profile from live status.
///
/// A profile must name its browser. Falling back to "the only connected
/// browser" would let an unpinned profile — including a Pastor profile — land
/// on whatever browser the operator happens to have open, so an unpinned
/// profile fails closed instead.
pub(crate) fn resolve_browser(
    binding: &ProfileBinding,
    status: &BrowseStatus,
) -> BrowserResult<String> {
    if !status.connected {
        return Err(BrowserError::BrowserOffline);
    }
    let expected = binding.browser_id().ok_or(BrowserError::ProfileDenied)?;
    status
        .browsers
        .iter()
        .find(|browser| browser.connected && browser.id == expected)
        .map(|browser| browser.id.clone())
        .ok_or(BrowserError::BrowserOffline)
}

/// Health for the bot: counts and sanitized strings, never a browser id or
/// Browse's operator guidance.
pub(crate) fn status_report(status: &BrowseStatus) -> StatusReport {
    StatusReport {
        version: sanitize_text(&status.version, 64).text,
        connected: status.connected,
        connected_browsers: status
            .browsers
            .iter()
            .filter(|browser| browser.connected)
            .count(),
        extension_protocol: status
            .extension_protocol
            .as_deref()
            .map(|value| sanitize_text(value, 32).text),
    }
}

pub(crate) fn capture_outcome(
    capture: AdapterCapture,
    origin: Option<Origin>,
    max_bytes: u64,
    page_digest: ContentHash,
) -> CaptureOutcome {
    let budget = usize::try_from(max_bytes).unwrap_or(usize::MAX);
    let sanitized = crate::capture::sanitize_capture(&capture.text);
    let clean = sanitize_text(&sanitized.text, budget);
    CaptureOutcome {
        text: OpaqueText::new(clean.text),
        bytes: clean.bytes,
        truncated: clean.truncated || capture.truncated,
        redactions: sanitized.redactions,
        origin,
        page_digest,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::BrowserSummary;
    use crate::profile::ProfileKind;
    use sheeps_core::ids::BotId;
    use ulid::Ulid;

    fn status(connected: bool, browsers: Vec<(&str, bool)>) -> BrowseStatus {
        BrowseStatus {
            version: "0.1.5".into(),
            connected,
            browsers: browsers
                .into_iter()
                .map(|(id, connected)| BrowserSummary {
                    id: id.into(),
                    kind: "chromium".into(),
                    connected,
                    profile_dir: None,
                    pid: None,
                })
                .collect(),
            extension_protocol: None,
            next_step: None,
            profile_dir: None,
        }
    }

    fn binding(browser: Option<&str>) -> ProfileBinding {
        let bot = BotId::from_ulid(Ulid::new());
        let binding = ProfileBinding::new(
            ProfileId::for_bot(bot),
            ProfileKind::Bot,
            Some(bot),
            "ws",
            DataClass::Internal,
            false,
            true,
        )
        .unwrap();
        match browser {
            Some(id) => binding.with_browser(id),
            None => binding,
        }
    }

    #[test]
    fn a_pinned_browser_must_be_connected_in_live_status() {
        let pinned = binding(Some("chrome-1"));
        assert_eq!(
            resolve_browser(&pinned, &status(true, vec![("chrome-1", true)])).unwrap(),
            "chrome-1"
        );
        assert_eq!(
            resolve_browser(&pinned, &status(true, vec![("chrome-1", false)])),
            Err(BrowserError::BrowserOffline)
        );
        assert_eq!(
            resolve_browser(&pinned, &status(true, vec![("other", true)])),
            Err(BrowserError::BrowserOffline)
        );
        assert_eq!(
            resolve_browser(&pinned, &status(false, vec![("chrome-1", true)])),
            Err(BrowserError::BrowserOffline)
        );
    }

    #[test]
    fn an_unpinned_profile_is_always_refused() {
        let open = binding(None);
        // No fallback, not even to a single connected browser: an unpinned
        // Pastor profile must never silently land on the operator's browser.
        for browsers in [
            vec![("a", true)],
            vec![("a", true), ("b", false)],
            vec![("a", true), ("b", true)],
            vec![],
        ] {
            assert_eq!(
                resolve_browser(&open, &status(true, browsers)),
                Err(BrowserError::ProfileDenied)
            );
        }
    }

    #[test]
    fn the_status_report_never_names_a_browser() {
        let report = status_report(&status(true, vec![("secret-browser-id", true)]));
        assert_eq!(report.connected_browsers, 1);
        assert!(!format!("{report:?}").contains("secret-browser-id"));
    }
}
