//! Idempotency identity and replay authorization.
//!
//! A cached outcome is keyed by `(bot, run, key)` and additionally bound to the
//! exact target, profile, grant version, and clearances that produced it. A
//! retry that reuses a key for another tab, another profile, a changed grant, or
//! a lower clearance is a conflict — never a replay and never a second effect.

use sheeps_core::hash::ContentHash;
use sheeps_core::ids::{BotId, RunId};
use sheeps_core::time::Timestamp;

use super::guard::{Authorization, Gate, Target};
use super::{BrowserGateway, MAX_IDEMPOTENT_KEYS_PER_RUN};
use crate::authorization::Principal;
use crate::class::BrowserTool;
use crate::error::{BrowserError, BrowserResult};
use crate::origin::PageUrl;
use crate::profile::{DataClass, ProfileId};
use crate::protocol::{BrowserRequest, ToolOutcome};
use crate::session::TabHandle;

/// Primary cache key.
pub(super) type CacheKey = (BotId, RunId, String);

/// Where a cached outcome applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CacheTarget {
    /// `browser.status`: no tab.
    None,
    /// A tab that already existed when the call ran.
    Tab(TabHandle),
    /// The tab a cached `browser.open` created.
    Open(TabHandle),
    /// A profile binding.
    Profile(ProfileId),
}

/// What a request targets before it runs.
enum RequestTarget {
    None,
    Tab(TabHandle),
    OpenNew,
    Profile(ProfileId),
}

/// One cached outcome plus the identity it is bound to.
#[derive(Debug, Clone)]
pub(super) struct IdempotentEntry {
    pub(super) tool: BrowserTool,
    pub(super) fingerprint: ContentHash,
    pub(super) target: CacheTarget,
    pub(super) profile: Option<ProfileId>,
    pub(super) grant_version: u64,
    pub(super) provider_clearance: DataClass,
    pub(super) upload_clearance: DataClass,
    /// Effective class of the cached call. A gated result is never replayed.
    pub(super) class: crate::class::ApprovalClass,
    pub(super) outcome: ToolOutcome,
}

impl BrowserGateway {
    /// Parse the target and the effective profile of one request.
    fn request_target(
        &self,
        principal: &Principal,
        request: &BrowserRequest,
    ) -> (RequestTarget, Option<ProfileId>) {
        match request {
            BrowserRequest::Open(open) => {
                // An open without a hint resolves the grant's only profile.
                let profile = open.profile_id.clone().or_else(|| {
                    let mut profiles = principal.grant.profiles.iter();
                    let only = profiles.next()?;
                    if profiles.next().is_some() {
                        None
                    } else {
                        Some(only.clone())
                    }
                });
                (RequestTarget::OpenNew, profile)
            }
            BrowserRequest::ProfileBind(bind) => (
                RequestTarget::Profile(bind.profile_id.clone()),
                Some(bind.profile_id.clone()),
            ),
            _ => match request.handle() {
                Some(handle) => (
                    RequestTarget::Tab(handle.clone()),
                    self.sessions.profile_id(handle),
                ),
                None => (RequestTarget::None, None),
            },
        }
    }

    /// Whether a cached entry still describes this exact call under this grant.
    fn entry_matches(
        &self,
        entry: &IdempotentEntry,
        target: &RequestTarget,
        profile: Option<&ProfileId>,
        principal: &Principal,
    ) -> bool {
        if entry.grant_version != principal.grant.version
            || entry.provider_clearance != principal.grant.provider_clearance
            || entry.upload_clearance != principal.grant.upload_clearance
            || entry.profile.as_ref() != profile
        {
            return false;
        }
        match (target, &entry.target) {
            (RequestTarget::None, CacheTarget::None) => true,
            (RequestTarget::Tab(handle), CacheTarget::Tab(cached)) => handle == cached,
            (RequestTarget::Profile(id), CacheTarget::Profile(cached)) => id == cached,
            // A cached open is only replayable while the tab it created is
            // still live, so `tabs.close` invalidates it.
            (RequestTarget::OpenNew, CacheTarget::Open(handle)) => self.sessions.is_live(handle),
            _ => false,
        }
    }

    /// Whether this run may add another cache entry.
    pub(super) fn has_idempotency_capacity(&self, principal: &Principal) -> bool {
        self.idempotency
            .keys()
            .filter(|(bot, run, _)| bot == &principal.bot_id && run == &principal.run_id)
            .count()
            < MAX_IDEMPOTENT_KEYS_PER_RUN
    }

    /// Replay a cached outcome, or return `None` when the caller must run.
    pub(super) fn replay(
        &mut self,
        principal: &Principal,
        request: &BrowserRequest,
        tool: BrowserTool,
        fingerprint: ContentHash,
        key: &CacheKey,
    ) -> BrowserResult<Option<ToolOutcome>> {
        let cached = match self.idempotency.get(key) {
            None => return Ok(None),
            Some(entry) => {
                if entry.tool != tool || entry.fingerprint != fingerprint {
                    return Err(BrowserError::Conflict);
                }
                // An A2/A3 result was produced by one human decision. Replaying
                // it would bypass a new decision, so the caller must run again
                // and a fresh gate is issued.
                if entry.class.needs_human() {
                    return Ok(None);
                }
                let (target, profile) = self.request_target(principal, request);
                if !self.entry_matches(entry, &target, profile.as_ref(), principal) {
                    return Err(BrowserError::Conflict);
                }
                entry.outcome.clone()
            }
        };
        // A cache hit never bypasses scope, state, clearance, or the ceiling.
        let now = self.clock.now();
        if matches!(self.reauthorize(principal, request, now)?, Gate::Proceed(_)) {
            Ok(Some(cached))
        } else {
            // A human decision is required again: issue a fresh gate.
            Ok(None)
        }
    }

    /// Store an outcome under the exact identity of this call.
    // The arguments mirror the call identity one-to-one; bundling them into a
    // struct would only move the same fields into a temporary.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn remember(
        &mut self,
        principal: &Principal,
        request: &BrowserRequest,
        tool: BrowserTool,
        fingerprint: ContentHash,
        key: CacheKey,
        outcome: ToolOutcome,
        class: crate::class::ApprovalClass,
    ) {
        let (target, _) = self.request_target(principal, request);
        let target = match (target, &outcome) {
            (RequestTarget::None, _) => CacheTarget::None,
            (RequestTarget::Tab(handle), _) => CacheTarget::Tab(handle),
            (RequestTarget::Profile(id), _) => CacheTarget::Profile(id),
            (RequestTarget::OpenNew, ToolOutcome::Opened(opened)) => {
                CacheTarget::Open(opened.handle.clone())
            }
            // An open without an opened outcome is not cacheable.
            (RequestTarget::OpenNew, _) => return,
        };
        let profile = match &target {
            CacheTarget::Tab(handle) | CacheTarget::Open(handle) => {
                self.sessions.profile_id(handle)
            }
            CacheTarget::Profile(id) => Some(id.clone()),
            CacheTarget::None => None,
        };
        self.idempotency.insert(
            key,
            IdempotentEntry {
                tool,
                fingerprint,
                target,
                profile,
                grant_version: principal.grant.version,
                provider_clearance: principal.grant.provider_clearance,
                upload_clearance: principal.grant.upload_clearance,
                class,
                outcome,
            },
        );
    }

    /// Re-run every authorization check before replaying a cached result.
    pub(super) fn reauthorize(
        &mut self,
        principal: &Principal,
        request: &BrowserRequest,
        now: Timestamp,
    ) -> BrowserResult<Gate> {
        let prepared = match request {
            BrowserRequest::Open(open) => PreparedTarget::Open {
                page: PageUrl::parse(&open.url)?,
                profile: open.profile_id.clone(),
            },
            BrowserRequest::ProfileBind(bind) => PreparedTarget::Profile(bind.profile_id.clone()),
            _ => match request.handle() {
                Some(handle) => PreparedTarget::Tab(handle.clone()),
                None => PreparedTarget::None,
            },
        };
        let target = match &prepared {
            PreparedTarget::None => Target::None,
            PreparedTarget::Tab(handle) => Target::Tab(handle),
            PreparedTarget::Open { page, profile } => Target::Open {
                page,
                profile: profile.as_ref(),
            },
            PreparedTarget::Profile(id) => Target::Profile(id),
        };
        let expected_digest = match request {
            BrowserRequest::Act(act) => Some(act.page_digest),
            _ => None,
        };
        self.authorize(
            principal,
            Authorization {
                tool: request.tool(),
                target,
                spec: request.operation_spec(None),
                summary: request.summary(None),
                expected_digest,
                // A replay must not spend or forge an approval.
                approval: None,
            },
            now,
        )
    }
}

/// Target parsed out of a request so a cached replay can be reauthorized.
enum PreparedTarget {
    None,
    Tab(TabHandle),
    Open {
        page: PageUrl,
        profile: Option<ProfileId>,
    },
    Profile(ProfileId),
}
