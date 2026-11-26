//! Pure deterministic account selection.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{
    AccountState, AccountView, ContinuityMode, QuotaWindow, ReservationView, WaitReason, quota,
};

/// Inputs frozen for one logical route decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteRequest {
    pub run_id: String,
    pub attempt_id: Option<String>,
    pub pool_id: String,
    pub model: String,
    pub model_family: Option<String>,
    pub tier: Option<String>,
    pub workspace: String,
    pub preferred_account_id: Option<String>,
    pub required_account_id: Option<String>,
    pub current_account_id: Option<String>,
    pub continuity_mode: ContinuityMode,
}

/// Result of applying policy and quota filters before ranking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteDecision {
    Selected {
        account_id: String,
        selection_cycle: u64,
    },
    Waiting {
        reason: WaitReason,
        candidate_accounts: Vec<String>,
        wake_at_ms: Option<i64>,
    },
    Blocked {
        reason: WaitReason,
    },
}

/// One account evaluated by the router.
#[derive(Debug, Clone)]
pub struct AccountCandidate {
    pub account: AccountView,
    pub windows: Vec<QuotaWindow>,
    pub reservations: ReservationView,
}

/// Plans one admission without performing I/O.
///
/// Ordering is deterministic: opaque continuity, hard pin, authorization/capability,
/// quota scopes, sticky priority, least reservations, then stable round-robin.
pub fn plan_route(
    request: &RouteRequest,
    candidates: &[AccountCandidate],
    selection_cycle: u64,
    now_ms: i64,
) -> RouteDecision {
    let compatible: Vec<_> = candidates
        .iter()
        .filter(|candidate| {
            candidate.account.engine == "codex"
                && candidate.account.provider == "openai"
                && candidate.account.state == AccountState::Ready
                && candidate
                    .account
                    .workspace_scopes
                    .iter()
                    .any(|scope| scope == &request.workspace)
                && candidate.account.distinct_subject_status
                    != super::DistinctSubjectStatus::SuspectedDuplicate
                && candidate.account.binding.as_ref().is_some_and(|binding| {
                    binding.endpoint_scope == super::DEFAULT_ENDPOINT_SCOPE
                        && binding.models.iter().any(|model| model == &request.model)
                })
        })
        .collect();

    if !request.continuity_mode.permits_account_change() {
        if let Some(current) = request.current_account_id.as_deref() {
            // A hard pin cannot silently move an opaque in-progress turn to a
            // different account. This is a policy block, not a capacity wait.
            if request
                .required_account_id
                .as_deref()
                .is_some_and(|required| required != current)
            {
                return RouteDecision::Blocked {
                    reason: WaitReason::BlockedResume,
                };
            }
            if let Some(candidate) = compatible
                .iter()
                .find(|candidate| candidate.account.account_id == current)
            {
                if candidate.reservations.active_concurrency < candidate.account.max_concurrency
                    && quota_admits(candidate, request, candidates, now_ms)
                {
                    return RouteDecision::Selected {
                        account_id: current.to_owned(),
                        selection_cycle: selection_cycle.saturating_add(1),
                    };
                }
                return waiting_for_accounts(
                    request,
                    &[candidate],
                    candidates,
                    WaitReason::BlockedResume,
                    now_ms,
                );
            }
            return RouteDecision::Waiting {
                reason: WaitReason::BlockedResume,
                candidate_accounts: vec![current.to_owned()],
                wake_at_ms: None,
            };
        }
    }

    if let Some(required) = request.required_account_id.as_deref() {
        if let Some(candidate) = compatible
            .iter()
            .find(|candidate| candidate.account.account_id == required)
        {
            if candidate.reservations.active_concurrency < candidate.account.max_concurrency
                && quota_admits(candidate, request, candidates, now_ms)
            {
                return RouteDecision::Selected {
                    account_id: required.to_owned(),
                    selection_cycle: selection_cycle.saturating_add(1),
                };
            }
            return waiting_for_accounts(
                request,
                &[candidate],
                candidates,
                WaitReason::RequiredAccount,
                now_ms,
            );
        }
        // A hard pin never falls through to another account, even when the
        // pinned enrollment is missing, disabled, or unauthorized.
        return RouteDecision::Waiting {
            reason: WaitReason::RequiredAccount,
            candidate_accounts: vec![required.to_owned()],
            wake_at_ms: None,
        };
    }

    let eligible: Vec<_> = compatible
        .iter()
        .copied()
        .filter(|candidate| {
            candidate.reservations.active_concurrency < candidate.account.max_concurrency
                && quota_admits(candidate, request, candidates, now_ms)
        })
        .collect();

    if let Some(preferred) = request.preferred_account_id.as_deref() {
        if eligible
            .iter()
            .any(|candidate| candidate.account.account_id == preferred)
        {
            return RouteDecision::Selected {
                account_id: preferred.to_owned(),
                selection_cycle: selection_cycle.saturating_add(1),
            };
        }
    }

    if let Some(selected) = rank_candidates(&eligible, selection_cycle) {
        return RouteDecision::Selected {
            account_id: selected.account.account_id.clone(),
            selection_cycle: selection_cycle.saturating_add(1),
        };
    }

    if compatible.is_empty() {
        let has_auth_repair = candidates.iter().any(|candidate| {
            matches!(
                candidate.account.state,
                AccountState::PendingLogin | AccountState::NeedsAuth
            )
        });
        return RouteDecision::Waiting {
            reason: if has_auth_repair {
                WaitReason::Authentication
            } else {
                WaitReason::Configuration
            },
            candidate_accounts: Vec::new(),
            wake_at_ms: None,
        };
    }

    waiting_for_accounts(
        request,
        &compatible,
        candidates,
        WaitReason::Capacity,
        now_ms,
    )
}

/// Typed durable wake for a waiting route or wait ticket.
///
/// Provider resets are authoritative. Unknown resets and failed probes use a
/// sparse next check, which is never presented as a provider reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WakePlan {
    wake_at_ms: Option<i64>,
}

impl WakePlan {
    /// A waiting route with no durable timer; only an external event wakes it.
    pub const fn none() -> Self {
        Self { wake_at_ms: None }
    }

    /// Sparse check after an unknown reset or a failed probe.
    pub fn next_check(now_ms: i64, probe_count: u32) -> Self {
        Self {
            wake_at_ms: Some(quota::unknown_reset_next_check(now_ms, probe_count)),
        }
    }

    pub const fn wake_at_ms(self) -> Option<i64> {
        self.wake_at_ms
    }

    /// Stable audit label for routing events.
    pub const fn audit_kind(self) -> &'static str {
        if self.wake_at_ms.is_some() {
            "provider_reset_or_next_check"
        } else {
            "none"
        }
    }
}

/// Probe count for a ticket being re-planned. A wake that already passed means
/// one more probe was due.
pub fn next_probe_count(previous_count: u32, previous_wake_at_ms: Option<i64>, now_ms: i64) -> u32 {
    if previous_wake_at_ms.is_some_and(|wake| wake <= now_ms) {
        previous_count.saturating_add(1)
    } else {
        previous_count
    }
}

/// Whether a candidate's blocking quota is what keeps this route waiting.
pub fn has_quota_blocker(
    request: &RouteRequest,
    candidates: &[AccountCandidate],
    candidate_accounts: &[String],
) -> bool {
    let model_family = request.model_family.as_deref().unwrap_or(&request.model);
    candidates.iter().any(|candidate| {
        candidate.windows.iter().any(|window| {
            window.blocking
                && candidate.account.state == AccountState::Ready
                && window
                    .model_family
                    .as_deref()
                    .is_none_or(|family| family == model_family)
                && (candidate_accounts.contains(&candidate.account.account_id)
                    || candidate_accounts.iter().any(|account_id| {
                        candidates
                            .iter()
                            .find(|item| item.account.account_id == *account_id)
                            .is_some_and(|item| {
                                item.account.state == AccountState::Ready
                                    && item
                                        .account
                                        .quota_scopes
                                        .iter()
                                        .any(|scope| scope == &window.scope_key)
                            })
                    }))
        })
    })
}

/// Plans the durable wake for a waiting route.
///
/// A quota-timed reason with a blocking window and no provider reset gets a
/// sparse check. A timer that has already passed, or any repeated timed wait,
/// is replaced by backoff so a stale reset cannot busy-loop admission.
pub fn plan_waiting_wake(
    reason: WaitReason,
    provider_wake_at_ms: Option<i64>,
    quota_blocked: bool,
    now_ms: i64,
    probe_count: u32,
) -> WakePlan {
    let wake_at_ms = provider_wake_at_ms.or_else(|| {
        (quota_blocked && reason.uses_quota_timer())
            .then(|| quota::unknown_reset_next_check(now_ms, probe_count))
    });
    let timed = reason.uses_quota_timer() || reason == WaitReason::BlockedResume;
    if probe_count > 0 && timed && wake_at_ms.is_some_and(|wake| wake <= now_ms) {
        return WakePlan::next_check(now_ms, probe_count);
    }
    WakePlan { wake_at_ms }
}

fn waiting_for_accounts(
    _request: &RouteRequest,
    candidates: &[&AccountCandidate],
    all_candidates: &[AccountCandidate],
    reason: WaitReason,
    now_ms: i64,
) -> RouteDecision {
    let candidate_accounts = candidates
        .iter()
        .map(|candidate| candidate.account.account_id.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let wake_at_ms = if reason.uses_quota_timer() || reason == WaitReason::BlockedResume {
        let model_family = _request.model_family.as_deref().unwrap_or(&_request.model);
        candidates
            .iter()
            .filter_map(|candidate| {
                let windows: Vec<_> = candidate
                    .windows
                    .iter()
                    .chain(all_candidates.iter().flat_map(|other| {
                        other.windows.iter().filter(move |window| {
                            candidate
                                .account
                                .quota_scopes
                                .iter()
                                .any(|scope| scope == &window.scope_key)
                        })
                    }))
                    .filter(|window| {
                        window
                            .model_family
                            .as_deref()
                            .is_none_or(|family| family == model_family)
                    })
                    .cloned()
                    .collect();
                quota::account_ready_at(&windows, now_ms)
            })
            .min()
    } else {
        None
    };
    RouteDecision::Waiting {
        reason,
        candidate_accounts,
        wake_at_ms,
    }
}

fn quota_admits(
    candidate: &AccountCandidate,
    request: &RouteRequest,
    all_candidates: &[AccountCandidate],
    now_ms: i64,
) -> bool {
    let model_family = request.model_family.as_deref().unwrap_or(&request.model);
    let own_windows: Vec<_> = candidate
        .windows
        .iter()
        .filter(|window| {
            window
                .model_family
                .as_deref()
                .is_none_or(|family| family == model_family)
        })
        .collect();
    if own_windows
        .iter()
        .any(|window| window.blocks_at(now_ms) || window.requires_probe_at(now_ms))
    {
        return false;
    }

    // A scope observed exhausted on one enrollment blocks every local member
    // of that scope. This prevents an organization/project cap from being
    // bypassed by switching credentials.
    for scope in &candidate.account.quota_scopes {
        for other in all_candidates {
            if !other
                .account
                .quota_scopes
                .iter()
                .any(|candidate_scope| candidate_scope == scope)
            {
                continue;
            }
            if other.windows.iter().any(|window| {
                window.scope_key == *scope
                    && window
                        .model_family
                        .as_deref()
                        .is_none_or(|family| family == model_family)
                    && (window.blocks_at(now_ms) || window.requires_probe_at(now_ms))
            }) {
                return false;
            }
        }
    }
    true
}

fn rank_candidates<'a>(
    eligible: &[&'a AccountCandidate],
    selection_cycle: u64,
) -> Option<&'a AccountCandidate> {
    if eligible.is_empty() {
        return None;
    }
    let highest_priority = eligible
        .iter()
        .map(|candidate| candidate.account.priority)
        .min()?;
    let priority_group: Vec<_> = eligible
        .iter()
        .copied()
        .filter(|candidate| candidate.account.priority == highest_priority)
        .collect();
    let least_concurrency = priority_group
        .iter()
        .map(|candidate| candidate.reservations.active_concurrency)
        .min()?;
    let concurrency_group: Vec<_> = priority_group
        .into_iter()
        .filter(|candidate| candidate.reservations.active_concurrency == least_concurrency)
        .collect();
    let least_tokens = concurrency_group
        .iter()
        .map(|candidate| candidate.reservations.reserved_tokens)
        .min()?;
    let mut tied: Vec<_> = concurrency_group
        .into_iter()
        .filter(|candidate| candidate.reservations.reserved_tokens == least_tokens)
        .collect();
    tied.sort_by(|left, right| left.account.account_id.cmp(&right.account.account_id));
    let index = usize::try_from(selection_cycle % tied.len() as u64).unwrap_or(0);
    Some(tied[index])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{DistinctSubjectStatus, EngineBinding};

    fn account(id: &str, priority: i32) -> AccountCandidate {
        AccountCandidate {
            account: AccountView {
                account_id: id.into(),
                engine: "codex".into(),
                provider: "openai".into(),
                state: AccountState::Ready,
                priority,
                max_concurrency: 1,
                workspace_scopes: vec!["/workspace".into()],
                quota_scopes: vec![format!("account:{id}")],
                distinct_subject_status: DistinctSubjectStatus::Unknown,
                binding: Some(EngineBinding {
                    account_id: id.into(),
                    cli_version: "test".into(),
                    protocol_version: "2".into(),
                    credential_ref: format!("codex-managed://{id}"),
                    engine_home: format!("/engine/{id}"),
                    endpoint_scope: crate::accounts::DEFAULT_ENDPOINT_SCOPE.into(),
                    credential_generation: 1,
                    models: vec!["gpt-test".into()],
                    continuity_mode: ContinuityMode::OpaqueCli,
                }),
            },
            windows: Vec::new(),
            reservations: ReservationView {
                account_id: id.into(),
                active_concurrency: 0,
                reserved_tokens: 0,
            },
        }
    }

    fn request() -> RouteRequest {
        RouteRequest {
            run_id: "run_1".into(),
            attempt_id: None,
            pool_id: "pool_1".into(),
            model: "gpt-test".into(),
            model_family: None,
            tier: Some("medium".into()),
            workspace: "/workspace".into(),
            preferred_account_id: None,
            required_account_id: None,
            current_account_id: None,
            continuity_mode: ContinuityMode::NewThread,
        }
    }

    fn exhausted(candidate: &mut AccountCandidate, reset_at_ms: Option<i64>) {
        candidate.windows.push(QuotaWindow {
            window_id: "window".into(),
            account_id: candidate.account.account_id.clone(),
            scope_key: format!("account:{}", candidate.account.account_id),
            limit_id: "codex".into(),
            dimension: "primary".into(),
            model_family: None,
            used_percent: Some(100.0),
            reset_at_ms,
            not_before_ms: None,
            source: "provider".into(),
            confidence: "provider_reported".into(),
            blocking: true,
            observed_at_ms: 1,
            expires_at_ms: None,
            revision: 1,
        });
    }

    #[test]
    fn rotation_is_deterministic_and_uses_stable_round_robin_ties() {
        let candidates = vec![account("b", 0), account("a", 0)];
        let first = plan_route(&request(), &candidates, 0, 100);
        let second = plan_route(&request(), &candidates, 1, 100);
        assert_eq!(
            first,
            RouteDecision::Selected {
                account_id: "a".into(),
                selection_cycle: 1
            }
        );
        assert_eq!(
            second,
            RouteDecision::Selected {
                account_id: "b".into(),
                selection_cycle: 2
            }
        );
    }

    #[test]
    fn least_reserved_wins_before_round_robin() {
        let mut a = account("a", 0);
        let b = account("b", 0);
        a.reservations.active_concurrency = 1;
        let decision = plan_route(&request(), &[a, b], 99, 100);
        assert_eq!(
            decision,
            RouteDecision::Selected {
                account_id: "b".into(),
                selection_cycle: 100
            }
        );
    }

    #[test]
    fn exhausted_account_rotates_to_ready_account() {
        let mut a = account("a", 0);
        let b = account("b", 0);
        exhausted(&mut a, Some(10_000));
        assert_eq!(
            plan_route(&request(), &[a, b], 0, 100),
            RouteDecision::Selected {
                account_id: "b".into(),
                selection_cycle: 1
            }
        );
    }

    #[test]
    fn model_specific_exhaustion_does_not_block_an_unrelated_model() {
        let mut a = account("a", 0);
        exhausted(&mut a, Some(10_000));
        a.windows[0].model_family = Some("gpt-other".into());
        assert_eq!(
            plan_route(&request(), &[a], 0, 100),
            RouteDecision::Selected {
                account_id: "a".into(),
                selection_cycle: 1
            }
        );
    }

    #[test]
    fn account_at_its_concurrency_cap_waits_without_a_fictional_reset() {
        let mut a = account("a", 0);
        a.reservations.active_concurrency = 1;
        assert_eq!(
            plan_route(&request(), &[a], 0, 100),
            RouteDecision::Waiting {
                reason: WaitReason::Capacity,
                candidate_accounts: vec!["a".into()],
                wake_at_ms: None,
            }
        );
    }

    #[test]
    fn hard_pin_waits_instead_of_using_another_ready_account() {
        let mut a = account("a", 0);
        let b = account("b", 0);
        exhausted(&mut a, Some(10_000));
        let mut pinned = request();
        pinned.required_account_id = Some("a".into());
        assert_eq!(
            plan_route(&pinned, &[a, b], 0, 100),
            RouteDecision::Waiting {
                reason: WaitReason::RequiredAccount,
                candidate_accounts: vec!["a".into()],
                wake_at_ms: Some(10_000),
            }
        );
    }

    #[test]
    fn opaque_in_progress_turn_never_rotates_without_a_qualified_handoff() {
        let mut a = account("a", 0);
        let b = account("b", 0);
        exhausted(&mut a, Some(10_000));
        let mut resume = request();
        resume.continuity_mode = ContinuityMode::OpaqueCli;
        resume.current_account_id = Some("a".into());
        assert_eq!(
            plan_route(&resume, &[a, b], 0, 100),
            RouteDecision::Waiting {
                reason: WaitReason::BlockedResume,
                candidate_accounts: vec!["a".into()],
                wake_at_ms: Some(10_000),
            }
        );
    }

    #[test]
    fn conflicting_hard_pin_blocks_before_opaque_continuity_can_wait() {
        let a = account("a", 0);
        let b = account("b", 0);
        let mut resume = request();
        resume.continuity_mode = ContinuityMode::OpaqueCli;
        resume.current_account_id = Some("a".into());
        resume.required_account_id = Some("b".into());
        assert_eq!(
            plan_route(&resume, &[a, b], 0, 100),
            RouteDecision::Blocked {
                reason: WaitReason::BlockedResume,
            }
        );
    }

    #[test]
    fn all_exhausted_uses_earliest_fully_eligible_account() {
        let mut a = account("a", 0);
        let mut b = account("b", 0);
        exhausted(&mut a, Some(20_000));
        exhausted(&mut b, Some(15_000));
        assert_eq!(
            plan_route(&request(), &[a, b], 0, 100),
            RouteDecision::Waiting {
                reason: WaitReason::Capacity,
                candidate_accounts: vec!["a".into(), "b".into()],
                wake_at_ms: Some(15_000),
            }
        );
    }

    #[test]
    fn multiple_required_windows_use_the_latest_reset() {
        let mut a = account("a", 0);
        exhausted(&mut a, Some(10_000));
        let mut secondary = a.windows[0].clone();
        secondary.window_id = "secondary".into();
        secondary.dimension = "secondary".into();
        secondary.reset_at_ms = Some(30_000);
        a.windows.push(secondary);
        assert_eq!(
            plan_route(&request(), &[a], 0, 100),
            RouteDecision::Waiting {
                reason: WaitReason::Capacity,
                candidate_accounts: vec!["a".into()],
                wake_at_ms: Some(30_000),
            }
        );
    }

    #[test]
    fn passed_reset_requires_a_fresh_probe() {
        let mut a = account("a", 0);
        exhausted(&mut a, Some(50));
        assert!(matches!(
            plan_route(&request(), &[a], 0, 100),
            RouteDecision::Waiting {
                wake_at_ms: Some(100),
                ..
            }
        ));
    }

    #[test]
    fn unauthorized_workspace_is_configuration_not_capacity() {
        let a = account("a", 0);
        let mut denied = request();
        denied.workspace = "/other".into();
        assert_eq!(
            plan_route(&denied, &[a], 0, 100),
            RouteDecision::Waiting {
                reason: WaitReason::Configuration,
                candidate_accounts: Vec::new(),
                wake_at_ms: None,
            }
        );
    }

    #[test]
    fn shared_scope_exhaustion_uses_the_shared_known_reset() {
        let mut a = account("a", 0);
        let mut b = account("b", 0);
        a.account.quota_scopes = vec!["organization:shared".into()];
        b.account.quota_scopes = vec!["organization:shared".into()];
        a.windows.push(QuotaWindow {
            window_id: "shared".into(),
            account_id: "a".into(),
            scope_key: "organization:shared".into(),
            limit_id: "codex".into(),
            dimension: "primary".into(),
            model_family: None,
            used_percent: Some(100.0),
            reset_at_ms: Some(20_000),
            not_before_ms: None,
            source: "provider".into(),
            confidence: "confirmed".into(),
            blocking: true,
            observed_at_ms: 1,
            expires_at_ms: None,
            revision: 1,
        });
        assert_eq!(
            plan_route(&request(), &[a, b], 0, 100),
            RouteDecision::Waiting {
                reason: WaitReason::Capacity,
                candidate_accounts: vec!["a".into(), "b".into()],
                wake_at_ms: Some(20_000),
            }
        );
    }

    #[test]
    fn shared_scope_exhaustion_blocks_every_member() {
        let mut a = account("a", 0);
        let mut b = account("b", 0);
        a.account.quota_scopes = vec!["organization:shared".into()];
        b.account.quota_scopes = vec!["organization:shared".into()];
        a.windows.push(QuotaWindow {
            window_id: "shared".into(),
            account_id: "a".into(),
            scope_key: "organization:shared".into(),
            limit_id: "codex".into(),
            dimension: "primary".into(),
            model_family: None,
            used_percent: Some(100.0),
            reset_at_ms: Some(10_000),
            not_before_ms: None,
            source: "provider".into(),
            confidence: "confirmed".into(),
            blocking: true,
            observed_at_ms: 1,
            expires_at_ms: None,
            revision: 1,
        });
        assert!(matches!(
            plan_route(&request(), &[a, b], 0, 100),
            RouteDecision::Waiting {
                reason: WaitReason::Capacity,
                ..
            }
        ));
    }
}
