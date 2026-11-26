//! Lease fencing: owner-checked release and explicit fenced reconciliation.

use super::*;
use crate::{HeartbeatAccountLease, ReconcileAccountLease, ReleaseAccountLease};
use sheeps_core::accounts::{LeaseReconciliationAction, LeaseStatus, ReconciliationState};

#[test]
fn lease_release_requires_owner_and_fencing_token() {
    let fixture = Fixture::new("lease");
    let mut store = fixture.open();
    let a = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    let AdmitOutcome::Selected {
        lease_id,
        fencing_token,
        ..
    } = admit(&mut store, request("run-1", &a.pool_id), 5_000)
    else {
        panic!("expected selected outcome");
    };
    assert!(matches!(
        store.release_account_lease(ReleaseAccountLease {
            lease_id: lease_id.clone(),
            owner: "uid:other".to_owned(),
            expected_fencing_token: fencing_token,
            released_at_ms: 6_000,
        }),
        Err(StoreError::Conflict(_))
    ));
    store
        .release_account_lease(ReleaseAccountLease {
            lease_id,
            owner: "uid:test".to_owned(),
            expected_fencing_token: fencing_token,
            released_at_ms: 6_000,
        })
        .unwrap();
    assert_eq!(store.account("a").unwrap().active_leases, 0);
}

#[test]
fn expired_lease_requires_fenced_reconciliation_before_capacity_is_reused() {
    let fixture = Fixture::new("lease-reconcile");
    let mut store = fixture.open();
    let account = create_account(&mut store, "a", vec!["account:a".to_owned()]);
    let AdmitOutcome::Selected {
        lease_id,
        fencing_token,
        ..
    } = admit(&mut store, request("run-1", &account.pool_id), 5_000)
    else {
        panic!("expected selected outcome");
    };
    let heartbeat = store
        .heartbeat_account_lease(HeartbeatAccountLease {
            lease_id: lease_id.clone(),
            owner: "uid:test".to_owned(),
            expected_fencing_token: fencing_token,
            lease_ttl_ms: 120_000,
            now_ms: 6_000,
        })
        .unwrap();
    assert_eq!(heartbeat.expires_at_ms, 126_000);
    assert!(matches!(
        store.heartbeat_account_lease(HeartbeatAccountLease {
            lease_id: lease_id.clone(),
            owner: "uid:test".to_owned(),
            expected_fencing_token: fencing_token + 1,
            lease_ttl_ms: 120_000,
            now_ms: 6_001,
        }),
        Err(StoreError::Conflict(_))
    ));
    assert_eq!(
        store.account_lease(&lease_id, 126_001).unwrap().status,
        LeaseStatus::Expired
    );
    assert_eq!(store.account("a").unwrap().active_leases, 1);
    assert!(matches!(
        store.admit_route(AdmitRoute {
            request: request("run-1", &account.pool_id),
            owner: "uid:test".to_owned(),
            reserved_tokens: 123,
            reserved_spend_micros: 456,
            lease_ttl_ms: 60_000,
            now_ms: 126_001,
        }),
        Err(StoreError::Conflict(_))
    ));
    let reconciled = store
        .reconcile_account_lease(ReconcileAccountLease {
            lease_id: lease_id.clone(),
            owner: "uid:test".to_owned(),
            expected_fencing_token: fencing_token,
            action: LeaseReconciliationAction::Abandon,
            reason: "executor stopped after crash".to_owned(),
            now_ms: 126_002,
        })
        .unwrap();
    assert_eq!(reconciled.status, LeaseStatus::Reconciled);
    assert_eq!(
        reconciled.reconciliation_state,
        ReconciliationState::Reconciled
    );
    assert_eq!(store.account("a").unwrap().active_leases, 0);
    let route_state: String = store
        .connection()
        .query_row(
            "SELECT reconciliation_state FROM route_selection WHERE lease_id = ?1",
            [&lease_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(route_state, "reconciled");
    assert!(matches!(
        admit(&mut store, request("run-1", &account.pool_id), 126_003),
        AdmitOutcome::Selected {
            fencing_token: 2,
            ..
        }
    ));
}
