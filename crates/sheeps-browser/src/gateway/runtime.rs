//! Run lifecycle: opening tabs, handoff, idle retirement, and end of run.

use std::net::IpAddr;

use super::guard::{self, Authorized, OBSERVE_ITEMS, resolve_browser};
use super::{BrowserGateway, HANDOFF_GRACE_MS, PendingHandoff, RunEnd};
use crate::adapter::{AdapterOpen, AdapterPage, HandoffOutcome, HandoffStatus};
use crate::authorization::Principal;
use crate::class::BrowserTool;
use crate::error::{BrowserError, BrowserResult};
use crate::origin::PageUrl;
use crate::profile::{ProfileBinding, ProfileId, ProfileKind, close_ephemeral};
use crate::protocol::{
    HandoffReport, HandoffRequest, HandoffState, OpenRequest, OpenResult, ToolOutcome,
};
use crate::session::{BrowserSession, SessionDraft, SessionState, TabHandle};
use crate::text::{OpaqueText, sanitize_text};
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::time::Timestamp;

impl BrowserGateway {
    /// Close tabs idle past `limits.idle_tab_ms`.
    ///
    /// A close that Browse may have failed to perform leaves the tab `unknown`
    /// for reconciliation instead of being forgotten.
    pub(super) fn retire_idle_tabs(&mut self, now: Timestamp) {
        for handle in self.sessions.idle_since(now, self.limits.idle_tab_ms) {
            let _ = self.close_session(&handle, now);
        }
    }

    /// Close one tab and forget it only when Browse agrees or reports it gone.
    ///
    /// A close that may have failed leaves the tab `unknown` for reconciliation
    /// and keeps its handle, so the caller can retry.
    pub(super) fn close_session(
        &mut self,
        handle: &TabHandle,
        now: Timestamp,
    ) -> BrowserResult<()> {
        let Some(browse_tab) = self.sessions.browse_tab(handle) else {
            return Err(BrowserError::TabGone);
        };
        match self.adapter.close_tab(browse_tab) {
            Ok(()) | Err(BrowserError::TabGone) => {
                self.forget_session(handle);
                Ok(())
            }
            // Browse offline means no tab can still be assumed to exist; the
            // handles stay for reconciliation as `unknown`.
            Err(BrowserError::BrowserOffline) => {
                self.sessions.invalidate_all(now);
                Err(BrowserError::BrowserOffline)
            }
            // Any other refusal before sending proves the tab is still there,
            // so the handle stays usable; only a possibly-sent close is unknown.
            Err(error) if guard::definite_failure(&error) => Err(error),
            Err(error) => {
                self.mark_unknown(handle, now);
                Err(error)
            }
        }
    }

    /// Drop a session and its handoff without asking Browse.
    ///
    /// Used when Browse says the tab is gone, so a dead handle cannot be
    /// resolved again. A pending human handoff is cancelled first.
    pub(super) fn forget_session(&mut self, handle: &TabHandle) {
        if let Some(pending) = self.handoffs.remove(handle) {
            let _ = self.adapter.handoff_cancel(pending.ticket);
        }
        let _ = self.sessions.remove(handle);
    }

    /// End a run: close its tabs, drop its approvals, idempotency entries,
    /// staged and sealed artifacts, and erase its ephemeral profile.
    ///
    /// If any tab could not be closed, no run state is deleted: an orphan tab
    /// may still hold that run's cookies, artifacts, or approved operation.
    /// The caller must retry once the tabs are reconciled.
    pub fn end_run(&mut self, bot: BotId, run: RunId) -> RunEnd {
        let now = self.clock.now();
        let mut closed_tabs = 0;
        let mut failed_tabs = 0;
        for handle in self.sessions.handles_for_run(bot, run) {
            match self.close_session(&handle, now) {
                Ok(()) => closed_tabs += 1,
                Err(_) => failed_tabs += 1,
            }
        }
        if failed_tabs > 0 {
            return RunEnd {
                closed_tabs,
                failed_tabs,
                profile_erased: false,
            };
        }
        // Always clear this bot's run-scoped state, keyed by (bot, run).
        self.tainted_runs.remove(&(bot, run));
        self.approvals.forget_run(bot, run);
        self.idempotency
            .retain(|(entry_bot, entry_run, _), _| !(*entry_bot == bot && *entry_run == run));
        let _ = self.artifacts.discard_run(bot, run);
        // Only refuse profile cleanup when the profile exists and belongs to a
        // different bot. A missing profile needs no guard; skipping cleanup in
        // that case left approvals and idempotency entries alive.
        let profile = ProfileId::for_run(run);
        if self
            .profiles
            .get(&profile)
            .is_some_and(|binding| !binding.owned_by(bot))
        {
            return RunEnd {
                closed_tabs,
                failed_tabs,
                profile_erased: false,
            };
        }
        // The run's ephemeral browser profile is gone, so its authentication
        // mark cannot apply to anything else.
        self.authenticated_profiles.remove(&profile);
        let _ = self.auth_store.clear_authenticated(&profile);
        let profile_erased = match &self.profile_files {
            Some(files) => close_ephemeral(files, &mut self.profiles, &profile).is_ok(),
            None => match self.profiles.get(&profile) {
                Some(binding) if binding.kind() == ProfileKind::EphemeralRun => {
                    self.profiles.remove(&profile).is_some()
                }
                _ => false,
            },
        };
        RunEnd {
            closed_tabs,
            failed_tabs,
            profile_erased,
        }
    }

    pub(super) fn open_tab(
        &mut self,
        principal: &Principal,
        request: &OpenRequest,
        page: &PageUrl,
        auth: &Authorized,
        now: Timestamp,
    ) -> BrowserResult<ToolOutcome> {
        let binding = auth.profile()?.clone();
        if !self.adapter.profile_isolation_proven(&binding) {
            return Err(BrowserError::Unavailable("profile_isolation_unproven"));
        }
        let origin = page.origin()?;
        let open = self.sessions.count_for_bot(principal.bot_id);
        self.quotas.check_tabs(open, self.limits.max_tabs_per_bot)?;
        self.quotas.charge_navigation(
            principal.bot_id,
            now,
            self.limits.max_navigations_per_minute,
        )?;
        // The browser id comes from live status, never from the model.
        let status = self.adapter.status()?;
        let browser_id = resolve_browser(&binding, &status)?;
        // The bot cannot choose a group outside its run: the run id is always
        // the prefix, so two runs can never share or hijack a Browse group.
        let run = principal.run_id.to_string().to_ascii_lowercase();
        // One group per open attempt, still prefixed by the run. A later
        // ambiguous-open compensation can close this attempt without touching
        // tabs opened earlier in the same run.
        self.open_sequence = self.open_sequence.wrapping_add(1);
        let attempt = self.open_sequence;
        let group = match request.group.as_deref() {
            Some(suffix) => format!("run-{run}.{suffix}.open-{attempt}"),
            None => format!("run-{run}.open-{attempt}"),
        };
        let addresses = auth
            .resolved
            .as_deref()
            .ok_or(BrowserError::Internal("open_resolution"))?;
        let profile_dir = match &self.profile_files {
            Some(files) => files.create(binding.id())?,
            None => std::path::PathBuf::new(),
        };
        let opened = match self.adapter.open(&AdapterOpen {
            url: page.as_str().to_owned(),
            read_only: request.read_only || binding.read_only(),
            group: group.clone(),
            allowed_origins: vec![origin.to_string()],
            browser_id: browser_id.clone(),
            profile_dir,
        }) {
            Ok(opened) => opened,
            Err(error) => {
                // An ambiguous open may have created a tab the gateway never
                // received a handle for. Abandon the whole run group so no
                // unhandled tab survives; a real Browse-side group close is a
                // declared gap.
                if matches!(error, BrowserError::AmbiguousResult(_)) {
                    let _ = self.adapter.close_group(&group);
                }
                return Err(error);
            }
        };
        match self.finish_open(
            principal,
            request,
            &binding,
            group,
            &opened,
            &browser_id,
            addresses,
            now,
        ) {
            Ok(outcome) => Ok(outcome),
            Err(error) => {
                let _ = self.adapter.close_tab(opened.tab);
                Err(error)
            }
        }
    }

    // One bounded frame of an open: the caller and the adapter already hold
    // these values, and the grouping is deliberate at the call site.
    #[allow(clippy::too_many_arguments)]
    fn finish_open(
        &mut self,
        principal: &Principal,
        request: &OpenRequest,
        binding: &ProfileBinding,
        group: String,
        opened: &AdapterPage,
        browser_id: &str,
        addresses: &[IpAddr],
        now: Timestamp,
    ) -> BrowserResult<ToolOutcome> {
        // The tab must belong to the browser chosen from live status. A page
        // that does not name its browser is refused, because the gateway
        // cannot prove which profile it landed in.
        if opened.browser_id.as_deref() != Some(browser_id) {
            return Err(BrowserError::ProfileDenied);
        }
        let requested = PageUrl::parse(&request.url)?.origin()?;
        // The digest is always the snapshot digest, taken now.
        let snapshot = self.adapter.snapshot(opened.tab, OBSERVE_ITEMS)?;
        if snapshot.page.url.is_empty() {
            return Err(BrowserError::AdapterFailure {
                operation: "snapshot",
                retryable: false,
            });
        }
        let landed_url = PageUrl::parse(&snapshot.page.url)?;
        let landed = landed_url.origin()?;
        // Reuse the answers pinned during authorization: an open never
        // resolves the name a second time.
        self.origin_policy.validate_addresses(&landed, addresses)?;
        if landed != requested {
            return Err(BrowserError::DeniedOrigin(landed.to_string()));
        }
        let handle = self.handles.next_handle()?;
        let draft = SessionDraft {
            handle: handle.clone(),
            browse_tab: opened.tab,
            profile_id: binding.id().clone(),
            bot_id: principal.bot_id,
            run_id: principal.run_id,
            workspace_id: principal.workspace_id.clone(),
            group,
            browser_id: browser_id.to_owned(),
            read_only: request.read_only || binding.read_only(),
            allowed_origins: [requested].into_iter().collect(),
            resolved_origin: landed.clone(),
            resolved_addresses: addresses.to_vec(),
        };
        let mut session = BrowserSession::from_draft(draft, now)?;
        // A profile authenticated by an earlier handoff starts new tabs
        // authenticated, without asking the human again.
        if self.authenticated_profiles.contains(binding.id()) {
            session.mark_authenticated(now);
        }
        session.set_page(landed_url.clone(), snapshot.digest, now);
        // A challenge can arrive in the open response or in the first
        // snapshot; either one blocks the tab.
        let challenge = opened
            .challenge
            .as_deref()
            .or(snapshot.page.challenge.as_deref())
            .map(|text| sanitize_text(text, 256).text);
        if challenge.is_some() {
            session.set_state(SessionState::BlockedHuman, now);
        }
        self.sessions.insert(session)?;
        Ok(ToolOutcome::Opened(OpenResult {
            handle,
            url: OpaqueText::new(landed_url.as_str().to_owned()),
            title: OpaqueText::new(sanitize_text(&snapshot.page.title, 256).text),
            profile_id: binding.id().clone(),
            read_only: request.read_only || binding.read_only(),
            page_digest: snapshot.digest,
            challenge,
        }))
    }

    /// Observe after an effect already happened. If the observation fails the
    /// effect still happened, so the answer is ambiguous, never a plain error.
    pub(super) fn observe_after_effect(
        &mut self,
        session: &BrowserSession,
        tool: BrowserTool,
        now: Timestamp,
    ) -> BrowserResult<guard::Observed> {
        match self.observe(session, now) {
            Ok(observed) => Ok(observed),
            Err(_) => {
                self.mark_unknown(session.handle(), now);
                Err(BrowserError::AmbiguousResult(tool.as_str()))
            }
        }
    }

    pub(super) fn handoff(
        &mut self,
        principal: &Principal,
        request: &HandoffRequest,
        auth: &Authorized,
        now: Timestamp,
    ) -> BrowserResult<ToolOutcome> {
        let (session, _) = auth.tab()?;
        let handle = &request.handle;
        if let Some(pending) = self.handoffs.get(handle).copied() {
            return self.poll_handoff(session, pending, now);
        }
        // A human login lends a live session to the run. It never happens on
        // the strength of a tool call alone: the coordinator must have granted
        // authenticated sessions explicitly.
        if !principal.grant.allow_authenticated_sessions {
            return Err(BrowserError::SessionGrantRequired);
        }
        let reason = sanitize_text(&request.reason, crate::protocol::caps::REASON).text;
        let deadline = now
            .checked_add(request.timeout_ms.saturating_add(HANDOFF_GRACE_MS))
            .ok_or(BrowserError::Internal("handoff_deadline"))?;
        let ticket =
            match self
                .adapter
                .handoff_start(session.browse_tab, &reason, request.timeout_ms)
            {
                Ok(ticket) => ticket,
                Err(error) => {
                    return Err(self.mutation_failed(handle, BrowserTool::Handoff, error, now));
                }
            };
        self.sessions
            .set_state(handle, SessionState::BlockedHuman, now)?;
        self.handoffs
            .insert(handle.clone(), PendingHandoff { ticket, deadline });
        Ok(ToolOutcome::Handoff(HandoffReport {
            state: HandoffState::Pending,
            page_digest: session.page_digest(),
        }))
    }

    fn poll_handoff(
        &mut self,
        session: &BrowserSession,
        pending: PendingHandoff,
        now: Timestamp,
    ) -> BrowserResult<ToolOutcome> {
        let handle = session.handle().clone();
        match self.adapter.handoff_poll(pending.ticket) {
            Ok(HandoffStatus::Pending) => {
                if now > pending.deadline {
                    self.handoffs.remove(&handle);
                    let _ = self.adapter.handoff_cancel(pending.ticket);
                    self.mark_unknown(&handle, now);
                    return Err(BrowserError::HandoffTimeout);
                }
                Ok(ToolOutcome::Handoff(HandoffReport {
                    state: HandoffState::Pending,
                    page_digest: session.page_digest(),
                }))
            }
            Ok(HandoffStatus::Done(HandoffOutcome::Continued)) => {
                self.handoffs.remove(&handle);
                self.sessions
                    .set_state(&handle, SessionState::Running, now)?;
                // The operator just logged in. Authentication belongs to the
                // profile, not this one tab: every tab opened later in the same
                // browser profile inherits it and is treated as `Restricted`.
                let profile_id = session.profile_id().clone();
                self.auth_store.mark_authenticated(&profile_id)?;
                self.authenticated_profiles.insert(profile_id.clone());
                self.sessions.mark_profile_authenticated(&profile_id, now);
                match self.observe(session, now) {
                    Ok(observed) => Ok(ToolOutcome::Handoff(HandoffReport {
                        state: HandoffState::Continued,
                        page_digest: Some(observed.digest),
                    })),
                    Err(error) => {
                        self.mark_unknown(&handle, now);
                        Err(error)
                    }
                }
            }
            Ok(HandoffStatus::Done(HandoffOutcome::TimedOut)) => {
                self.handoffs.remove(&handle);
                self.mark_unknown(&handle, now);
                Err(BrowserError::HandoffTimeout)
            }
            Ok(HandoffStatus::Done(HandoffOutcome::Closed)) => {
                self.forget_session(&handle);
                Err(BrowserError::TabGone)
            }
            Err(error) => {
                self.handoffs.remove(&handle);
                Err(self.mutation_failed(&handle, BrowserTool::Handoff, error, now))
            }
        }
    }
}
