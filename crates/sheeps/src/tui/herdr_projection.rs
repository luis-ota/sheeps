//! Projection and bot-roster helpers for `HerdrRuntime`.
//!
//! Converts `herdr-core` terminal records and registered store bots into TUI
//! `Snapshot` view models without performing any RPC I/O.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use sha2::{Digest, Sha256};
use sheeps_core::chat::{ActionCommand, ChatApprovalId};
use sheeps_core::ids::{BotId, RunId};
use sheeps_herdr::{
    ATTEMPT_LABEL, BOT_LABEL, RUN_LABEL, SHEEPS_MARKER, TerminalRecord, TerminalState,
};
use sheeps_store::{BotRecord, ReaderStore, Store};

use super::runtime::{Approval, TerminalBinding};
use super::state::{
    Accessory, BotStatus, BotView, ConnectionState, Snapshot, ThreadKind, ThreadView, WorkspaceView,
};

/// Optional presentation labels written by the run producer.
pub(super) const NAME_LABEL: &str = "sheeps.name";
pub(super) const PROVIDER_LABEL: &str = "sheeps.provider";
pub(super) const WORKSPACE_LABEL: &str = "sheeps.workspace";
pub(super) const TASK_LABEL: &str = "sheeps.task";
pub(super) const BOT_NAME_LABEL: &str = "sheeps.bot";

/// Attach notice for a sheep whose only terminal is a chat terminal. Chat
/// terminals carry `sheeps.bot_id` but no run, so they are shown on the canvas
/// and are never attached from here.
pub(super) const CHAT_TERMINAL_NOTICE: &str =
    "this sheep is in a chat session; open it with `sheeps chat --bot <name>`";

pub(super) type Known = Arc<Mutex<HashMap<String, (BotId, RunId)>>>;

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(super) fn read_registered_bots(state_path: Option<&Path>) -> Vec<BotRecord> {
    let Some(path) = state_path else {
        return Vec::new();
    };
    let Ok(reader) = ReaderStore::open(path) else {
        return Vec::new();
    };
    reader.list_all_bots(false).unwrap_or_default()
}

pub(super) fn read_pending_approvals(
    state_path: Option<&Path>,
    now_ms: u64,
) -> HashMap<BotId, Approval> {
    let mut out = HashMap::new();
    let Some(path) = state_path.filter(|path| path.exists()) else {
        return out;
    };
    let Ok(mut store) = Store::open(path) else {
        return out;
    };

    let mut chat_rows: Vec<(String, String, String, i64, String)> = Vec::new();
    if let Ok(mut stmt) = store.connection().prepare(
        "SELECT ca.id, ca.action_kind, ca.command_json, ca.expires_at_ms, cs.sheep_bot_id
         FROM chat_approvals ca
         JOIN chat_sessions cs ON cs.id = ca.session_id
         WHERE ca.state = 'pending' AND cs.sheep_bot_id IS NOT NULL
         ORDER BY ca.requested_at_ms ASC, ca.id ASC",
    ) && let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, String>(4)?,
        ))
    }) {
        for row in rows.flatten() {
            chat_rows.push(row);
        }
    }

    for (id, action_kind, command_json, expires_at_ms, bot_id_raw) in chat_rows {
        let (Ok(bot_id), Ok(chat_id)) = (BotId::parse(&bot_id_raw), ChatApprovalId::parse(&id))
        else {
            continue;
        };
        if store.gate_display_nonce(chat_id).ok().flatten().is_none() {
            let _ = store.issue_gate_display(chat_id, &ulid::Ulid::new().to_string());
        }
        let command = serde_json::from_str::<ActionCommand>(&command_json).ok();
        let destination = command
            .as_ref()
            .map(|cmd| cmd.cwd.clone())
            .unwrap_or_else(|| "chat".to_owned());
        let payload = command
            .as_ref()
            .map(ActionCommand::display)
            .unwrap_or(command_json);
        let remaining_ms = u64::try_from(expires_at_ms)
            .unwrap_or(0)
            .saturating_sub(now_ms);
        out.entry(bot_id).or_insert(Approval {
            id,
            action: action_kind,
            destination,
            payload,
            expires_in: Duration::from_millis(remaining_ms),
        });
    }

    if let Ok(mut stmt) = store.connection().prepare(
        "SELECT a.approval_id, a.action, a.payload_json, a.expires_at_ms, r.bot_id
         FROM approvals a
         JOIN runs r ON r.run_id = a.run_id
         WHERE a.state = 'pending'
         ORDER BY a.requested_at_ms ASC, a.approval_id ASC",
    ) && let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<i64>>(3)?,
            row.get::<_, String>(4)?,
        ))
    }) {
        for (approval_id, action, payload, expires_at_ms, bot_id_raw) in rows.flatten() {
            let Ok(bot_id) = BotId::parse(&bot_id_raw) else {
                continue;
            };
            let remaining_ms = expires_at_ms
                .and_then(|ms| u64::try_from(ms).ok())
                .map(|ms| ms.saturating_sub(now_ms))
                .unwrap_or(300_000);
            out.entry(bot_id).or_insert(Approval {
                id: approval_id,
                action,
                destination: "run".to_owned(),
                payload,
                expires_in: Duration::from_millis(remaining_ms),
            });
        }
    }

    out
}

pub(super) fn attach_pending_approvals(
    snapshot: &mut Snapshot,
    approvals: &HashMap<BotId, Approval>,
) {
    for bot in &mut snapshot.bots {
        if let Some(approval) = approvals.get(&bot.id) {
            bot.approval = Some(approval.clone());
        }
    }
}

#[cfg(test)]
pub(super) fn project(records: &[TerminalRecord], known: &Known, now_ms: u64) -> Snapshot {
    project_with_registered(records, &[], known, now_ms)
}

pub(super) fn project_with_registered(
    records: &[TerminalRecord],
    registered: &[BotRecord],
    known: &Known,
    now_ms: u64,
) -> Snapshot {
    let registered_by_id: HashMap<BotId, &BotRecord> = registered
        .iter()
        .filter(|bot| bot.archived_at_ms.is_none())
        .map(|bot| (bot.bot_id, bot))
        .collect();

    let mut latest: HashMap<BotId, &TerminalRecord> = HashMap::new();
    for record in records {
        let Some(bot_id) = bot_of(record) else {
            continue;
        };
        // A finished chat terminal never defines a tile: it has no run and
        // nothing left to show.
        if run_of(record).is_none() && !record.is_live() {
            continue;
        }
        let replace = latest
            .get(&bot_id)
            .is_none_or(|current| projection_rank(record) >= projection_rank(current));
        if replace {
            latest.insert(bot_id, record);
        }
        remember_known(known, record);
    }

    let mut bots: Vec<BotView> = latest
        .iter()
        .map(|(&bot_id, record)| {
            let store_bot = registered_by_id.get(&bot_id).copied();
            bot_view(bot_id, record, store_bot, now_ms)
        })
        .collect();

    for bot in registered {
        if bot.archived_at_ms.is_some() || latest.contains_key(&bot.bot_id) {
            continue;
        }
        bots.push(registered_bot_view(bot));
    }

    bots.sort_by_key(|bot| (bot.status.rank(), bot.name.to_lowercase()));

    let mut grouped: BTreeMap<String, Vec<BotId>> = BTreeMap::new();
    for bot in &bots {
        grouped
            .entry(bot.workspace.clone())
            .or_default()
            .push(bot.id);
    }
    let workspaces = grouped
        .into_iter()
        .map(|(path, bot_ids)| workspace_view(path, bot_ids))
        .collect();

    Snapshot {
        workspaces,
        bots,
        connection: ConnectionState::Connected,
    }
}

/// Which terminal defines a bot's tile: a run-bound terminal before a chat
/// terminal (the same preference `attach_target` uses), then the newest.
fn projection_rank(record: &TerminalRecord) -> (bool, u64) {
    (run_of(record).is_some(), record.created_ms)
}

fn workspace_view(path: String, bot_ids: Vec<BotId>) -> WorkspaceView {
    let name = Path::new(&path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.clone());
    let thread_id = format!("{path}#main");
    WorkspaceView {
        workspace: path.clone(),
        name,
        path: path.clone(),
        expanded: true,
        threads: vec![ThreadView {
            workspace: path,
            id: thread_id,
            name: "main".into(),
            kind: ThreadKind::Channel,
            expanded: true,
            bot_ids: bot_ids.clone(),
            unread: 0,
        }],
        bot_ids,
    }
}

fn bot_view(
    bot_id: BotId,
    record: &TerminalRecord,
    registered: Option<&BotRecord>,
    now_ms: u64,
) -> BotView {
    let name = record
        .name
        .clone()
        .or_else(|| record.labels.get(NAME_LABEL).cloned())
        .or_else(|| registered.map(|bot| bot.name.clone()))
        .or_else(|| record.labels.get(BOT_NAME_LABEL).cloned())
        .unwrap_or_else(|| short_name(bot_id));
    let provider = record
        .labels
        .get(PROVIDER_LABEL)
        .cloned()
        .or_else(|| registered.and_then(|bot| bot.provider.clone()))
        .unwrap_or_else(|| "hc".into());
    let workspace = record
        .labels
        .get(WORKSPACE_LABEL)
        .cloned()
        .or_else(|| registered.and_then(|bot| bot.workspace.clone()))
        .unwrap_or_else(|| record.cwd.clone());
    let task = record
        .labels
        .get(TASK_LABEL)
        .cloned()
        .filter(|task| !task.is_empty())
        .or_else(|| {
            let title = record.title.trim();
            if title.is_empty() {
                None
            } else {
                Some(title.to_owned())
            }
        })
        .unwrap_or_else(|| record.argv.join(" "));
    let ended = record.finished_ms.unwrap_or(now_ms);
    BotView {
        id: bot_id,
        name,
        provider,
        workspace,
        status: bot_status(record),
        task,
        elapsed: Duration::from_millis(ended.saturating_sub(record.created_ms)),
        accessory: Accessory::None,
        unread: false,
        seen: true,
        run_id: run_of(record),
        cost_usd: 0.0,
        acceptance_criteria: Vec::new(),
        approval: None,
    }
}

fn registered_bot_view(bot: &BotRecord) -> BotView {
    let provider = bot
        .provider
        .clone()
        .filter(|provider| !provider.is_empty())
        .unwrap_or_else(|| "unassigned".into());
    let workspace = bot
        .workspace
        .clone()
        .filter(|workspace| !workspace.is_empty())
        .unwrap_or_else(|| "default".into());
    let task = bot
        .role
        .clone()
        .filter(|role| !role.is_empty())
        .unwrap_or_else(|| "idle".into());
    BotView {
        id: bot.bot_id,
        name: bot.name.clone(),
        provider,
        workspace,
        status: BotStatus::Idle,
        task,
        elapsed: Duration::ZERO,
        accessory: Accessory::None,
        unread: false,
        seen: true,
        run_id: None,
        cost_usd: 0.0,
        acceptance_criteria: Vec::new(),
        approval: None,
    }
}

pub(super) fn bot_status(record: &TerminalRecord) -> BotStatus {
    match record.state {
        TerminalState::Live => BotStatus::from_terminal(
            record
                .status
                .as_ref()
                .map(|status| status.state)
                .unwrap_or_default(),
            false,
            false,
        ),
        TerminalState::Finished => match (record.exit_code, record.signal) {
            // `Done` in the TUI means "ready for review", never success.
            (Some(0), None) => BotStatus::Done,
            (Some(_), _) | (None, Some(_)) => BotStatus::Failed,
            // Without an exit code there is evidence of neither success nor failure.
            (None, None) => BotStatus::Unknown,
        },
        TerminalState::Unknown => BotStatus::Unknown,
    }
}

pub(super) fn binding_from_record(record: &TerminalRecord) -> Option<TerminalBinding> {
    Some(TerminalBinding {
        terminal_id: record.terminal.as_display(),
        run_id: run_of(record)?,
        attempt: record
            .labels
            .get(ATTEMPT_LABEL)
            .and_then(|value| value.parse().ok())
            .unwrap_or(1),
        provider: record
            .labels
            .get(PROVIDER_LABEL)
            .cloned()
            .unwrap_or_else(|| "hc".into()),
        workspace: record
            .labels
            .get(WORKSPACE_LABEL)
            .cloned()
            .unwrap_or_else(|| record.cwd.clone()),
    })
}

/// The newest run-bound terminal of a bot. A chat terminal has no run and is
/// never selected here: attaching or reading it would treat it as a run.
pub(super) fn newest_for_bot(records: &[TerminalRecord], bot_id: BotId) -> Option<&TerminalRecord> {
    records
        .iter()
        .filter(|record| bot_of(record) == Some(bot_id))
        .filter(|record| run_of(record).is_some())
        .max_by_key(|record| record.created_ms)
}

/// The terminal the canvas may attach to. `Ok(None)` when the bot has no
/// terminal at all; an error (with an explanation) when its only terminal is a
/// chat terminal, which the canvas shows but cannot attach to.
pub(super) fn attach_target(
    records: &[TerminalRecord],
    bot_id: BotId,
) -> Result<Option<&TerminalRecord>, String> {
    if let Some(record) = newest_for_bot(records, bot_id) {
        return Ok(Some(record));
    }
    if records.iter().any(|record| bot_of(record) == Some(bot_id)) {
        return Err(CHAT_TERMINAL_NOTICE.into());
    }
    Ok(None)
}

pub(super) fn remember_known(known: &Known, record: &TerminalRecord) {
    let (Some(bot_id), Some(run_id)) = (bot_of(record), run_of(record)) else {
        return;
    };
    lock(known).insert(record.terminal.as_display(), (bot_id, run_id));
}

pub(super) fn bot_of(record: &TerminalRecord) -> Option<BotId> {
    record
        .labels
        .get(SHEEPS_MARKER)
        .filter(|value| value.as_str() == "true")?;
    if let Some(id) = record
        .labels
        .get(BOT_LABEL)
        .and_then(|value| BotId::parse(value).ok())
    {
        return Some(id);
    }
    let raw = record
        .labels
        .get(BOT_NAME_LABEL)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())?;
    if let Ok(id) = BotId::parse(raw) {
        return Some(id);
    }
    Some(fallback_bot_id(raw))
}

fn fallback_bot_id(name: &str) -> BotId {
    let mut hasher = Sha256::new();
    hasher.update(b"sheeps.bot:");
    hasher.update(name.as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    BotId::from_ulid(ulid::Ulid::from_bytes(bytes))
}

pub(super) fn run_of(record: &TerminalRecord) -> Option<RunId> {
    record
        .labels
        .get(RUN_LABEL)
        .and_then(|value| RunId::parse(value).ok())
}

fn short_name(bot_id: BotId) -> String {
    let raw = bot_id.to_string();
    let tail: String = raw.chars().rev().take(4).collect();
    let tail: String = tail.chars().rev().collect();
    format!("sheep-{}", tail.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sheeps_herdr::{ProgramStatus, TerminalRef, TerminalStatus};

    fn record(bot: &str, run: &str, created_ms: u64) -> TerminalRecord {
        TerminalRecord {
            terminal: TerminalRef::local("core-1", format!("t-{bot}")),
            state: TerminalState::Live,
            state_word: "live".into(),
            status: Some(ProgramStatus {
                state: TerminalStatus::Working,
                word: "working".into(),
                kind: None,
                msg: None,
                app: None,
                progress: None,
                title: None,
            }),
            records: BTreeMap::new(),
            reported: true,
            turn: 1,
            parent: None,
            labels: BTreeMap::from([
                (SHEEPS_MARKER.into(), "true".into()),
                (BOT_LABEL.into(), bot.into()),
                (RUN_LABEL.into(), run.into()),
                (ATTEMPT_LABEL.into(), "1".into()),
                (PROVIDER_LABEL.into(), "opencode".into()),
                (WORKSPACE_LABEL.into(), "/home/luis/dev/sheeps".into()),
                (TASK_LABEL.into(), "review auth".into()),
            ]),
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

    fn registered_bot(
        bot_id: BotId,
        name: &str,
        role: Option<&str>,
        provider: Option<&str>,
        workspace: Option<&str>,
    ) -> BotRecord {
        BotRecord {
            bot_id,
            name: name.into(),
            role: role.map(str::to_owned),
            provider: provider.map(str::to_owned),
            workspace: workspace.map(str::to_owned),
            policy_version: None,
            archived_at_ms: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        }
    }

    #[test]
    fn projects_real_terminals_into_bots_and_workspaces() {
        let bot = BotId::parse("01K46SHEEPS000000000000001").unwrap();
        let run = RunId::parse("01K46SHEEPS000000000000002").unwrap();
        let records = vec![record(&bot.to_string(), &run.to_string(), 1_000)];
        let known = Arc::new(Mutex::new(HashMap::new()));
        let snapshot = project(&records, &known, 2_500);
        assert_eq!(snapshot.bots.len(), 1);
        assert_eq!(snapshot.bots[0].name, "sheep-0001");
        assert_eq!(snapshot.bots[0].status, BotStatus::Working);
        assert_eq!(snapshot.bots[0].elapsed, Duration::from_millis(1_500));
        assert_eq!(snapshot.workspaces.len(), 1);
        assert_eq!(snapshot.workspaces[0].threads[0].bot_ids, vec![bot]);
    }

    #[test]
    fn zero_exit_is_not_success_without_verification() {
        let bot = BotId::parse("01K46SHEEPS000000000000001").unwrap();
        let run = RunId::parse("01K46SHEEPS000000000000002").unwrap();
        let mut finished = record(&bot.to_string(), &run.to_string(), 1_000);
        finished.state = TerminalState::Finished;
        finished.exit_code = Some(0);
        finished.finished_ms = Some(4_000);
        assert_eq!(bot_status(&finished), BotStatus::Done);
        finished.exit_code = Some(2);
        assert_eq!(bot_status(&finished), BotStatus::Failed);
    }

    #[test]
    fn binding_uses_canonical_labels() {
        let bot = BotId::parse("01K46SHEEPS000000000000001").unwrap();
        let run = RunId::parse("01K46SHEEPS000000000000002").unwrap();
        let binding = binding_from_record(&record(&bot.to_string(), &run.to_string(), 1)).unwrap();
        assert_eq!(binding.run_id, run);
        assert_eq!(binding.provider, "opencode");
        assert_eq!(binding.workspace, "/home/luis/dev/sheeps");
        assert!(binding.terminal_id.contains("t-"));
    }

    #[test]
    fn projects_registered_bots_without_live_terminals_as_idle() {
        let bot = BotId::parse("01K46SHEEPS000000000000010").unwrap();
        let registered = vec![registered_bot(
            bot,
            "luna",
            Some("code review"),
            Some("claude"),
            Some("/home/luis/dev/sheeps"),
        )];
        let known = Arc::new(Mutex::new(HashMap::new()));
        let snapshot = project_with_registered(&[], &registered, &known, 2_500);
        assert_eq!(snapshot.bots.len(), 1);
        assert_eq!(snapshot.bots[0].id, bot);
        assert_eq!(snapshot.bots[0].name, "luna");
        assert_eq!(snapshot.bots[0].provider, "claude");
        assert_eq!(snapshot.bots[0].workspace, "/home/luis/dev/sheeps");
        assert_eq!(snapshot.bots[0].status, BotStatus::Idle);
        assert_eq!(snapshot.bots[0].task, "code review");
        assert!(snapshot.bots[0].run_id.is_none());
        assert_eq!(snapshot.workspaces.len(), 1);
        assert_eq!(snapshot.workspaces[0].bot_ids, vec![bot]);
    }

    #[test]
    fn merges_live_terminal_with_registered_bot_without_duplicating() {
        let live_id = BotId::parse("01K46SHEEPS000000000000011").unwrap();
        let idle_id = BotId::parse("01K46SHEEPS000000000000012").unwrap();
        let run = RunId::parse("01K46SHEEPS000000000000013").unwrap();
        let records = vec![record(&live_id.to_string(), &run.to_string(), 1_000)];
        let registered = vec![
            registered_bot(
                live_id,
                "stella",
                Some("backend"),
                Some("codex"),
                Some("/home/luis/dev/sheeps"),
            ),
            registered_bot(idle_id, "clara", None, Some("gemini"), None),
        ];
        let known = Arc::new(Mutex::new(HashMap::new()));
        let snapshot = project_with_registered(&records, &registered, &known, 2_500);
        assert_eq!(snapshot.bots.len(), 2);
        // Working ranks before Idle.
        assert_eq!(snapshot.bots[0].id, live_id);
        assert_eq!(snapshot.bots[0].name, "stella");
        assert_eq!(snapshot.bots[0].status, BotStatus::Working);
        assert_eq!(snapshot.bots[0].run_id, Some(run));
        assert_eq!(snapshot.bots[1].id, idle_id);
        assert_eq!(snapshot.bots[1].name, "clara");
        assert_eq!(snapshot.bots[1].status, BotStatus::Idle);
        assert_eq!(snapshot.bots[1].workspace, "default");
        assert_eq!(snapshot.bots[1].task, "idle");
    }

    #[test]
    fn read_registered_bots_reads_active_only_from_store() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("state.sqlite3");
        assert!(read_registered_bots(Some(&path)).is_empty());

        let active_id = BotId::parse("01K46SHEEPS000000000000020").unwrap();
        let archived_id = BotId::parse("01K46SHEEPS000000000000021").unwrap();
        let mut store = sheeps_store::Store::open(&path).expect("open store");
        store
            .create_bot(sheeps_store::NewBot {
                bot_id: active_id,
                name: "flora".into(),
                role: Some("qa".into()),
                provider: Some("codex".into()),
                workspace: Some("/repo".into()),
                policy_version: None,
                created_at_ms: 1_000,
            })
            .expect("create active");
        store
            .create_bot(sheeps_store::NewBot {
                bot_id: archived_id,
                name: "old".into(),
                role: None,
                provider: None,
                workspace: None,
                policy_version: None,
                created_at_ms: 1_001,
            })
            .expect("create archived");
        store.archive_bot(archived_id, 2_000).expect("archive");
        drop(store);

        let bots = read_registered_bots(Some(&path));
        assert_eq!(bots.len(), 1);
        assert_eq!(bots[0].bot_id, active_id);
        assert_eq!(bots[0].name, "flora");
    }
}
