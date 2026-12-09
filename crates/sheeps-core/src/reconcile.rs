//! Desired ↔ observed reconciliation (pure domain logic, no Herdr I/O).
//!
//! Rules of the runtime phase (docs/engineering/foundation.md §6):
//! - Subscribe to events before reading the snapshot, tracking `(core_id, epoch, seq)`.
//! - Reset the cursor on `core_id` change (core restart) and drop/rebuild the observed
//!   view on `Missed` or sequence gaps.
//! - Match observed terminals strictly by [`RuntimeLabels`] (`sheeps`, `bot_id`,
//!   `run_id`, `attempt`), never by terminal name.
//! - Never auto-repeat `spawn` or `send` after a timeout without inspecting terminal
//!   state first; map vanished terminals to [`RunState::Unknown`] and treat `keep` + new
//!   shell as recovery rather than retry.

use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult};
use crate::ids::{AttemptId, BotId, RunId};
use crate::model::{FinishReason, RunState};
use crate::ports::runtime::{
    BlockedReason, RuntimeLabels, RuntimeObservation, RuntimeStatus, TerminalRef,
};

/// Cause of an authoritative runtime snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotCause {
    /// Initial snapshot taken after subscribing to events.
    Initial,
    /// Snapshot taken after reconnecting to the runtime.
    Reconnect,
    /// Snapshot required because events were missed or a sequence gap occurred.
    Missed,
}

/// Cursor tracking the runtime event stream before and across snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileCursor {
    /// Unique identifier of the active Herdr core instance.
    pub core_id: String,
    /// Subscription epoch within the core instance.
    pub epoch: u64,
    /// Last applied sequence number, or `None` before the initial snapshot.
    pub seq: Option<u64>,
}

/// Reason a cursor reset and snapshot rebuild are required.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorResetReason {
    /// The runtime `core_id` changed, indicating a core restart.
    CoreRestart {
        /// Previous core identifier.
        previous_core_id: String,
        /// New core identifier.
        new_core_id: String,
    },
    /// An event arrived before any snapshot established a baseline sequence.
    AwaitingInitialSnapshot,
    /// The subscription epoch regressed.
    EpochRegression,
    /// The subscription epoch advanced without a snapshot.
    EpochChanged,
    /// A sequence gap was detected between the last applied sequence and the event.
    SequenceGap {
        /// Next expected sequence number.
        expected: u64,
        /// Sequence number actually received.
        received: u64,
    },
}

/// Outcome of feeding a sequenced runtime event to [`ReconcileCursor`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CursorEventDecision {
    /// Event is contiguous and was applied to the cursor.
    Applied,
    /// Duplicate or already-seen sequence number; safe to ignore.
    Duplicate,
    /// Cache/cursor must be dropped and rebuilt from an authoritative snapshot.
    ResetRequired {
        /// Why a snapshot rebuild is required.
        reason: CursorResetReason,
    },
}

/// Outcome of applying an authoritative snapshot to [`ReconcileCursor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorSnapshotDecision {
    /// Cursor was reset because `core_id` changed; observed view was rebuilt from scratch.
    ResetAndRebuilt,
    /// Observed view was dropped due to `Missed` or epoch advance and rebuilt from snapshot.
    DropAndRebuilt,
    /// Observed view was rebuilt normally (`Initial` or `Reconnect`).
    Rebuilt,
}

impl ReconcileCursor {
    /// Creates a fresh cursor for a core instance awaiting its initial snapshot.
    pub fn new(core_id: impl Into<String>) -> Self {
        Self {
            core_id: core_id.into(),
            epoch: 0,
            seq: None,
        }
    }

    /// Creates a cursor with an explicit epoch and sequence.
    pub fn with_epoch_seq(core_id: impl Into<String>, epoch: u64, seq: Option<u64>) -> Self {
        Self {
            core_id: core_id.into(),
            epoch,
            seq,
        }
    }

    /// Resets the cursor for a new `core_id`, clearing epoch and sequence.
    pub fn reset_for_core(&mut self, new_core_id: impl Into<String>) {
        self.core_id = new_core_id.into();
        self.epoch = 0;
        self.seq = None;
    }

    /// Advances the cursor for an incoming event, detecting restarts and sequence gaps.
    pub fn advance_event(&mut self, core_id: &str, epoch: u64, seq: u64) -> CursorEventDecision {
        if core_id != self.core_id {
            let previous_core_id = self.core_id.clone();
            self.reset_for_core(core_id);
            return CursorEventDecision::ResetRequired {
                reason: CursorResetReason::CoreRestart {
                    previous_core_id,
                    new_core_id: core_id.to_string(),
                },
            };
        }
        if epoch < self.epoch {
            self.seq = None;
            return CursorEventDecision::ResetRequired {
                reason: CursorResetReason::EpochRegression,
            };
        }
        if epoch > self.epoch {
            self.seq = None;
            return CursorEventDecision::ResetRequired {
                reason: CursorResetReason::EpochChanged,
            };
        }
        let Some(current_seq) = self.seq else {
            return CursorEventDecision::ResetRequired {
                reason: CursorResetReason::AwaitingInitialSnapshot,
            };
        };
        if seq <= current_seq {
            return CursorEventDecision::Duplicate;
        }
        let expected = current_seq.saturating_add(1);
        if seq != expected {
            self.seq = None;
            return CursorEventDecision::ResetRequired {
                reason: CursorResetReason::SequenceGap {
                    expected,
                    received: seq,
                },
            };
        }
        self.seq = Some(seq);
        CursorEventDecision::Applied
    }

    /// Applies an authoritative snapshot, updating `core_id`, `epoch`, and `seq`.
    pub fn apply_snapshot(
        &mut self,
        core_id: &str,
        epoch: u64,
        seq: u64,
        cause: SnapshotCause,
    ) -> DomainResult<CursorSnapshotDecision> {
        if core_id.trim().is_empty() {
            return Err(DomainError::invalid_value("core_id"));
        }
        if core_id != self.core_id {
            self.core_id = core_id.to_string();
            self.epoch = epoch;
            self.seq = Some(seq);
            return Ok(CursorSnapshotDecision::ResetAndRebuilt);
        }
        if epoch < self.epoch {
            return Err(DomainError::invalid_value("epoch"));
        }
        let epoch_advanced = epoch > self.epoch;
        self.epoch = epoch;
        self.seq = Some(seq);
        if cause == SnapshotCause::Missed || epoch_advanced {
            Ok(CursorSnapshotDecision::DropAndRebuilt)
        } else {
            Ok(CursorSnapshotDecision::Rebuilt)
        }
    }
}

/// Runtime operation that timed out and requires terminal inspection before any retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimedOutOp {
    /// Terminal creation (`spawn`) timed out.
    Spawn,
    /// Input delivery (`send`) timed out.
    Send,
    /// Stop request (`stop`) timed out.
    Stop,
}

/// Result of inspecting a terminal after an operation timeout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimeoutInspection<'a> {
    /// Terminal has not been inspected yet.
    Pending,
    /// Terminal was inspected and found in the runtime.
    Found(&'a ObservedTerminal),
    /// Terminal was inspected and is absent/vanished from the runtime.
    Vanished,
}

/// Terminal record observed in a Herdr snapshot or event stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservedTerminal {
    /// Opaque runtime reference.
    pub terminal: TerminalRef,
    /// Fixed traceability labels; matching uses these labels and never the terminal name.
    pub labels: RuntimeLabels,
    /// Current observed runtime status.
    pub status: RuntimeStatus,
    /// Whether the terminal is configured with `keep` (persistent shell).
    pub keep: bool,
    /// Whether a new shell was started inside a kept terminal (recovery, not retry).
    pub is_new_shell: bool,
}

impl ObservedTerminal {
    /// Returns whether this observed terminal belongs to the given desired run via [`RuntimeLabels`].
    pub fn matches_run(&self, run: &DesiredRun) -> bool {
        self.labels.sheeps
            && self.labels.bot_id == run.bot_id
            && self.labels.run_id == run.run_id
            && self.labels.attempt == run.attempt_number
    }
}

/// Desired state of a persisted run for reconciliation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesiredRun {
    /// Run identifier.
    pub run_id: RunId,
    /// Owning bot identifier.
    pub bot_id: BotId,
    /// Current attempt identifier, if created.
    pub attempt_id: Option<AttemptId>,
    /// Attempt number (1 in the MVP).
    pub attempt_number: u8,
    /// Current persisted run state.
    pub state: RunState,
    /// Bound terminal reference, if known.
    pub terminal: Option<TerminalRef>,
    /// Pending timed-out operation awaiting inspection before any retry.
    pub pending_timeout_op: Option<TimedOutOp>,
}

/// Concrete reconciliation action emitted by [`Reconciler`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "data")]
pub enum ReconcileAction {
    /// Marks a run as [`RunState::Unknown`] because its terminal vanished or observation was lost.
    MarkRunUnknown {
        /// Run to transition to `Unknown`.
        run_id: RunId,
        /// Sanitized reason code/description.
        reason: String,
    },
    /// Transitions a run based on a verified runtime observation.
    TransitionRun {
        /// Run to transition.
        run_id: RunId,
        /// Target run state.
        to: RunState,
        /// Structured attempt finish reason, when the terminal finished.
        finish_reason: Option<FinishReason>,
        /// Typed runtime observation that triggered the transition.
        observation: RuntimeObservation,
    },
    /// Recovers a `keep` terminal that started a new shell (treated as recovery, never retry).
    RecoverKeepNewShell {
        /// Run owning the kept terminal.
        run_id: RunId,
        /// Kept terminal reference.
        terminal: TerminalRef,
        /// Verified traceability labels.
        labels: RuntimeLabels,
    },
    /// Requests terminal inspection before any retry of a timed-out operation.
    InspectBeforeRetry {
        /// Run whose operation timed out.
        run_id: RunId,
        /// Bound terminal, if any.
        terminal: Option<TerminalRef>,
        /// Operation that timed out.
        op: TimedOutOp,
    },
    /// Allows retrying a timed-out operation only after inspection confirmed it did not take effect.
    RetryAfterInspect {
        /// Run to retry.
        run_id: RunId,
        /// Operation that may now be retried safely.
        op: TimedOutOp,
    },
    /// Stops an orphaned Sheeps-labeled terminal whose run is terminal or unknown in the store.
    StopOrphanTerminal {
        /// Orphaned terminal reference.
        terminal: TerminalRef,
        /// Traceability labels of the orphan terminal.
        labels: RuntimeLabels,
    },
    /// Ignores a terminal that does not carry `sheeps = true`.
    IgnoreUnmanagedTerminal {
        /// Unmanaged terminal reference.
        terminal: TerminalRef,
    },
}

/// Full reconciliation plan produced from an authoritative snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcilePlan {
    /// Updated cursor after applying the snapshot.
    pub cursor: ReconcileCursor,
    /// Whether the prior observed cache was dropped (`core_id` change or `Missed`/epoch change).
    pub dropped_cache: bool,
    /// Ordered reconciliation actions to execute.
    pub actions: Vec<ReconcileAction>,
}

/// Desired ↔ observed reconciler.
#[derive(Debug, Default, Clone, Copy)]
pub struct Reconciler;

impl Reconciler {
    /// Indicates divergence between the desired and observed state.
    pub fn diverged(&self, desired: RunState, observed: RunState) -> bool {
        tracing::debug!(?desired, ?observed, "reconcile divergence check");
        desired != observed
    }

    /// Evaluates a timed-out operation using inspect-before-retry semantics.
    ///
    /// - Never auto-repeats `spawn` or `send` when inspection is [`TimeoutInspection::Pending`].
    /// - Maps a vanished terminal ([`TimeoutInspection::Vanished`]) to [`RunState::Unknown`],
    ///   unless `spawn` timed out before any terminal was bound and the run is still `Starting`
    ///   (in which case `RetryAfterInspect` is safe).
    /// - Treats `keep` + new shell as [`ReconcileAction::RecoverKeepNewShell`], never a retry.
    pub fn reconcile_timeout(
        &self,
        run: &DesiredRun,
        op: TimedOutOp,
        inspection: TimeoutInspection<'_>,
    ) -> ReconcileAction {
        match inspection {
            TimeoutInspection::Pending => ReconcileAction::InspectBeforeRetry {
                run_id: run.run_id,
                terminal: run.terminal.clone(),
                op,
            },
            TimeoutInspection::Vanished => {
                if op == TimedOutOp::Spawn
                    && run.state == RunState::Starting
                    && run.terminal.is_none()
                {
                    ReconcileAction::RetryAfterInspect {
                        run_id: run.run_id,
                        op,
                    }
                } else {
                    ReconcileAction::MarkRunUnknown {
                        run_id: run.run_id,
                        reason: format!("terminal vanished after {op:?} timeout"),
                    }
                }
            }
            TimeoutInspection::Found(obs) => {
                if obs.keep && obs.is_new_shell {
                    return ReconcileAction::RecoverKeepNewShell {
                        run_id: run.run_id,
                        terminal: obs.terminal.clone(),
                        labels: obs.labels.clone(),
                    };
                }
                if let Some(action) = self.action_from_status(run, obs) {
                    return action;
                }
                // Terminal is alive and working/idle; for `send`, do not blindly repeat
                // without explicit caller confirmation, and for `spawn`, terminal already exists.
                ReconcileAction::TransitionRun {
                    run_id: run.run_id,
                    to: RunState::Running,
                    finish_reason: None,
                    observation: RuntimeObservation::new(obs.status.clone()),
                }
            }
        }
    }

    /// Reconciles desired runs against an authoritative runtime snapshot.
    ///
    /// Updates `cursor`, drops the prior observed view on `core_id` change or
    /// `SnapshotCause::Missed`, matches terminals strictly by [`RuntimeLabels`],
    /// enforces inspect-before-retry on timeouts, and identifies orphan terminals.
    #[allow(clippy::too_many_arguments)]
    pub fn reconcile_snapshot(
        &self,
        cursor: &mut ReconcileCursor,
        core_id: &str,
        epoch: u64,
        seq: u64,
        cause: SnapshotCause,
        desired: &[DesiredRun],
        observed: &[ObservedTerminal],
    ) -> DomainResult<ReconcilePlan> {
        let snapshot_decision = cursor.apply_snapshot(core_id, epoch, seq, cause)?;
        let dropped_cache = matches!(
            snapshot_decision,
            CursorSnapshotDecision::ResetAndRebuilt | CursorSnapshotDecision::DropAndRebuilt
        );

        let mut actions = Vec::new();
        let mut matched_indices = vec![false; observed.len()];

        for run in desired {
            let found = observed
                .iter()
                .enumerate()
                .find(|(idx, obs)| !matched_indices[*idx] && obs.matches_run(run));

            if let Some((idx, obs)) = found {
                matched_indices[idx] = true;

                if let Some(op) = run.pending_timeout_op {
                    actions.push(self.reconcile_timeout(run, op, TimeoutInspection::Found(obs)));
                    continue;
                }

                if obs.keep && obs.is_new_shell {
                    actions.push(ReconcileAction::RecoverKeepNewShell {
                        run_id: run.run_id,
                        terminal: obs.terminal.clone(),
                        labels: obs.labels.clone(),
                    });
                    continue;
                }

                if run.state.is_terminal() {
                    actions.push(ReconcileAction::StopOrphanTerminal {
                        terminal: obs.terminal.clone(),
                        labels: obs.labels.clone(),
                    });
                    continue;
                }

                if let Some(action) = self.action_from_status(run, obs) {
                    actions.push(action);
                }
            } else if let Some(op) = run.pending_timeout_op {
                actions.push(self.reconcile_timeout(run, op, TimeoutInspection::Vanished));
            } else if matches!(
                run.state,
                RunState::Running | RunState::WaitingApproval | RunState::BlockedHuman
            ) || (run.state == RunState::Starting && run.terminal.is_some())
            {
                actions.push(ReconcileAction::MarkRunUnknown {
                    run_id: run.run_id,
                    reason: "terminal missing from authoritative snapshot".into(),
                });
            }
        }

        for (idx, obs) in observed.iter().enumerate() {
            if matched_indices[idx] {
                continue;
            }
            if !obs.labels.sheeps {
                actions.push(ReconcileAction::IgnoreUnmanagedTerminal {
                    terminal: obs.terminal.clone(),
                });
            } else {
                actions.push(ReconcileAction::StopOrphanTerminal {
                    terminal: obs.terminal.clone(),
                    labels: obs.labels.clone(),
                });
            }
        }

        Ok(ReconcilePlan {
            cursor: cursor.clone(),
            dropped_cache,
            actions,
        })
    }

    fn action_from_status(
        &self,
        run: &DesiredRun,
        obs: &ObservedTerminal,
    ) -> Option<ReconcileAction> {
        let observation = RuntimeObservation::new(obs.status.clone());
        match &obs.status {
            RuntimeStatus::Working => {
                if run.state == RunState::Starting || run.state == RunState::Unknown {
                    Some(ReconcileAction::TransitionRun {
                        run_id: run.run_id,
                        to: RunState::Running,
                        finish_reason: None,
                        observation,
                    })
                } else {
                    None
                }
            }
            RuntimeStatus::Idle => None,
            RuntimeStatus::Done => Some(ReconcileAction::TransitionRun {
                run_id: run.run_id,
                to: RunState::NeedsReview,
                finish_reason: Some(FinishReason::Exited(0)),
                observation,
            }),
            RuntimeStatus::Exited { code } => Some(ReconcileAction::TransitionRun {
                run_id: run.run_id,
                to: if *code == 0 {
                    RunState::NeedsReview
                } else {
                    RunState::Failed
                },
                finish_reason: Some(FinishReason::Exited(*code)),
                observation,
            }),
            RuntimeStatus::Blocked(BlockedReason::StructuredAction(_)) => {
                if run.state != RunState::WaitingApproval {
                    Some(ReconcileAction::TransitionRun {
                        run_id: run.run_id,
                        to: RunState::WaitingApproval,
                        finish_reason: None,
                        observation,
                    })
                } else {
                    None
                }
            }
            RuntimeStatus::Blocked(_) => {
                if run.state != RunState::BlockedHuman {
                    Some(ReconcileAction::TransitionRun {
                        run_id: run.run_id,
                        to: RunState::BlockedHuman,
                        finish_reason: None,
                        observation,
                    })
                } else {
                    None
                }
            }
            RuntimeStatus::Error => Some(ReconcileAction::TransitionRun {
                run_id: run.run_id,
                to: RunState::Failed,
                finish_reason: Some(FinishReason::Stopped),
                observation,
            }),
            RuntimeStatus::Lost => Some(ReconcileAction::TransitionRun {
                run_id: run.run_id,
                to: RunState::Unknown,
                finish_reason: Some(FinishReason::RuntimeLost),
                observation,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulid::Ulid;

    fn bot_id(n: u128) -> BotId {
        BotId::from_ulid(Ulid::from_parts(1, n))
    }

    fn run_id(n: u128) -> RunId {
        RunId::from_ulid(Ulid::from_parts(2, n))
    }

    fn attempt_id(n: u128) -> AttemptId {
        AttemptId::from_ulid(Ulid::from_parts(3, n))
    }

    fn labels(bot: BotId, run: RunId, attempt: u8, sheeps: bool) -> RuntimeLabels {
        RuntimeLabels {
            sheeps,
            bot_id: bot,
            run_id: run,
            attempt,
        }
    }

    fn desired(bot: BotId, run: RunId, state: RunState) -> DesiredRun {
        DesiredRun {
            run_id: run,
            bot_id: bot,
            attempt_id: Some(attempt_id(1)),
            attempt_number: 1,
            state,
            terminal: Some(TerminalRef::new("term-1", None).unwrap()),
            pending_timeout_op: None,
        }
    }

    fn observed(term_id: &str, bot: BotId, run: RunId, status: RuntimeStatus) -> ObservedTerminal {
        ObservedTerminal {
            terminal: TerminalRef::new(term_id, None).unwrap(),
            labels: labels(bot, run, 1, true),
            status,
            keep: false,
            is_new_shell: false,
        }
    }

    #[test]
    fn equal_states_do_not_diverge() {
        assert!(!Reconciler.diverged(RunState::Queued, RunState::Queued));
    }

    #[test]
    fn different_states_diverge() {
        assert!(Reconciler.diverged(RunState::Queued, RunState::Running));
    }

    #[test]
    fn core_id_change_resets_cursor_and_rebuilds_without_duplicating() {
        let mut cursor = ReconcileCursor::with_epoch_seq("core-a", 3, Some(42));
        let event_decision = cursor.advance_event("core-b", 1, 1);
        assert_eq!(
            event_decision,
            CursorEventDecision::ResetRequired {
                reason: CursorResetReason::CoreRestart {
                    previous_core_id: "core-a".into(),
                    new_core_id: "core-b".into(),
                }
            }
        );
        assert_eq!(cursor.core_id, "core-b");
        assert_eq!(cursor.epoch, 0);
        assert_eq!(cursor.seq, None);

        let bot = bot_id(1);
        let run = run_id(1);
        let desired_runs = vec![desired(bot, run, RunState::Running)];
        let observed_terms = vec![observed("term-new", bot, run, RuntimeStatus::Working)];

        let plan = Reconciler
            .reconcile_snapshot(
                &mut cursor,
                "core-b",
                1,
                10,
                SnapshotCause::Reconnect,
                &desired_runs,
                &observed_terms,
            )
            .unwrap();
        assert!(plan.dropped_cache);
        assert_eq!(cursor.core_id, "core-b");
        assert_eq!(cursor.epoch, 1);
        assert_eq!(cursor.seq, Some(10));
        assert!(plan.actions.is_empty());
    }

    #[test]
    fn missed_and_seq_gap_drop_cache_and_mark_vanished_running_unknown() {
        let mut cursor = ReconcileCursor::with_epoch_seq("core-a", 1, Some(5));
        assert_eq!(
            cursor.advance_event("core-a", 1, 5),
            CursorEventDecision::Duplicate
        );
        assert_eq!(
            cursor.advance_event("core-a", 1, 6),
            CursorEventDecision::Applied
        );
        assert_eq!(
            cursor.advance_event("core-a", 1, 9),
            CursorEventDecision::ResetRequired {
                reason: CursorResetReason::SequenceGap {
                    expected: 7,
                    received: 9,
                }
            }
        );
        assert_eq!(cursor.seq, None);

        let bot = bot_id(1);
        let run = run_id(2);
        let desired_runs = vec![desired(bot, run, RunState::Running)];
        let plan = Reconciler
            .reconcile_snapshot(
                &mut cursor,
                "core-a",
                1,
                12,
                SnapshotCause::Missed,
                &desired_runs,
                &[],
            )
            .unwrap();
        assert!(plan.dropped_cache);
        assert_eq!(cursor.seq, Some(12));
        assert_eq!(
            plan.actions,
            vec![ReconcileAction::MarkRunUnknown {
                run_id: run,
                reason: "terminal missing from authoritative snapshot".into(),
            }]
        );
    }

    #[test]
    fn matching_uses_runtime_labels_never_terminal_name() {
        let bot = bot_id(1);
        let run = run_id(1);
        let other_run = run_id(99);
        let desired_runs = vec![desired(bot, run, RunState::Running)];
        // Same terminal name ("term-1"), but labels belong to another run and unmanaged terminal.
        let mut mismatched = observed("term-1", bot, other_run, RuntimeStatus::Working);
        mismatched.labels.sheeps = true;
        let mut unmanaged = observed("term-1", bot, run, RuntimeStatus::Working);
        unmanaged.labels.sheeps = false;

        let mut cursor = ReconcileCursor::new("core-a");
        let plan = Reconciler
            .reconcile_snapshot(
                &mut cursor,
                "core-a",
                1,
                1,
                SnapshotCause::Initial,
                &desired_runs,
                &[mismatched.clone(), unmanaged.clone()],
            )
            .unwrap();

        assert!(plan.actions.contains(&ReconcileAction::MarkRunUnknown {
            run_id: run,
            reason: "terminal missing from authoritative snapshot".into(),
        }));
        assert!(plan.actions.contains(&ReconcileAction::StopOrphanTerminal {
            terminal: mismatched.terminal,
            labels: mismatched.labels,
        }));
        assert!(
            plan.actions
                .contains(&ReconcileAction::IgnoreUnmanagedTerminal {
                    terminal: unmanaged.terminal,
                })
        );
    }

    #[test]
    fn timeout_inspect_before_retry_and_keep_new_shell_recovery() {
        let bot = bot_id(1);
        let run = run_id(10);
        let mut d = desired(bot, run, RunState::Running);
        d.pending_timeout_op = Some(TimedOutOp::Send);

        // Pending inspection must request inspection, never auto-retry.
        assert_eq!(
            Reconciler.reconcile_timeout(&d, TimedOutOp::Send, TimeoutInspection::Pending),
            ReconcileAction::InspectBeforeRetry {
                run_id: run,
                terminal: d.terminal.clone(),
                op: TimedOutOp::Send,
            }
        );

        // Vanished terminal maps to Unknown.
        assert_eq!(
            Reconciler.reconcile_timeout(&d, TimedOutOp::Send, TimeoutInspection::Vanished),
            ReconcileAction::MarkRunUnknown {
                run_id: run,
                reason: "terminal vanished after Send timeout".into(),
            }
        );

        // `keep` + new shell is recovery, not retry.
        let mut keep_obs = observed("term-1", bot, run, RuntimeStatus::Working);
        keep_obs.keep = true;
        keep_obs.is_new_shell = true;
        assert_eq!(
            Reconciler.reconcile_timeout(&d, TimedOutOp::Send, TimeoutInspection::Found(&keep_obs)),
            ReconcileAction::RecoverKeepNewShell {
                run_id: run,
                terminal: keep_obs.terminal.clone(),
                labels: keep_obs.labels.clone(),
            }
        );

        // Spawn timeout before terminal existed, confirmed absent -> safe to retry.
        let mut spawn_d = desired(bot, run_id(11), RunState::Starting);
        spawn_d.terminal = None;
        spawn_d.pending_timeout_op = Some(TimedOutOp::Spawn);
        assert_eq!(
            Reconciler.reconcile_timeout(&spawn_d, TimedOutOp::Spawn, TimeoutInspection::Vanished),
            ReconcileAction::RetryAfterInspect {
                run_id: spawn_d.run_id,
                op: TimedOutOp::Spawn,
            }
        );
    }
}
