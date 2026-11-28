use super::*;

use sheeps_core::ids::{BotId, RunId};

fn identity() -> AccountingIdentity {
    AccountingIdentity {
        workspace_id: "workspace-a".into(),
        bot_id: BotId::from_ulid(ulid::Ulid::from(1_u128)),
        run_id: RunId::from_ulid(ulid::Ulid::from(2_u128)),
    }
}

fn fixture() -> (tempfile::TempDir, Arc<Mutex<Store>>, StoreAccounting) {
    let directory = tempfile::tempdir().unwrap();
    // Store::open applies the registered migrations, including 0013.
    let store = Store::open(directory.path().join("herd.sqlite3")).unwrap();
    let owner = Arc::new(Mutex::new(store));
    let adapter = StoreAccounting::new(owner.clone()).unwrap();
    (directory, owner, adapter)
}

fn reservation_request(id: &str, amount: u64) -> BudgetReservation {
    BudgetReservation {
        identity: identity(),
        operation_id: id.into(),
        scope: BudgetScope::Search,
        utc_day: 10,
        amount_micros: amount,
        run_limit_micros: 100,
        daily_limit_micros: 150,
    }
}

fn debit_request(id: &str) -> QuotaDebit {
    QuotaDebit {
        identity: identity(),
        operation_id: id.into(),
        occurred_at_ms: 100,
        dimensions: vec![
            QuotaDimension {
                counter: "a_run_requests".into(),
                scope: QuotaScope::Run,
                window_start_ms: 0,
                amount: 1,
                limit: 10,
            },
            QuotaDimension {
                counter: "z_bot_requests".into(),
                scope: QuotaScope::Bot,
                window_start_ms: 50,
                amount: 1,
                limit: 1,
            },
        ],
    }
}

fn count(owner: &Arc<Mutex<Store>>, table: &str) -> u64 {
    owner
        .lock()
        .unwrap()
        .connection()
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            read_unsigned(row, 0)
        })
        .unwrap()
}

#[test]
fn absent_schema_is_explicit_and_never_installed() {
    let directory = tempfile::tempdir().unwrap();
    let owner = Arc::new(Mutex::new(
        Store::open(directory.path().join("herd.db")).unwrap(),
    ));
    // Store::open applies 0013, so remove its tables to model an absent schema.
    owner
        .lock()
        .unwrap()
        .connection()
        .execute_batch(
            "DROP TABLE web_accounting_quota_debits;
             DROP TABLE web_accounting_quota_operations;
             DROP TABLE web_accounting_reservations;",
        )
        .unwrap();
    assert!(matches!(
        StoreAccounting::new(owner.clone()),
        Err(AccountingError::SchemaUnavailable)
    ));
    let exists: bool = owner
        .lock()
        .unwrap()
        .connection()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'web_accounting_reservations')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!exists);
}

#[test]
fn schema_loss_and_poisoned_owner_fail_closed() {
    let (_directory, owner, adapter) = fixture();
    owner
        .lock()
        .unwrap()
        .connection()
        .execute_batch("DROP TABLE web_accounting_quota_debits")
        .unwrap();
    assert_eq!(
        adapter.status(&identity(), 10),
        Err(AccountingError::SchemaUnavailable)
    );
    assert_eq!(
        adapter.reserve(&reservation_request("missing-schema", 1)),
        Err(AccountingError::SchemaUnavailable)
    );
    let thread_owner = owner.clone();
    assert!(
        std::thread::spawn(move || {
            let _guard = thread_owner.lock().unwrap();
            panic!("fixture owner panic");
        })
        .join()
        .is_err()
    );
    assert_eq!(
        adapter.status(&identity(), 10),
        Err(AccountingError::Unavailable)
    );
}

#[test]
fn status_is_read_only_and_run_totals_span_reservation_days() {
    let (_directory, owner, adapter) = fixture();
    assert_eq!(
        adapter.status(&identity(), 10).unwrap(),
        SearchStatus::default()
    );
    assert_eq!(count(&owner, "web_accounting_reservations"), 0);
    adapter
        .reserve(&reservation_request("yesterday", 80))
        .unwrap();
    let mut today = reservation_request("today", 21);
    today.utc_day = 11;
    assert_eq!(adapter.reserve(&today), Err(AccountingError::RunLimit));
    assert_eq!(
        adapter
            .status(&identity(), 11)
            .unwrap()
            .search
            .reserved_micros,
        80
    );
    assert_eq!(
        adapter.status(&identity(), 11).unwrap().daily,
        BudgetUsage::default()
    );
}

#[test]
fn status_includes_search_call_quotas_without_mixing_runs_or_bot_dimensions() {
    let (_directory, _owner, adapter) = fixture();
    let mut request = debit_request("search-counts");
    request.dimensions[0].counter = SEARCH_QUERY_CALLS.into();
    request.dimensions[0].amount = 3;
    request.dimensions[1].counter = SEARCH_DEEP_CALLS.into();
    request.dimensions[1].scope = QuotaScope::Run;
    adapter.debit(&request).unwrap();
    let status = adapter.status(&identity(), 10).unwrap();
    assert_eq!(status.query_calls, 3);
    assert_eq!(status.deep_calls, 1);
    request.operation_id = "bot-counter-is-not-run-status".into();
    request.dimensions[0].scope = QuotaScope::Bot;
    request.dimensions.truncate(1);
    adapter.debit(&request).unwrap();
    assert_eq!(adapter.status(&identity(), 10).unwrap().query_calls, 3);
    let mut other_run = identity();
    other_run.run_id = RunId::from_ulid(ulid::Ulid::from(5_u128));
    assert_eq!(
        adapter.status(&other_run, 10).unwrap(),
        SearchStatus::default()
    );
}

#[test]
fn reservation_replay_payload_and_terminal_transitions() {
    let (_directory, owner, adapter) = fixture();
    let request = reservation_request("operation", 40);
    assert_eq!(
        adapter.reserve(&request).unwrap(),
        ReservationStatus::Reserved
    );
    assert_eq!(
        adapter.reserve(&request).unwrap(),
        ReservationStatus::Reserved
    );
    assert_eq!(count(&owner, "web_accounting_reservations"), 1);
    let mut conflicting = request.clone();
    conflicting.amount_micros = 41;
    assert_eq!(
        adapter.reserve(&conflicting),
        Err(AccountingError::Conflict)
    );
    conflicting = request.clone();
    conflicting.utc_day += 1;
    assert_eq!(
        adapter.reserve(&conflicting),
        Err(AccountingError::Conflict)
    );
    conflicting = request.clone();
    conflicting.run_limit_micros += 1;
    assert_eq!(
        adapter.reserve(&conflicting),
        Err(AccountingError::Conflict)
    );
    let mut wrong_owner = identity();
    wrong_owner.run_id = RunId::from_ulid(ulid::Ulid::from(3_u128));
    assert_eq!(
        adapter.release(&wrong_owner, "operation"),
        Err(AccountingError::Conflict)
    );
    assert_eq!(
        adapter.settle(&wrong_owner, "operation", 25),
        Err(AccountingError::Conflict)
    );
    adapter.settle(&identity(), "operation", 25).unwrap();
    adapter.settle(&identity(), "operation", 25).unwrap();
    assert_eq!(
        adapter.settle(&identity(), "operation", 26),
        Err(AccountingError::Conflict)
    );
    assert_eq!(
        adapter.release(&identity(), "operation"),
        Err(AccountingError::Conflict)
    );
    assert_eq!(
        adapter.reserve(&request).unwrap(),
        ReservationStatus::Settled { actual_micros: 25 }
    );
    let status = adapter.status(&identity(), 10).unwrap();
    assert_eq!(
        status.search,
        BudgetUsage {
            reserved_micros: 0,
            spent_micros: 25
        }
    );
    assert_eq!(status.daily, status.search);
    assert_eq!(
        adapter.status(&identity(), 11).unwrap().daily,
        BudgetUsage::default()
    );
    assert_eq!(
        adapter.release(&identity(), "missing"),
        Err(AccountingError::NotFound)
    );
}

#[test]
fn release_is_durable_idempotent_and_cannot_be_resurrected() {
    let (_directory, _owner, adapter) = fixture();
    let request = reservation_request("release", 100);
    adapter.reserve(&request).unwrap();
    adapter.release(&identity(), "release").unwrap();
    adapter.release(&identity(), "release").unwrap();
    assert_eq!(
        adapter.reserve(&request).unwrap(),
        ReservationStatus::Released
    );
    assert_eq!(
        adapter.settle(&identity(), "release", 0),
        Err(AccountingError::Conflict)
    );
    assert_eq!(
        adapter.status(&identity(), 10).unwrap(),
        SearchStatus::default()
    );
    adapter.reserve(&reservation_request("next", 100)).unwrap();
}

#[test]
fn run_and_shared_bot_day_caps_include_both_scopes_and_other_runs() {
    let (_directory, owner, adapter) = fixture();
    adapter.reserve(&reservation_request("search", 80)).unwrap();
    assert_eq!(
        adapter.reserve(&reservation_request("run-denied", 21)),
        Err(AccountingError::RunLimit)
    );
    let mut deep = reservation_request("deep", 60);
    deep.scope = BudgetScope::SearchDeep;
    adapter.reserve(&deep).unwrap();
    let mut other_run = reservation_request("daily-denied", 11);
    other_run.identity.run_id = RunId::from_ulid(ulid::Ulid::from(3_u128));
    assert_eq!(
        adapter.reserve(&other_run),
        Err(AccountingError::DailyLimit)
    );
    assert_eq!(count(&owner, "web_accounting_reservations"), 2);
    let status = adapter.status(&identity(), 10).unwrap();
    assert_eq!(status.daily.reserved_micros, 140);
    assert_eq!(status.search.reserved_micros, 80);
    assert_eq!(status.search_deep.reserved_micros, 60);
    other_run.utc_day = 11;
    adapter.reserve(&other_run).unwrap();
    other_run.operation_id = "different-bot".into();
    other_run.utc_day = 10;
    other_run.identity.bot_id = BotId::from_ulid(ulid::Ulid::from(9_u128));
    adapter.reserve(&other_run).unwrap();
    other_run.operation_id = "different-workspace".into();
    other_run.identity = identity();
    other_run.identity.workspace_id = "workspace-b".into();
    adapter.reserve(&other_run).unwrap();
}

#[test]
fn actual_overspend_is_recorded_and_blocks_new_reservations_on_original_day() {
    let (_directory, _owner, adapter) = fixture();
    adapter.reserve(&reservation_request("bill", 50)).unwrap();
    adapter.settle(&identity(), "bill", 200).unwrap();
    assert_eq!(
        adapter.status(&identity(), 10).unwrap().daily.spent_micros,
        200
    );
    assert_eq!(
        adapter.status(&identity(), 11).unwrap().daily.spent_micros,
        0
    );
    assert_eq!(
        adapter.reserve(&reservation_request("blocked", 1)),
        Err(AccountingError::RunLimit)
    );
    let mut next_run = reservation_request("next-run", 1);
    next_run.identity.run_id = RunId::from_ulid(ulid::Ulid::from(4_u128));
    assert_eq!(adapter.reserve(&next_run), Err(AccountingError::DailyLimit));
    next_run.utc_day = 11;
    adapter.reserve(&next_run).unwrap();
}

#[test]
fn quota_set_rolls_back_earlier_dimensions_and_operation_marker() {
    let (_directory, owner, adapter) = fixture();
    adapter.debit(&debit_request("first")).unwrap();
    assert!(matches!(
        adapter.debit(&debit_request("denied")),
        Err(AccountingError::QuotaLimit(counter)) if counter == "a_run_requests" || counter == "z_bot_requests"
    ));
    assert_eq!(count(&owner, "web_accounting_quota_operations"), 1);
    assert_eq!(count(&owner, "web_accounting_quota_debits"), 2);
    // The first dimension of the failed request was rolled back as well.
    let mut retry = debit_request("denied");
    retry.dimensions[0].limit = 2;
    retry.dimensions[1].limit = 2;
    adapter.debit(&retry).unwrap();
    assert_eq!(count(&owner, "web_accounting_quota_debits"), 4);
}

#[test]
fn quota_replay_compares_complete_payload_and_all_persisted_dimensions() {
    let (_directory, owner, adapter) = fixture();
    let request = debit_request("replay");
    adapter.debit(&request).unwrap();
    adapter.debit(&request).unwrap();
    let mut reordered = request.clone();
    reordered.dimensions.reverse();
    adapter.debit(&reordered).unwrap();
    let mut conflict = request.clone();
    conflict.dimensions[1].limit += 1;
    assert_eq!(adapter.debit(&conflict), Err(AccountingError::Conflict));
    conflict = request.clone();
    conflict.dimensions.pop();
    assert_eq!(adapter.debit(&conflict), Err(AccountingError::Conflict));
    conflict = request.clone();
    conflict.occurred_at_ms += 1;
    assert_eq!(adapter.debit(&conflict), Err(AccountingError::Conflict));
    conflict = request.clone();
    conflict.identity.bot_id = BotId::from_ulid(ulid::Ulid::from(5_u128));
    assert_eq!(adapter.debit(&conflict), Err(AccountingError::Conflict));
    owner
        .lock()
        .unwrap()
        .connection()
        .execute(
            "DELETE FROM web_accounting_quota_debits WHERE dimension = 'z_bot_requests'",
            [],
        )
        .unwrap();
    assert_eq!(adapter.debit(&request), Err(AccountingError::Unavailable));
}

#[test]
fn quota_windows_bot_sharing_and_workspace_isolation() {
    let (_directory, _owner, adapter) = fixture();
    adapter.debit(&debit_request("first")).unwrap();
    let mut request = debit_request("other-run");
    request.identity.run_id = RunId::from_ulid(ulid::Ulid::from(7_u128));
    assert!(matches!(
        adapter.debit(&request),
        Err(AccountingError::QuotaLimit(_))
    ));
    request.identity.workspace_id = "workspace-b".into();
    adapter.debit(&request).unwrap();
    request.identity = identity();
    request.operation_id = "expired-window".into();
    request.occurred_at_ms = 200;
    request.dimensions[1].window_start_ms = 101;
    adapter.debit(&request).unwrap();
    request.operation_id = "inclusive-boundary".into();
    request.dimensions[1].window_start_ms = 200;
    assert!(matches!(
        adapter.debit(&request),
        Err(AccountingError::QuotaLimit(_))
    ));
}

#[test]
fn sqlite_failure_after_partial_quota_write_rolls_back_everything() {
    let (_directory, owner, adapter) = fixture();
    owner
        .lock()
        .unwrap()
        .connection()
        .execute_batch(
            "CREATE TRIGGER test_quota_failure BEFORE INSERT ON web_accounting_quota_debits
         WHEN NEW.dimension = 'z_bot_requests' BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;",
        )
        .unwrap();
    assert_eq!(
        adapter.debit(&debit_request("failure")),
        Err(AccountingError::Unavailable)
    );
    assert_eq!(count(&owner, "web_accounting_quota_operations"), 0);
    assert_eq!(count(&owner, "web_accounting_quota_debits"), 0);
    owner
        .lock()
        .unwrap()
        .connection()
        .execute_batch("DROP TRIGGER test_quota_failure")
        .unwrap();
    adapter.debit(&debit_request("failure")).unwrap();
}

#[test]
fn sequential_reopen_preserves_reservations_terminal_states_and_quota_replay() {
    let (directory, owner, adapter) = fixture();
    let reserved = reservation_request("reserved", 20);
    let settled = reservation_request("settled", 30);
    let released = reservation_request("released", 10);
    for request in [&reserved, &settled, &released] {
        adapter.reserve(request).unwrap();
    }
    adapter.settle(&identity(), "settled", 25).unwrap();
    adapter.release(&identity(), "released").unwrap();
    adapter.debit(&debit_request("quota")).unwrap();
    let before = adapter.status(&identity(), 10).unwrap();
    drop(adapter);
    drop(owner); // Release the canonical Store writer lock before reopening.
    let reopened = Arc::new(Mutex::new(
        Store::open(directory.path().join("herd.sqlite3")).unwrap(),
    ));
    let adapter = StoreAccounting::new(reopened).unwrap();
    assert_eq!(adapter.status(&identity(), 10).unwrap(), before);
    assert_eq!(
        adapter.reserve(&reserved).unwrap(),
        ReservationStatus::Reserved
    );
    assert_eq!(
        adapter.reserve(&settled).unwrap(),
        ReservationStatus::Settled { actual_micros: 25 }
    );
    assert_eq!(
        adapter.reserve(&released).unwrap(),
        ReservationStatus::Released
    );
    adapter.debit(&debit_request("quota")).unwrap();
    adapter.settle(&identity(), "reserved", 19).unwrap();
}

#[test]
fn concurrent_requests_share_one_owner_and_cannot_oversubscribe() {
    let (_directory, owner, adapter) = fixture();
    let barrier = Arc::new(std::sync::Barrier::new(12));
    let threads: Vec<_> = (0..12)
        .map(|index| {
            let adapter = adapter.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let request = reservation_request(&format!("concurrent-{index}"), 30);
                barrier.wait();
                adapter.reserve(&request)
            })
        })
        .collect();
    let results: Vec<_> = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 3);
    assert!(
        results
            .iter()
            .all(|result| result.is_ok() || *result == Err(AccountingError::RunLimit))
    );
    assert_eq!(
        adapter
            .status(&identity(), 10)
            .unwrap()
            .daily
            .reserved_micros,
        90
    );
    let threads: Vec<_> = (0..12)
        .map(|_| {
            let adapter = StoreAccounting::new(owner.clone()).unwrap();
            std::thread::spawn(move || adapter.debit(&debit_request("same-quota-operation")))
        })
        .collect();
    for thread in threads {
        thread.join().unwrap().unwrap();
    }
    assert_eq!(count(&owner, "web_accounting_quota_operations"), 1);
    assert_eq!(count(&owner, "web_accounting_quota_debits"), 2);
    let threads: Vec<_> = (0..12)
        .map(|index| {
            let adapter = adapter.clone();
            std::thread::spawn(move || adapter.debit(&debit_request(&format!("quota-{index}"))))
        })
        .collect();
    for thread in threads {
        assert!(matches!(
            thread.join().unwrap(),
            Err(AccountingError::QuotaLimit(_))
        ));
    }
}

#[test]
fn invalid_numeric_ranges_and_duplicate_dimensions_fail_without_writes() {
    let (_directory, owner, adapter) = fixture();
    let mut reservation = reservation_request("overflow", u64::MAX);
    assert_eq!(
        adapter.reserve(&reservation),
        Err(AccountingError::InvalidRequest)
    );
    reservation.amount_micros = 0;
    reservation.utc_day = u64::MAX;
    assert_eq!(
        adapter.reserve(&reservation),
        Err(AccountingError::InvalidRequest)
    );
    let mut request = debit_request("duplicate");
    request.dimensions.push(request.dimensions[0].clone());
    assert_eq!(
        adapter.debit(&request),
        Err(AccountingError::InvalidRequest)
    );
    request = debit_request("future-start");
    request.dimensions[0].window_start_ms = 101;
    assert_eq!(
        adapter.debit(&request),
        Err(AccountingError::InvalidRequest)
    );
    request = debit_request("empty");
    request.dimensions.clear();
    assert_eq!(
        adapter.debit(&request),
        Err(AccountingError::InvalidRequest)
    );
    assert_eq!(count(&owner, "web_accounting_quota_operations"), 0);
    assert_eq!(count(&owner, "web_accounting_reservations"), 0);
}

#[test]
fn global_quota_counts_every_workspace_in_the_store() {
    let (_directory, _owner, adapter) = fixture();
    let global = |operation: &str| {
        let mut request = debit_request(operation);
        request.dimensions = vec![QuotaDimension {
            counter: PROVIDER_SECOND_CALLS.into(),
            scope: QuotaScope::Global,
            window_start_ms: 0,
            amount: 1,
            limit: 1,
        }];
        request
    };
    adapter.debit(&global("global-a")).unwrap();
    let mut other = global("global-b");
    other.identity.workspace_id = "workspace-b".into();
    assert!(matches!(
        adapter.debit(&other),
        Err(AccountingError::QuotaLimit(_))
    ));
}
