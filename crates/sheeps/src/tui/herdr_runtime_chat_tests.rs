//! Canvas view of chat terminals. A chat terminal carries `sheeps.bot_id` but
//! no run, so it becomes a roster tile and is never remembered, attached or
//! read as a run.

use super::*;

fn terminal(name: &str, labels: &[(&str, &str)], created_ms: u64) -> TerminalRecord {
    TerminalRecord {
        terminal: TerminalRef::local("core-1", format!("t-{name}")),
        state: TerminalState::Live,
        state_word: "live".into(),
        status: None,
        records: BTreeMap::new(),
        reported: false,
        turn: 1,
        parent: None,
        labels: labels
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect(),
        name: None,
        title: String::new(),
        reason: None,
        exit_code: None,
        signal: None,
        pid: Some(10),
        foreground: None,
        keep: false,
        cols: 120,
        rows: 40,
        created_ms,
        finished_ms: None,
        status_ms: None,
        screen: "exact".into(),
        argv: vec!["opencode".into()],
        cwd: "/home/luis/dev/sheeps".into(),
    }
}

fn chat_terminal(sheep: BotId, created_ms: u64) -> TerminalRecord {
    let sheep = sheep.to_string();
    terminal(
        "chat",
        &[
            (SHEEPS_MARKER, "true"),
            (BOT_LABEL, sheep.as_str()),
            ("sheeps.bot", "mimosa"),
        ],
        created_ms,
    )
}

fn run_terminal(sheep: BotId, run: RunId, created_ms: u64) -> TerminalRecord {
    let sheep = sheep.to_string();
    let run = run.to_string();
    terminal(
        "run",
        &[
            (SHEEPS_MARKER, "true"),
            (BOT_LABEL, sheep.as_str()),
            (RUN_LABEL, run.as_str()),
            (ATTEMPT_LABEL, "1"),
        ],
        created_ms,
    )
}

#[test]
fn chat_terminal_is_a_roster_tile_and_never_a_run() {
    let sheep = BotId::parse("01K46SHEEPS000000000000001").unwrap();
    let records = vec![chat_terminal(sheep, 1_000)];
    let known: Known = Arc::new(Mutex::new(HashMap::new()));

    let snapshot = project(&records, &known, 2_000);

    assert_eq!(snapshot.bots.len(), 1, "the sheep appears on the roster");
    assert_eq!(snapshot.bots[0].id, sheep);
    assert!(snapshot.bots[0].run_id.is_none());
    assert!(
        lock(&known).is_empty(),
        "a chat terminal without a run is not remembered"
    );
}

#[test]
fn attach_to_a_chat_only_sheep_is_explained_not_bound() {
    let sheep = BotId::parse("01K46SHEEPS000000000000001").unwrap();
    let records = vec![chat_terminal(sheep, 1_000)];

    assert!(binding_from_record(&records[0]).is_none());
    assert_eq!(
        attach_target(&records, sheep).err().as_deref(),
        Some(CHAT_TERMINAL_NOTICE)
    );
}

#[test]
fn a_run_terminal_wins_over_a_newer_chat_terminal() {
    let sheep = BotId::parse("01K46SHEEPS000000000000001").unwrap();
    let run = RunId::parse("01K46SHEEPS000000000000002").unwrap();
    let records = vec![chat_terminal(sheep, 5_000), run_terminal(sheep, run, 1_000)];

    let target = attach_target(&records, sheep).unwrap().unwrap();

    assert_eq!(run_of(target), Some(run));
}

#[test]
fn a_run_defines_the_tile_over_a_newer_live_chat_terminal() {
    let sheep = BotId::parse("01K46SHEEPS000000000000001").unwrap();
    let run = RunId::parse("01K46SHEEPS000000000000002").unwrap();
    let mut run_record = run_terminal(sheep, run, 1_000);
    let labels = &mut run_record.labels;
    labels.insert(TASK_LABEL.into(), "run task".into());
    let mut chat = chat_terminal(sheep, 5_000);
    chat.title = "chat title".into();
    let records = vec![run_record, chat];
    let known: Known = Arc::new(Mutex::new(HashMap::new()));

    let snapshot = project(&records, &known, 6_000);

    assert_eq!(snapshot.bots.len(), 1);
    assert_eq!(snapshot.bots[0].run_id, Some(run));
    assert_eq!(snapshot.bots[0].task, "run task");
}

#[test]
fn a_finished_chat_terminal_never_defines_the_tile() {
    let sheep = BotId::parse("01K46SHEEPS000000000000001").unwrap();
    let run = RunId::parse("01K46SHEEPS000000000000002").unwrap();
    let mut run_record = run_terminal(sheep, run, 1_000);
    let labels = &mut run_record.labels;
    labels.insert(TASK_LABEL.into(), "run task".into());
    let mut dead_chat = chat_terminal(sheep, 5_000);
    dead_chat.title = "dead chat".into();
    dead_chat.state = TerminalState::Finished;
    let known: Known = Arc::new(Mutex::new(HashMap::new()));

    let with_run = project(&[run_record, dead_chat.clone()], &known, 6_000);
    assert_eq!(with_run.bots.len(), 1);
    assert_eq!(with_run.bots[0].run_id, Some(run));
    assert_eq!(with_run.bots[0].task, "run task");

    let alone = project(&[dead_chat], &known, 6_000);
    assert!(alone.bots.is_empty(), "a dead chat terminal is not a tile");
}

#[test]
fn unregistered_bot_name_and_ulid_project_and_explain_on_attach() {
    let named = terminal(
        "unreg-name",
        &[(SHEEPS_MARKER, "true"), ("sheeps.bot", "miso")],
        1_000,
    );
    let ulid_sheep = BotId::parse("01K46SHEEPS000000000000099").unwrap();
    let ulid_record = terminal(
        "unreg-ulid",
        &[
            (SHEEPS_MARKER, "true"),
            ("sheeps.bot", &ulid_sheep.to_string()),
        ],
        2_000,
    );
    let known: Known = Arc::new(Mutex::new(HashMap::new()));
    let snapshot = project(&[named.clone(), ulid_record.clone()], &known, 3_000);
    assert_eq!(snapshot.bots.len(), 2);
    assert!(snapshot.bots.iter().any(|b| b.name == "miso"));
    assert!(snapshot.bots.iter().any(|b| b.id == ulid_sheep));
    assert_eq!(
        attach_target(&[ulid_record], ulid_sheep).err().as_deref(),
        Some(CHAT_TERMINAL_NOTICE)
    );
}

#[test]
fn a_sheep_without_any_terminal_has_nothing_to_attach() {
    let sheep = BotId::parse("01K46SHEEPS000000000000001").unwrap();
    let other = BotId::parse("01K46SHEEPS000000000000003").unwrap();
    let records = vec![chat_terminal(other, 1_000)];

    assert!(attach_target(&records, sheep).unwrap().is_none());
}
