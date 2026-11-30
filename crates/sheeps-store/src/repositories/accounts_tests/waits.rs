//! Durable wait tickets: queue order, pause/resume/cancel, and wake backoff.

use super::*;
use crate::{ChangeWaitState, ClaimTicketProbes, RescheduleWaitAfterProbeFailure};
use sheeps_core::accounts::WaitState;

#[test]
fn all_exhausted_wait_uses_earliest_fully_eligible_account() {
    let fixture = Fixture::new("wait");
    let mut store = fixture.open();
    let a = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    let b = create_account(&mut store, "b", vec!["account:b".to_owned()]);
    observe(&mut store, &a, 100.0, Some(20_000), "account:a");
    observe(&mut store, &b, 100.0, Some(15_000), "account:b");

    let outcome = admit(&mut store, request("run-1", &a.pool_id), 5_000);
    let AdmitOutcome::Waiting {
        ticket_id,
        wake_at_ms,
        reason,
        ..
    } = outcome
    else {
        panic!("expected waiting outcome");
    };
    assert_eq!(reason, sheeps_core::accounts::WaitReason::Capacity);
    assert_eq!(wake_at_ms, Some(15_000));
    let ticket = store.wait_ticket(&ticket_id).unwrap();
    assert_eq!(ticket.reserved_tokens, 123);
    assert_eq!(ticket.reserved_spend_micros, 456);
    assert_eq!(ticket.owner, "uid:test");
    assert!(store.due_wait_tickets(14_999, 10).unwrap().is_empty());
    assert_eq!(store.due_wait_tickets(15_000, 10).unwrap().len(), 1);
    let outbox_count: i64 = store
        .connection()
        .query_row(
            "SELECT count(*) FROM outbox WHERE kind = 'account_capacity_due'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(outbox_count, 0);
}

#[test]
fn pause_and_cancel_win_over_a_due_wake() {
    let fixture = Fixture::new("pause");
    let mut store = fixture.open();
    let a = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    observe(&mut store, &a, 100.0, Some(10_000), "account:a");
    let AdmitOutcome::Waiting { ticket_id, .. } =
        admit(&mut store, request("run-1", &a.pool_id), 5_000)
    else {
        panic!("expected waiting outcome");
    };
    let generation = store.wait_ticket(&ticket_id).unwrap().generation;
    store
        .change_wait_state(ChangeWaitState {
            ticket_id: ticket_id.clone(),
            expected_generation: generation,
            state: WaitState::Paused,
            actor: "uid:test".to_owned(),
            now_ms: 9_000,
        })
        .unwrap();
    assert!(
        store
            .claim_ticket_probes(ClaimTicketProbes {
                ticket_id: ticket_id.clone(),
                expected_generation: generation + 1,
                owner: "uid:test".to_owned(),
                now_ms: 10_000,
                lease_ttl_ms: 1_000,
            })
            .unwrap()
            .is_empty()
    );
    let outcome = admit(&mut store, request("run-1", &a.pool_id), 10_000);
    assert!(matches!(outcome, AdmitOutcome::Waiting { .. }));
    let active: i64 = store
        .connection()
        .query_row(
            "SELECT count(*) FROM account_lease WHERE released_at_ms IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(active, 0);
}

#[test]
fn wait_ticket_survives_restart_and_keeps_queue_order() {
    let fixture = Fixture::new("restart");
    let pool_id;
    let first_ticket;
    let second_ticket;
    {
        let mut store = fixture.open();
        let a = create_account(&mut store, "a", vec!["account:a".to_owned()]);
        observe(&mut store, &a, 100.0, Some(50_000), "account:a");
        pool_id = a.pool_id.clone();
        let AdmitOutcome::Waiting { ticket_id, .. } =
            admit(&mut store, request("run-1", &pool_id), 5_000)
        else {
            panic!("expected waiting outcome");
        };
        first_ticket = ticket_id;
        let AdmitOutcome::Waiting { ticket_id, .. } =
            admit(&mut store, request("run-2", &pool_id), 5_100)
        else {
            panic!("expected waiting outcome");
        };
        second_ticket = ticket_id;
    }
    let store = fixture.open();
    let due = store.due_wait_tickets(50_000, 10).unwrap();
    assert_eq!(due.len(), 2);
    assert_eq!(due[0].ticket_id, first_ticket);
    assert_eq!(due[1].ticket_id, second_ticket);
    assert_eq!(due[0].request.model, "gpt-test");
    assert_eq!(due[0].reserved_tokens, 123);
}

#[test]
fn repeated_past_reset_uses_sparse_backoff_instead_of_busy_looping() {
    let fixture = Fixture::new("backoff");
    let mut store = fixture.open();
    let account = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    observe(&mut store, &account, 100.0, Some(5_000), "account:a");
    let AdmitOutcome::Waiting {
        ticket_id,
        wake_at_ms,
        ..
    } = admit(&mut store, request("run-1", &account.pool_id), 5_000)
    else {
        panic!("expected waiting outcome");
    };
    assert_eq!(wake_at_ms, Some(5_000));
    let current = store.account("a").unwrap();
    observe(&mut store, &current, 100.0, Some(5_000), "account:a");
    let AdmitOutcome::Waiting {
        wake_at_ms,
        probe_count,
        ..
    } = admit(&mut store, request("run-1", &account.pool_id), 5_001)
    else {
        panic!("expected waiting outcome");
    };
    assert_eq!(probe_count, 1);
    assert_eq!(wake_at_ms, Some(905_001));
    assert_eq!(store.wait_ticket(&ticket_id).unwrap().probe_count, 1);
}

#[test]
fn resume_reschedules_and_probe_failure_persists_backoff() {
    let fixture = Fixture::new("resume-backoff");
    let mut store = fixture.open();
    let account = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    observe(&mut store, &account, 100.0, Some(50_000), "account:a");
    let AdmitOutcome::Waiting { ticket_id, .. } =
        admit(&mut store, request("run-1", &account.pool_id), 5_000)
    else {
        panic!("expected waiting outcome");
    };
    let generation = store.wait_ticket(&ticket_id).unwrap().generation;
    store
        .change_wait_state(ChangeWaitState {
            ticket_id: ticket_id.clone(),
            expected_generation: generation,
            state: WaitState::Paused,
            actor: "uid:test".to_owned(),
            now_ms: 6_000,
        })
        .unwrap();
    let paused = store.wait_ticket(&ticket_id).unwrap();
    let resumed = store
        .change_wait_state(ChangeWaitState {
            ticket_id: ticket_id.clone(),
            expected_generation: paused.generation,
            state: WaitState::Waiting,
            actor: "uid:test".to_owned(),
            now_ms: 7_000,
        })
        .unwrap();
    assert_eq!(resumed.wake_at_ms, Some(7_000));
    assert_eq!(store.due_wait_tickets(7_000, 10).unwrap().len(), 1);
    assert!(
        store
            .reschedule_wait_after_probe_failure(RescheduleWaitAfterProbeFailure {
                ticket_id: ticket_id.clone(),
                expected_generation: resumed.generation,
                error_code: "timeout".to_owned(),
                now_ms: 8_000,
            })
            .unwrap()
    );
    let backed_off = store.wait_ticket(&ticket_id).unwrap();
    assert_eq!(backed_off.probe_count, 1);
    assert_eq!(backed_off.wake_at_ms, Some(908_000));
    assert!(store.due_wait_tickets(8_000, 10).unwrap().is_empty());
}

#[test]
fn authentication_repair_wakes_a_ticket_without_a_quota_timer() {
    let fixture = Fixture::new("auth-wake");
    let mut store = fixture.open();
    let account = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    let enrollment = store.begin_login("a", "uid:test", 5_000).unwrap();
    assert!(
        store
            .fail_login("a", enrollment.expected_generation, "uid:test", 6_000)
            .unwrap()
    );
    let AdmitOutcome::Waiting {
        ticket_id,
        reason,
        wake_at_ms,
        ..
    } = admit(&mut store, request("run-1", &account.pool_id), 7_000)
    else {
        panic!("expected waiting outcome");
    };
    assert_eq!(reason, sheeps_core::accounts::WaitReason::Authentication);
    assert_eq!(wake_at_ms, None);
    complete_login(&mut store, "a", None);
    assert_eq!(
        store.wait_ticket(&ticket_id).unwrap().wake_at_ms,
        Some(3_000)
    );
}

#[test]
fn wait_auto_continue_once_is_generation_fenced_and_audited() {
    let fixture = Fixture::new("wait-auto-continue");
    let mut store = fixture.open();
    let account = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    observe(&mut store, &account, 100.0, Some(50_000), "account:a");
    let AdmitOutcome::Waiting { ticket_id, .. } =
        admit(&mut store, request("run-1", &account.pool_id), 5_000)
    else {
        panic!("expected waiting outcome");
    };
    let initial = store.wait_ticket(&ticket_id).unwrap();
    assert!(!initial.auto_continue_once);

    let armed = store
        .set_wait_auto_continue(crate::account_model::SetWaitAutoContinue {
            ticket_id: ticket_id.clone(),
            expected_generation: initial.generation,
            auto_continue_once: true,
            actor: "uid:test".to_owned(),
            now_ms: 6_000,
        })
        .unwrap();
    assert!(armed.auto_continue_once);
    assert_eq!(armed.generation, initial.generation + 1);

    let stale = store.set_wait_auto_continue(crate::account_model::SetWaitAutoContinue {
        ticket_id: ticket_id.clone(),
        expected_generation: initial.generation,
        auto_continue_once: false,
        actor: "uid:test".to_owned(),
        now_ms: 7_000,
    });
    assert!(matches!(stale, Err(crate::StoreError::Conflict(_))));

    let cleared = store
        .set_wait_auto_continue(crate::account_model::SetWaitAutoContinue {
            ticket_id: ticket_id.clone(),
            expected_generation: armed.generation,
            auto_continue_once: false,
            actor: "uid:test".to_owned(),
            now_ms: 8_000,
        })
        .unwrap();
    assert!(!cleared.auto_continue_once);

    let reader = crate::ReaderStore::open(&fixture.path).unwrap();
    let events = reader
        .routing_audit(None, Some(&account.pool_id), 20)
        .unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.kind == "wait_auto_continue_changed")
    );
}
