//! Pure reducer of the observed cache.

use std::collections::BTreeMap;

use crate::error::HerdrError;
use crate::events::{EventEnvelope, HerdrEvent, TerminalLoss, apply_loss};
use crate::model::{EventFilter, TerminalRecord, TerminalRef};

/// Result of applying an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyOutcome {
    /// The cache changed.
    Changed,
    /// The event is valid but does not change the filtered view.
    Unchanged,
    /// Unknown event was ignored in a forward-compatible way.
    IgnoredUnknown,
}

/// Observed cache, rebuildable from snapshots.
#[derive(Debug, Clone)]
pub struct ObservedCache {
    core_id: String,
    filter: EventFilter,
    epoch: u64,
    seq: Option<u64>,
    terminals: BTreeMap<TerminalRef, TerminalRecord>,
    reconciliation_required: bool,
    reconciliation_reason: Option<String>,
}

impl ObservedCache {
    /// Creates an empty cache for a Core and filter.
    pub fn new(core_id: impl Into<String>, filter: EventFilter) -> Self {
        Self {
            core_id: core_id.into(),
            filter,
            epoch: 0,
            seq: None,
            terminals: BTreeMap::new(),
            reconciliation_required: false,
            reconciliation_reason: None,
        }
    }

    /// Current subscription epoch.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Last applied sequence.
    pub fn seq(&self) -> Option<u64> {
        self.seq
    }

    /// Whether the cache is degraded and requires a new snapshot.
    pub fn reconciliation_required(&self) -> bool {
        self.reconciliation_required
    }

    /// Reason for the degradation.
    pub fn reconciliation_reason(&self) -> Option<&str> {
        self.reconciliation_reason.as_deref()
    }

    /// Current terminals in the filtered view.
    pub fn terminals(&self) -> impl Iterator<Item = &TerminalRecord> {
        self.terminals.values()
    }

    /// Finds a terminal by its durable reference.
    pub fn get(&self, terminal: &TerminalRef) -> Option<&TerminalRecord> {
        self.terminals.get(terminal)
    }

    /// Atomically replaces the view with an authoritative snapshot.
    pub fn replace_snapshot(
        &mut self,
        epoch: u64,
        seq: u64,
        records: Vec<TerminalRecord>,
    ) -> Result<(), HerdrError> {
        if epoch < self.epoch {
            return Err(HerdrError::ReconcileRequired(
                "snapshot with a regressing epoch".into(),
            ));
        }
        let mut terminals = BTreeMap::new();
        for record in records {
            if record.terminal.core_id != self.core_id {
                return Err(HerdrError::ReconcileRequired(
                    "snapshot contains a terminal from another core".into(),
                ));
            }
            if self.matches_filter(&record) {
                terminals.insert(record.terminal.clone(), record);
            }
        }
        self.epoch = epoch;
        self.seq = Some(seq);
        self.terminals = terminals;
        self.reconciliation_required = false;
        self.reconciliation_reason = None;
        Ok(())
    }

    /// Applies a sequenced event without filling gaps by assumption.
    pub fn apply(&mut self, envelope: EventEnvelope) -> Result<ApplyOutcome, HerdrError> {
        if self.reconciliation_required {
            return Err(HerdrError::ReconcileRequired(
                self.reconciliation_reason
                    .clone()
                    .unwrap_or_else(|| "degraded cache".into()),
            ));
        }
        let current = self.seq.ok_or_else(|| {
            HerdrError::ReconcileRequired("event received before the initial snapshot".into())
        })?;
        if envelope.seq <= current {
            self.degrade(format!(
                "regressing or duplicate sequence: {envelope_seq} <= {current}",
                envelope_seq = envelope.seq
            ));
            return Err(HerdrError::ReconcileRequired(
                self.reconciliation_reason.clone().unwrap_or_default(),
            ));
        }
        if envelope.seq != current + 1 {
            self.degrade(format!(
                "sequence gap: expected {}, received {}",
                current + 1,
                envelope.seq
            ));
            return Err(HerdrError::ReconcileRequired(
                self.reconciliation_reason.clone().unwrap_or_default(),
            ));
        }

        let outcome = self.apply_checked(envelope)?;
        self.seq = Some(self.seq.expect("seq validated above") + 1);
        Ok(outcome)
    }

    fn apply_checked(&mut self, envelope: EventEnvelope) -> Result<ApplyOutcome, HerdrError> {
        match envelope.event {
            HerdrEvent::Created(record) | HerdrEvent::Restarted(record) => {
                self.ensure_record_identity(&envelope.terminal, &record)?;
                if self.matches_filter(&record) {
                    self.terminals.insert(record.terminal.clone(), record);
                    Ok(ApplyOutcome::Changed)
                } else {
                    self.terminals.remove(&record.terminal);
                    Ok(ApplyOutcome::Unchanged)
                }
            }
            HerdrEvent::Lost(loss) => {
                let terminal = Self::require_terminal(&envelope.terminal)?;
                let record = self.terminals.get_mut(terminal).ok_or_else(|| {
                    HerdrError::ReconcileRequired("lost for a terminal outside the cache".into())
                })?;
                apply_loss(record, loss, false);
                Ok(ApplyOutcome::Changed)
            }
            HerdrEvent::Keep { keep } => {
                let terminal = Self::require_terminal(&envelope.terminal)?;
                let record = self.terminals.get_mut(terminal).ok_or_else(|| {
                    HerdrError::ReconcileRequired("keep for a terminal outside the cache".into())
                })?;
                record.keep = keep;
                Ok(ApplyOutcome::Changed)
            }
            HerdrEvent::Finished(finish) => {
                let terminal = Self::require_terminal(&envelope.terminal)?;
                let record = self.terminals.get_mut(terminal).ok_or_else(|| {
                    HerdrError::ReconcileRequired(
                        "finished for a terminal outside the cache".into(),
                    )
                })?;
                apply_loss(record, TerminalLoss::from(finish), true);
                Ok(ApplyOutcome::Changed)
            }
            HerdrEvent::Removed => {
                if let Some(terminal) = &envelope.terminal {
                    self.terminals.remove(terminal);
                }
                Ok(ApplyOutcome::Changed)
            }
            HerdrEvent::Status {
                status,
                records,
                reported,
            } => {
                let terminal = Self::require_terminal(&envelope.terminal)?;
                let record = self.terminals.get_mut(terminal).ok_or_else(|| {
                    HerdrError::ReconcileRequired("status for a terminal outside the cache".into())
                })?;
                record.status = status;
                record.records = records;
                record.reported = reported;
                Ok(ApplyOutcome::Changed)
            }
            HerdrEvent::Turn { turn, .. } => {
                let terminal = Self::require_terminal(&envelope.terminal)?;
                let record = self.terminals.get_mut(terminal).ok_or_else(|| {
                    HerdrError::ReconcileRequired("turn for a terminal outside the cache".into())
                })?;
                record.turn = turn;
                Ok(ApplyOutcome::Changed)
            }
            HerdrEvent::Title { title } => {
                let terminal = Self::require_terminal(&envelope.terminal)?;
                let record = self.terminals.get_mut(terminal).ok_or_else(|| {
                    HerdrError::ReconcileRequired("title for a terminal outside the cache".into())
                })?;
                record.title = title;
                Ok(ApplyOutcome::Changed)
            }
            HerdrEvent::Labels { labels, record } => {
                let terminal = Self::require_terminal(&envelope.terminal)?.clone();
                if let Some(record) = record {
                    self.ensure_record_identity(&envelope.terminal, &record)?;
                    if self.matches_filter(&record) {
                        self.terminals.insert(record.terminal.clone(), record);
                        return Ok(ApplyOutcome::Changed);
                    }
                }
                let updated = self.terminals.get_mut(&terminal).is_some_and(|existing| {
                    existing.labels = labels;
                    true
                });
                if updated {
                    let keep = self
                        .terminals
                        .get(&terminal)
                        .is_some_and(|existing| self.matches_filter(existing));
                    if !keep {
                        self.terminals.remove(&terminal);
                    }
                    Ok(ApplyOutcome::Changed)
                } else {
                    Ok(ApplyOutcome::Unchanged)
                }
            }
            HerdrEvent::Size { cols, rows } => {
                let terminal = Self::require_terminal(&envelope.terminal)?;
                let record = self.terminals.get_mut(terminal).ok_or_else(|| {
                    HerdrError::ReconcileRequired("size for a terminal outside the cache".into())
                })?;
                record.cols = cols;
                record.rows = rows;
                Ok(ApplyOutcome::Changed)
            }
            HerdrEvent::Foreground { foreground } => {
                let terminal = Self::require_terminal(&envelope.terminal)?;
                let record = self.terminals.get_mut(terminal).ok_or_else(|| {
                    HerdrError::ReconcileRequired(
                        "foreground for a terminal outside the cache".into(),
                    )
                })?;
                record.foreground = foreground;
                Ok(ApplyOutcome::Changed)
            }
            HerdrEvent::Doc => Ok(ApplyOutcome::Unchanged),
            HerdrEvent::Unknown { .. } => Ok(ApplyOutcome::IgnoredUnknown),
        }
    }

    fn matches_filter(&self, record: &TerminalRecord) -> bool {
        if !record.matches_labels(&self.filter.labels) {
            return false;
        }
        if let Some(terminal) = &self.filter.terminal {
            if &record.terminal != terminal {
                return false;
            }
        }
        if let Some(parent) = &self.filter.children_of {
            if record.parent.as_ref() != Some(parent) {
                return false;
            }
        }
        true
    }

    fn require_terminal(terminal: &Option<TerminalRef>) -> Result<&TerminalRef, HerdrError> {
        terminal
            .as_ref()
            .ok_or_else(|| HerdrError::ReconcileRequired("event without terminal".into()))
    }

    fn ensure_record_identity(
        &self,
        envelope_terminal: &Option<TerminalRef>,
        record: &TerminalRecord,
    ) -> Result<(), HerdrError> {
        if envelope_terminal.as_ref() != Some(&record.terminal) {
            return Err(HerdrError::ReconcileRequired(
                "record identity differs from the envelope".into(),
            ));
        }
        Ok(())
    }

    fn degrade(&mut self, reason: String) {
        self.reconciliation_required = true;
        self.reconciliation_reason = Some(reason);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{TerminalFinish, TerminalLoss};
    use crate::model::{
        ForegroundProcess, HERD_LABEL, ProgramStatus, SHEEPS_MARKER, TerminalState, TerminalStatus,
    };

    fn labels() -> BTreeMap<String, String> {
        BTreeMap::from([
            (SHEEPS_MARKER.into(), "true".into()),
            (HERD_LABEL.into(), "herd".into()),
        ])
    }

    fn record(id: &str) -> TerminalRecord {
        TerminalRecord {
            terminal: TerminalRef::local("core", id),
            state: TerminalState::Live,
            state_word: "live".into(),
            status: None,
            records: BTreeMap::new(),
            reported: false,
            turn: 0,
            parent: None,
            labels: labels(),
            name: None,
            title: "initial".into(),
            reason: None,
            exit_code: None,
            signal: None,
            pid: Some(10),
            foreground: None,
            keep: false,
            cols: 120,
            rows: 40,
            created_ms: 1,
            finished_ms: None,
            status_ms: None,
            screen: "exact".into(),
            argv: vec!["agent".into()],
            cwd: "/tmp".into(),
        }
    }

    fn cache_with_record() -> (ObservedCache, TerminalRef, u64) {
        let filter = EventFilter::sheeps("herd");
        let mut cache = ObservedCache::new("core", filter);
        let terminal = TerminalRef::local("core", "t1");
        cache.replace_snapshot(1, 10, vec![record("t1")]).unwrap();
        (cache, terminal, 10)
    }

    fn apply(cache: &mut ObservedCache, seq: u64, terminal: &TerminalRef, event: HerdrEvent) {
        cache
            .apply(EventEnvelope {
                seq,
                terminal: Some(terminal.clone()),
                event,
            })
            .unwrap();
    }

    #[test]
    fn created_restarted_finished_e_removed() {
        let filter = EventFilter::sheeps("herd");
        let mut cache = ObservedCache::new("core", filter);
        cache.replace_snapshot(1, 0, vec![]).unwrap();
        let terminal = TerminalRef::local("core", "t1");
        apply(&mut cache, 1, &terminal, HerdrEvent::Created(record("t1")));
        assert_eq!(cache.get(&terminal).unwrap().state, TerminalState::Live);
        apply(
            &mut cache,
            2,
            &terminal,
            HerdrEvent::Restarted(record("t1")),
        );
        apply(
            &mut cache,
            3,
            &terminal,
            HerdrEvent::Finished(TerminalFinish {
                reason: "exited".into(),
                exit_code: Some(0),
                signal: None,
                finished_ms: 20,
            }),
        );
        let finished = cache.get(&terminal).unwrap();
        assert_eq!(finished.state, TerminalState::Finished);
        assert_eq!(finished.exit_code, Some(0));
        assert!(finished.status.is_none());
        apply(&mut cache, 4, &terminal, HerdrEvent::Removed);
        assert!(cache.get(&terminal).is_none());
    }

    #[test]
    fn lost_keeps_alive_clears_pid_and_does_not_invent_status() {
        let (mut cache, terminal, seq) = cache_with_record();
        apply(
            &mut cache,
            seq + 1,
            &terminal,
            HerdrEvent::Lost(TerminalLoss {
                reason: "holder_lost".into(),
                exit_code: None,
                signal: Some(9),
                finished_ms: None,
            }),
        );
        let record = cache.get(&terminal).unwrap();
        assert_eq!(record.state, TerminalState::Live);
        assert_eq!(record.reason.as_deref(), Some("holder_lost"));
        assert!(record.pid.is_none());
        assert!(record.status.is_none());
    }

    #[test]
    fn status_turn_title_size_foreground_e_keep() {
        let (mut cache, terminal, seq) = cache_with_record();
        let status = ProgramStatus {
            state: TerminalStatus::Working,
            word: "working".into(),
            kind: None,
            msg: None,
            app: None,
            progress: Some(50),
            title: None,
        };
        apply(
            &mut cache,
            seq + 1,
            &terminal,
            HerdrEvent::Status {
                status: Some(status.clone()),
                records: BTreeMap::from([("child".into(), status)]),
                reported: true,
            },
        );
        apply(
            &mut cache,
            seq + 2,
            &terminal,
            HerdrEvent::Turn {
                turn: 2,
                state: "done".into(),
            },
        );
        apply(
            &mut cache,
            seq + 3,
            &terminal,
            HerdrEvent::Title {
                title: "new".into(),
            },
        );
        apply(
            &mut cache,
            seq + 4,
            &terminal,
            HerdrEvent::Size { cols: 80, rows: 24 },
        );
        apply(
            &mut cache,
            seq + 5,
            &terminal,
            HerdrEvent::Foreground {
                foreground: Some(ForegroundProcess {
                    pid: 11,
                    name: "agent".into(),
                    argv: vec!["agent".into()],
                    cwd: "/tmp".into(),
                }),
            },
        );
        apply(
            &mut cache,
            seq + 6,
            &terminal,
            HerdrEvent::Keep { keep: true },
        );
        let record = cache.get(&terminal).unwrap();
        assert_eq!(record.turn, 2);
        assert_eq!(record.title, "new");
        assert_eq!((record.cols, record.rows), (80, 24));
        assert!(record.reported);
        assert!(record.keep);
        assert_eq!(record.foreground.as_ref().unwrap().pid, 11);
    }

    #[test]
    fn labels_replace_map_and_leave_filter() {
        let (mut cache, terminal, seq) = cache_with_record();
        apply(
            &mut cache,
            seq + 1,
            &terminal,
            HerdrEvent::Labels {
                labels: BTreeMap::from([(SHEEPS_MARKER.into(), "true".into())]),
                record: None,
            },
        );
        assert!(cache.get(&terminal).is_none());
    }

    #[test]
    fn labels_with_record_enter_filter() {
        let filter = EventFilter::sheeps("herd");
        let mut cache = ObservedCache::new("core", filter);
        cache.replace_snapshot(1, 0, vec![]).unwrap();
        let terminal = TerminalRef::local("core", "t2");
        let new_record = record("t2");
        apply(
            &mut cache,
            1,
            &terminal,
            HerdrEvent::Labels {
                labels: labels(),
                record: Some(new_record),
            },
        );
        assert!(cache.get(&terminal).is_some());
    }

    #[test]
    fn missed_substitui_snapshot_e_ignora_seq_antiga() {
        let (mut cache, terminal, _) = cache_with_record();
        cache.replace_snapshot(2, 50, vec![]).unwrap();
        assert!(cache.get(&terminal).is_none());
        assert!(matches!(
            cache.apply(EventEnvelope {
                seq: 49,
                terminal: Some(terminal),
                event: HerdrEvent::Removed,
            }),
            Err(HerdrError::ReconcileRequired(_))
        ));
        assert!(cache.reconciliation_required());
    }

    #[test]
    fn unknown_and_doc_events_are_tolerated_and_gaps_detected() {
        let (mut cache, terminal, seq) = cache_with_record();
        apply(
            &mut cache,
            seq + 1,
            &terminal,
            HerdrEvent::Unknown {
                event_type: "future".into(),
            },
        );
        apply(&mut cache, seq + 2, &terminal, HerdrEvent::Doc);
        assert_eq!(cache.seq(), Some(seq + 2));
        assert!(matches!(
            cache.apply(EventEnvelope {
                seq: seq + 4,
                terminal: Some(terminal),
                event: HerdrEvent::Removed,
            }),
            Err(HerdrError::ReconcileRequired(message)) if message.contains("gap")
        ));
    }

    #[test]
    fn snapshot_rejects_another_core_without_mutating() {
        let (mut cache, terminal, _) = cache_with_record();
        let mut wrong = record("t2");
        wrong.terminal.core_id = "other".into();
        assert!(matches!(
            cache.replace_snapshot(2, 20, vec![wrong]),
            Err(HerdrError::ReconcileRequired(_))
        ));
        assert!(cache.get(&terminal).is_some());
        assert_eq!(cache.seq(), Some(10));
    }
}
