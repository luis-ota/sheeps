use sheeps_server::ServerStore;
use sheeps_server::store::schedule::{self, CatchUp, NewSchedule, Overlap};
use sheeps_server::store::wake::{self, EventInput, WakeSubscription};

fn schedule<'a>(automation: &'a str, overlap: Overlap) -> NewSchedule<'a> {
    NewSchedule {
        workspace_id: "ws",
        automation_id: automation,
        cron: "* * * * *",
        timezone: "UTC",
        catch_up: CatchUp::Skip,
        overlap,
        max_catch_up_age_ms: 12 * 3_600_000,
    }
}

#[test]
fn overlap_is_scoped_per_automation_not_per_sheep() {
    let mut store = ServerStore::open_memory().unwrap();
    let first = schedule::create(&mut store, schedule("auto_a", Overlap::Skip), 1_000).unwrap();
    let second = schedule::create(&mut store, schedule("auto_b", Overlap::Skip), 1_000).unwrap();
    assert_ne!(first.schedule_id, second.schedule_id);
    let occurrences = schedule::materialize_due(&mut store, first.next_fire_at_ms, 10).unwrap();
    assert_eq!(occurrences.len(), 2);
    assert_eq!(occurrences[0].state, "queued");
    assert_eq!(occurrences[1].state, "queued");
    assert_eq!(
        store.count(sheeps_server::store::Table::WorkItems).unwrap(),
        2
    );
}

#[test]
fn catch_up_skip_records_missed_without_run() {
    let mut store = ServerStore::open_memory().unwrap();
    let created = schedule::create(&mut store, schedule("auto", Overlap::Queue), 1_000).unwrap();
    let late = created.next_fire_at_ms + 10 * 60_000;
    let occurrences = schedule::materialize_due(&mut store, late, 10).unwrap();
    assert_eq!(occurrences[0].state, "missed");
    assert_eq!(
        store.count(sheeps_server::store::Table::WorkItems).unwrap(),
        0
    );
}

#[test]
fn already_materialized_occurrence_does_not_duplicate_item() {
    let mut store = ServerStore::open_memory().unwrap();
    let created = schedule::create(&mut store, schedule("auto", Overlap::Queue), 1_000).unwrap();
    let scheduled = created.next_fire_at_ms;
    schedule::materialize_due(&mut store, scheduled, 10).unwrap();
    // Simulates a restart/second process finding the same next_fire again.
    let tx = store.transaction().unwrap();
    tx.execute(
        "UPDATE automation_schedules SET next_fire_at_ms = ?2 WHERE schedule_id = ?1",
        rusqlite::params![created.schedule_id, scheduled],
    )
    .unwrap();
    tx.commit().unwrap();
    let occurrences = schedule::materialize_due(&mut store, scheduled + 1, 10).unwrap();
    assert_eq!(occurrences[0].state, "superseded");
    assert_eq!(
        store.count(sheeps_server::store::Table::WorkItems).unwrap(),
        1
    );
}

#[test]
fn wake_coalesces_and_materializes_a_single_item() {
    let mut store = ServerStore::open_memory().unwrap();
    let subscription = WakeSubscription {
        workspace_id: "ws",
        automation_id: "auto",
        wake_key: "run.succeeded",
        debounce_ms: 0,
    };
    for value in 1..=3 {
        wake::publish(
            &mut store,
            EventInput {
                workspace_id: "ws",
                kind: "run.succeeded",
                aggregate_id: "run_1",
                payload: &serde_json::json!({"n": value}),
                occurred_at_ms: 100 + value,
            },
            &[subscription],
        )
        .unwrap();
    }
    let ids = wake::materialize_due(&mut store, 200, 10).unwrap();
    assert_eq!(ids.len(), 1);
    let claim = store
        .transaction()
        .unwrap()
        .query_row(
            "SELECT count, cursor_seq FROM wake_requests WHERE state = 'done'",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )
        .unwrap();
    assert_eq!(claim, (3, 3));
    assert!(
        wake::materialize_due(&mut store, 201, 10)
            .unwrap()
            .is_empty()
    );
}
