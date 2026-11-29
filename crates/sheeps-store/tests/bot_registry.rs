//! Bot registry reads and archiving used by `sheeps bots`: names are unique
//! across active and archived bots, archiving is idempotent and deletes nothing.

mod common;

use common::database_path;
use sheeps_core::ids::BotId;
use sheeps_store::model::NewBot;
use sheeps_store::{Store, StoreError};
use ulid::Ulid;

fn open(directory: &tempfile::TempDir) -> Store {
    Store::open(database_path(directory)).expect("open store")
}

fn register(store: &mut Store, name: &str, created_at_ms: i64) -> BotId {
    let bot_id = BotId::from_ulid(Ulid::new());
    store
        .create_bot(NewBot {
            bot_id,
            name: name.to_owned(),
            role: None,
            provider: None,
            workspace: None,
            policy_version: None,
            created_at_ms,
        })
        .expect("register bot");
    bot_id
}

#[test]
fn bot_by_name_finds_active_and_archived_bots_by_exact_name() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let active = register(&mut store, "mimosa", 1);
    let archived = register(&mut store, "retired", 2);
    store.archive_bot(archived, 3).unwrap();

    let found = store.bot_by_name("mimosa").unwrap().expect("active bot");
    assert_eq!(found.bot_id, active);
    assert_eq!(found.archived_at_ms, None);

    let found = store.bot_by_name("retired").unwrap().expect("archived bot");
    assert_eq!(found.bot_id, archived);
    assert_eq!(found.archived_at_ms, Some(3));

    assert!(
        store.bot_by_name("Mimosa").unwrap().is_none(),
        "case-sensitive"
    );
    assert!(store.bot_by_name("ghost").unwrap().is_none());
}

#[test]
fn bot_by_name_rejects_an_invalid_name_without_touching_the_store() {
    let directory = tempfile::tempdir().unwrap();
    let store = open(&directory);
    assert!(matches!(
        store.bot_by_name("bad\0name"),
        Err(StoreError::InvalidValue(_))
    ));
    assert!(matches!(
        store.bot_by_name(""),
        Err(StoreError::InvalidValue(_))
    ));
}

#[test]
fn list_all_bots_hides_archived_unless_asked_and_keeps_creation_order() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let first = register(&mut store, "first", 1);
    let second = register(&mut store, "second", 2);
    let third = register(&mut store, "third", 3);
    store.archive_bot(second, 10).unwrap();

    let active: Vec<BotId> = store
        .list_all_bots(false)
        .unwrap()
        .into_iter()
        .map(|bot| bot.bot_id)
        .collect();
    assert_eq!(active, vec![first, third]);

    let all: Vec<BotId> = store
        .list_all_bots(true)
        .unwrap()
        .into_iter()
        .map(|bot| bot.bot_id)
        .collect();
    assert_eq!(all, vec![first, second, third]);
}

#[test]
fn archiving_is_idempotent_and_keeps_the_first_archive_time() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let bot = register(&mut store, "mimosa", 1);

    let first = store.archive_bot(bot, 5).unwrap();
    assert_eq!(first.archived_at_ms, Some(5));

    let again = store.archive_bot(bot, 9).unwrap();
    assert_eq!(
        again.archived_at_ms,
        Some(5),
        "the first archive time stays"
    );
    assert_eq!(again.updated_at_ms, 5, "a second archive writes nothing");
    assert_eq!(
        store.get_bot(bot).unwrap().name,
        "mimosa",
        "nothing is deleted"
    );
}

#[test]
fn archiving_an_unknown_bot_is_not_found() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let unknown = BotId::from_ulid(Ulid::new());
    assert!(matches!(
        store.archive_bot(unknown, 5),
        Err(StoreError::NotFound("bot"))
    ));
}
