//! `sheeps bots` against a real store in a temporary directory, one per test.

use sheeps_core::ids::BotId;
use sheeps_core::time::Timestamp;
use sheeps_store::Store;
use sheeps_store::model::NewBot;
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
        ("mi\nmosa", NameError::Invisible),
        ("mi\tmosa", NameError::Invisible),
        ("mi\0mosa", NameError::Invisible),
        ("mi\u{7}mosa", NameError::Invisible),
        // separators and non-ASCII spaces: one name, two looks
        ("mi\u{2028}mosa", NameError::Whitespace),
        ("mi\u{2029}mosa", NameError::Whitespace),
        ("mi\u{a0}mosa", NameError::Whitespace),
        ("\u{2028}mimosa", NameError::Whitespace),
        // a Cyrillic 'а' (U+0430) inside a Latin word looks like "mimosa"
        ("mimos\u{430}", NameError::MixedScripts),
        ("mimosa\u{3b1}", NameError::MixedScripts),
        ("mimosa!", NameError::UnsupportedScript),
        ("羊 mimosa", NameError::UnsupportedScript),
        ("mimosa\u{1f642}", NameError::UnsupportedScript),
        // zero-width and bidi format characters render two names as one
        ("mi\u{200b}mosa", NameError::Invisible),
        ("\u{feff}mimosa", NameError::Invisible),
        ("mi\u{202e}mosa", NameError::Invisible),
        ("mimosa\u{2066}", NameError::Invisible),
        // a name that parses as an id is refused in either letter case
        ("01ARZ3NDEKTSV4RRFFQ69G5FAV", NameError::LooksLikeId),
        ("01arz3ndektsv4rrffq69g5fav", NameError::LooksLikeId),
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
fn one_script_per_name_with_common_characters_is_allowed() {
    for name in [
        "mimosa",
        "canela",
        "pudim",
        "Ångström",
        "ovelha ñandú",
        "sheep-1.0_a",
        "bot 2",
        "мимоза",
        "мимоза пудинг",
        "μιμόζα",
        "ΜΙΜΟΖΑ",
        "\u{e9}clair",
        "x\u{301}\u{302}",
    ] {
        assert_eq!(validate_name(name), Ok(()), "{name:?} should be accepted");
    }
}

#[test]
fn a_mark_without_a_letter_before_it_is_refused() {
    assert_eq!(
        validate_name("\u{323}mimosa"),
        Err(NameError::MisplacedMark)
    );
    // Marks after a digit, a space or a dot have no letter to attach to.
    assert_eq!(validate_name("ab 1\u{323}"), Err(NameError::MisplacedMark));
    assert_eq!(validate_name("mi.\u{323}"), Err(NameError::MisplacedMark));
    assert_eq!(validate_name("ab \u{323}"), Err(NameError::MisplacedMark));
}

#[test]
fn decomposed_accents_are_refused_and_the_composed_form_is_accepted() {
    // "éclair" typed with e + U+0301 is not NFC: the composed form is the name.
    assert_eq!(validate_name("e\u{301}clair"), Err(NameError::NotNfc));
    assert_eq!(validate_name("\u{e9}clair"), Ok(()));
}

#[test]
fn normalization_changes_are_refused() {
    for (name, expected) in [
        ("\u{ff4d}imosa", NameError::NotNfkc),  // fullwidth m
        ("\u{1d426}imosa", NameError::NotNfkc), // mathematical bold m
        ("\u{aa}mimosa", NameError::NotNfkc),   // feminine ordinal indicator
        ("mi\u{17f}osa", NameError::NotNfkc),   // long s
        ("\u{1c6}ovelha", NameError::NotNfkc),  // latin small letter dz with caron
    ] {
        assert_eq!(validate_name(name), Err(expected), "{name:?}");
    }
}

#[test]
fn combining_joiner_is_refused_as_an_unsupported_character() {
    assert_eq!(
        validate_name("a\u{34f}b"),
        Err(NameError::UnsupportedScript)
    );
}

#[test]
fn overlay_marks_are_refused_even_after_a_letter() {
    // o + long solidus overlay reads as ø.
    assert_eq!(validate_name("o\u{338}"), Err(NameError::OverlayMark));
    assert_eq!(validate_name("mi\u{335}mosa"), Err(NameError::OverlayMark));
}

#[test]
fn at_most_two_marks_stack_on_one_letter() {
    assert_eq!(validate_name("x\u{301}\u{302}"), Ok(()));
    assert_eq!(
        validate_name("x\u{301}\u{302}\u{303}"),
        Err(NameError::StackedMarks)
    );
}

#[test]
fn an_id_refused_as_a_name_is_refused_and_writes_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let ulid = BotId::from_ulid(Ulid::new()).to_string();
    assert!(matches!(
        add(&mut store, &ulid, at(1)),
        Err(BotsError::InvalidName(NameError::LooksLikeId))
    ));
    assert_eq!(bot_count(&store, true), 0);
}

#[test]
fn an_id_reference_never_reaches_another_bot() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = open(&directory);
    let target = add(&mut store, "ortiga", at(1)).expect("add ortiga");
    let other = add(&mut store, "mimosa", at(2)).expect("add mimosa");

    // Archiving by one bot's id archives that bot and no other.
    let ArchiveOutcome::Archived(bot) =
        archive(&mut store, &target.bot_id.to_string(), at(3)).expect("archive by id")
    else {
        panic!("the first archive of ortiga must report archived");
    };
    assert_eq!(bot.bot_id, target.bot_id);
    assert_eq!(store.get_bot(other.bot_id).unwrap().archived_at_ms, None);

    // Validation is the only door for a name, and it refuses id-shaped names.
    // A name written past it still resolves by id first, so the reference
    // keeps meaning the bot with that id.
    let impostor = store
        .create_bot(NewBot {
            bot_id: BotId::from_ulid(Ulid::new()),
            name: other.bot_id.to_string(),
            role: None,
            provider: None,
            workspace: None,
            policy_version: None,
            created_at_ms: 3,
        })
        .expect("a store write bypasses the cli check");
    assert_eq!(
        resolve(&store, &other.bot_id.to_string()).unwrap().bot_id,
        other.bot_id,
        "the id is tried first"
    );
    assert_eq!(store.get_bot(impostor.bot_id).unwrap().archived_at_ms, None);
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
