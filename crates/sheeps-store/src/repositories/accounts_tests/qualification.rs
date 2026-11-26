//! Store-level qualification with two simulated Codex identities.
//!
//! No real credentials or provider payloads are involved. Each identity is a
//! separate enrollment with its own subject fingerprint, so the router must
//! count them as independent capacity, rotate away from exhaustion, and honour
//! a hard pin without falling through to the other identity. Real two-identity
//! login remains an open qualification item; see the implementation note.

use super::*;
use sheeps_core::accounts::WaitReason;

const SIMULATED_SUBJECT_A: &str = "simulated-subject-a";
const SIMULATED_SUBJECT_B: &str = "simulated-subject-b";

/// Enrolls two independent simulated identities in one pool.
fn two_simulated_identities(store: &mut Store) -> AccountRecord {
    create_account(store, "a", vec!["account:a".to_owned()]);
    create_account(store, "b", vec!["account:b".to_owned()]);
    complete_login(store, "a", Some(SIMULATED_SUBJECT_A.to_owned()));
    complete_login(store, "b", Some(SIMULATED_SUBJECT_B.to_owned()));
    for id in ["a", "b"] {
        assert_ne!(
            store.account(id).unwrap().distinct_subject_status,
            DistinctSubjectStatus::SuspectedDuplicate,
            "simulated identities must not be counted as one subject"
        );
    }
    store.account("a").unwrap()
}

#[test]
fn simulated_identities_rotate_away_from_an_exhausted_identity() {
    let fixture = Fixture::new("qualification-rotation");
    let mut store = fixture.open();
    let a = two_simulated_identities(&mut store);
    observe(&mut store, &a, 100.0, Some(20_000), "account:a");

    match admit(&mut store, request("run-1", &a.pool_id), 5_000) {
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
    assert_eq!(store.account("a").unwrap().active_leases, 0);
    assert_eq!(store.account("b").unwrap().active_leases, 1);
}

#[test]
fn hard_pin_to_one_simulated_identity_never_falls_through_to_the_other() {
    let fixture = Fixture::new("qualification-pin");
    let mut store = fixture.open();
    let a = two_simulated_identities(&mut store);
    observe(&mut store, &a, 100.0, Some(20_000), "account:a");

    let mut pinned_to_b = request("run-1", &a.pool_id);
    pinned_to_b.required_account_id = Some("b".to_owned());
    assert!(matches!(
        admit(&mut store, pinned_to_b, 5_000),
        AdmitOutcome::Selected { account_id, .. } if account_id == "b"
    ));

    let mut pinned_to_a = request("run-2", &a.pool_id);
    pinned_to_a.required_account_id = Some("a".to_owned());
    match admit(&mut store, pinned_to_a, 5_001) {
        AdmitOutcome::Waiting {
            reason,
            candidate_accounts,
            ..
        } => {
            assert_eq!(reason, WaitReason::RequiredAccount);
            assert_eq!(candidate_accounts, vec!["a".to_owned()]);
        }
        other => panic!("unexpected outcome: {other:?}"),
    }
    assert_eq!(store.account("a").unwrap().active_leases, 0);
    assert_eq!(
        store.account("b").unwrap().active_leases,
        1,
        "a pin to the exhausted identity must not consume the other identity"
    );
}
