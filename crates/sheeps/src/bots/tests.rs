//! `sheeps bots` against a real store in a temporary directory, one per test.

use sheeps_core::ids::BotId;
use sheeps_core::time::Timestamp;
use sheeps_store::Store;
use ulid::Ulid;

use super::{
    ArchiveOutcome, BotsError, MAX_NAME_BYTES, NameError, add, archive, resolve, validate_name,
};

fn open(directory: &tempfile::TempDir) -> Store {
    Store::open(directory.path().join("state.sqlite3")).expect("open store")
}

fn at(millis: u64) -> Timestamp {
    Timestamp::from_millis(millis)
}

fn bot_count(store: &Store, include_archived: bool) -> usize {
    store
        .list_all_bots(include_archived)
        .expect("list bots")
        .len()
}

#[test]
fn add_creates_an_active_bot_with_a_fresh_ulid() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);

    let mimosa = add(&mut store, "mimosa", at(10)).expect("add mimosa");
    assert_eq!(mimosa.name, "mimosa");
    assert_eq!(mimosa.archived_at_ms, None);
    assert_eq!(mimosa.created_at_ms, 10);
    assert_eq!(mimosa.bot_id.to_string().len(), 26, "a ULID");

    let other = add(&mut store, "ortiga", at(11)).expect("add ortiga");
    assert_ne!(other.bot_id, mimosa.bot_id, "every bot gets its own id");
    assert_eq!(bot_count(&store, false), 2);
}

#[test]
fn an_active_duplicate_is_refused_and_writes_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    add(&mut store, "mimosa", at(1)).expect("first add");

    let error = add(&mut store, "mimosa", at(2)).expect_err("duplicate");
    assert!(matches!(error, BotsError::NameInUse(ref name) if name == "mimosa"));
    assert_eq!(bot_count(&store, true), 1, "the duplicate is not written");
}

#[test]
fn an_archived_name_stays_taken() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let mimosa = add(&mut store, "mimosa", at(1)).expect("add");
    archive(&mut store, "mimosa", at(2)).expect("archive");

    let error = add(&mut store, "mimosa", at(3)).expect_err("archived name");
    assert!(matches!(error, BotsError::NameArchived(ref name) if name == "mimosa"));
    assert_eq!(bot_count(&store, true), 1);
    assert_eq!(resolve(&store, "mimosa").unwrap().bot_id, mimosa.bot_id);
}

#[test]
fn names_are_case_sensitive_like_the_chat_flag() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    add(&mut store, "mimosa", at(1)).expect("lowercase");
    add(&mut store, "Mimosa", at(2)).expect("a different name");
    assert_eq!(bot_count(&store, false), 2);
}

#[test]
fn invalid_names_are_refused_before_anything_is_written() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);

    for (name, expected) in [
        ("", NameError::Empty),
        (" mimosa", NameError::Padded),
        ("mimosa ", NameError::Padded),
        ("   ", NameError::Padded),
        ("mi\nmosa", NameError::Control),
        ("mi\tmosa", NameError::Control),
        ("mi\0mosa", NameError::Control),
        ("mi\u{7}mosa", NameError::Control),
    ] {
        let error = add(&mut store, name, at(1)).expect_err(name);
        assert!(
            matches!(error, BotsError::InvalidName(reason) if reason == expected),
            "{name:?} should be {expected:?}, got {error:?}"
        );
    }
    assert_eq!(bot_count(&store, true), 0, "a refused name writes nothing");
}

#[test]
fn name_length_follows_the_chat_bound_in_bytes() {
    assert_eq!(validate_name(&"a".repeat(MAX_NAME_BYTES)), Ok(()));
    assert_eq!(
        validate_name(&"a".repeat(MAX_NAME_BYTES + 1)),
        Err(NameError::TooLong)
    );
    // Two bytes per character: 100 characters are 200 bytes, one more is too long.
    assert_eq!(validate_name(&"é".repeat(100)), Ok(()));
    assert_eq!(validate_name(&"é".repeat(101)), Err(NameError::TooLong));
}

#[test]
fn internal_spaces_and_unicode_are_allowed() {
    assert_eq!(validate_name("sheep one"), Ok(()));
    assert_eq!(validate_name("ovelha ñandú"), Ok(()));
}

#[test]
fn archive_by_name_or_id_keeps_the_row_and_is_idempotent() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let mimosa = add(&mut store, "mimosa", at(1)).expect("add");

    let archived = archive(&mut store, "mimosa", at(5)).expect("archive by name");
    let ArchiveOutcome::Archived(bot) = archived.clone() else {
        panic!("first archive must report archived: {archived:?}");
    };
    assert_eq!(bot.archived_at_ms, Some(5));
    assert_eq!(bot_count(&store, false), 0, "hidden from the active list");
    assert_eq!(bot_count(&store, true), 1, "nothing is deleted");

    let again = archive(&mut store, &mimosa.bot_id.to_string(), at(9)).expect("by id");
    let ArchiveOutcome::AlreadyArchived(bot) = again.clone() else {
        panic!("a second archive must report already archived: {again:?}");
    };
    assert_eq!(bot.archived_at_ms, Some(5), "the first archive time stays");
}

#[test]
fn archiving_an_unknown_bot_is_not_found_and_writes_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    add(&mut store, "mimosa", at(1)).expect("add");

    let error = archive(&mut store, "ghost", at(2)).expect_err("unknown name");
    assert!(matches!(error, BotsError::NotFound(ref name) if name == "ghost"));

    let unknown_id = BotId::from_ulid(Ulid::new()).to_string();
    let error = archive(&mut store, &unknown_id, at(2)).expect_err("unknown id");
    assert!(matches!(error, BotsError::NotFound(_)));

    let error = archive(&mut store, "", at(2)).expect_err("empty reference");
    assert!(matches!(error, BotsError::NotFound(_)));
    assert_eq!(bot_count(&store, false), 1, "mimosa is still active");
}

#[test]
fn resolve_prefers_an_id_and_falls_back_to_the_exact_name() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let mimosa = add(&mut store, "mimosa", at(1)).expect("add");

    assert_eq!(
        resolve(&store, &mimosa.bot_id.to_string()).unwrap().bot_id,
        mimosa.bot_id
    );
    assert_eq!(resolve(&store, "mimosa").unwrap().bot_id, mimosa.bot_id);
    assert!(matches!(
        resolve(&store, "Mimosa"),
        Err(BotsError::NotFound(_))
    ));
}
