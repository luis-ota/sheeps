//! Route admission: rotation, hard pins, and active-route idempotency.

use super::*;

#[test]
fn exhausted_account_rotates_to_the_other_ready_account() {
    let fixture = Fixture::new("rotation");
    let mut store = fixture.open();
    let a = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    let _b = create_account(&mut store, "b", vec!["account:b".to_owned()]);
    observe(&mut store, &a, 100.0, Some(20_000), "account:a");

    let outcome = admit(&mut store, request("run-1", &a.pool_id), 5_000);
    match outcome {
        AdmitOutcome::Selected {
            account_id,
            fencing_token,
            ..
        } => {
            assert_eq!(account_id, "b");
            assert_eq!(fencing_token, 1);
        }
        other => panic!("unexpected outcome: {other:?}"),
    }
    let audit = store.routing_audit(Some("b"), None, 20).unwrap();
    assert!(audit.iter().any(|event| event.kind == "route_selected"));
    let outbox_count: i64 = store
        .connection()
        .query_row(
            "SELECT count(*) FROM outbox WHERE kind IN ('account_route_selected', 'account_capacity_due')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        outbox_count, 0,
        "wait tickets are the only account scheduler"
    );
}

#[test]
fn conflicting_hard_pin_blocks_an_opaque_in_progress_turn() {
    let fixture = Fixture::new("pin-conflict");
    let mut store = fixture.open();
    let a = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    let _b = create_account(&mut store, "b", vec!["account:b".to_owned()]);
    let mut pinned = request("run-1", &a.pool_id);
    pinned.continuity_mode = ContinuityMode::OpaqueCli;
    pinned.current_account_id = Some("a".to_owned());
    pinned.required_account_id = Some("b".to_owned());
    assert!(matches!(
        admit(&mut store, pinned, 5_000),
        AdmitOutcome::Blocked {
            reason: sheeps_core::accounts::WaitReason::BlockedResume
        }
    ));
}

#[test]
fn active_route_is_idempotent_and_its_policy_is_frozen() {
    let fixture = Fixture::new("idempotent");
    let mut store = fixture.open();
    let account = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    let AdmitOutcome::Selected { route_id, .. } =
        admit(&mut store, request("run-1", &account.pool_id), 5_000)
    else {
        panic!("expected selected outcome");
    };
    let AdmitOutcome::Selected {
        route_id: repeated_route,
        ..
    } = admit(&mut store, request("run-1", &account.pool_id), 5_001)
    else {
        panic!("expected idempotent selected outcome");
    };
    assert_eq!(route_id, repeated_route);

    let mut changed = request("run-1", &account.pool_id);
    changed.workspace = "/other".to_owned();
    assert!(matches!(
        store.admit_route(AdmitRoute {
            request: changed,
            owner: "uid:test".to_owned(),
            reserved_tokens: 123,
            reserved_spend_micros: 456,
            lease_ttl_ms: 60_000,
            now_ms: 5_002,
        }),
        Err(StoreError::Conflict(_))
    ));
}
