//! TUI view models.
//!
//! These types are deliberately independent of the domain and of JSON-RPC.
//! The runtime service produces `Snapshot`s; the TUI does not know SQLite,
//! `herdr-core` or the way a terminal was created. No demo data is
//! fabricated outside `#[cfg(test)]`.

use std::collections::HashSet;
use std::time::Duration;

#[path = "panels.rs"]
pub(crate) mod panels;

pub use sheeps_core::ids::{BotId, RunId};
pub use sheeps_core::model::RunState;
#[cfg(test)]
use sheeps_core::ports::{IdGenerator, UlidIdGenerator};

/// Default name of the capataz that leads the herd. It is a decorative character of the
/// empty-state/onboarding, never an invented bot or terminal.
pub const DEFAULT_FOREMAN_NAME: &str = "bento";

/// Presentation state. `Done` means ready/not seen, never success.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotStatus {
    Working,
    Blocked,
    Done,
    Idle,
    Failed,
    Preparing,
    Unknown,
}

impl BotStatus {
    pub const ALL: [Self; 7] = [
        Self::Working,
        Self::Blocked,
        Self::Done,
        Self::Idle,
        Self::Failed,
        Self::Preparing,
        Self::Unknown,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Blocked => "needs you",
            Self::Done => "ready for review",
            Self::Idle => "grazing",
            Self::Failed => "needs help",
            Self::Preparing => "preparing",
            Self::Unknown => "unknown",
        }
    }

    pub fn marker(self, unicode: bool) -> &'static str {
        match (self, unicode) {
            (Self::Working, true) => "●",
            (Self::Blocked, true) => "!",
            (Self::Done, true) => "✓",
            (Self::Idle, true) => "z",
            (Self::Failed, true) => "×",
            (Self::Preparing, true) => "◌",
            (Self::Unknown, _) => "?",
            (Self::Working, false) => "*",
            (Self::Blocked, false) => "!",
            (Self::Done, false) => "+",
            (Self::Idle, false) => "z",
            (Self::Failed, false) => "x",
            (Self::Preparing, false) => "~",
        }
    }

    pub fn from_run(state: RunState, stale: bool, acceptance_verified: bool) -> Self {
        if stale {
            Self::Unknown
        } else {
            match state {
                RunState::Running => Self::Working,
                RunState::WaitingApproval | RunState::BlockedHuman => Self::Blocked,
                RunState::NeedsReview => Self::Done,
                RunState::Succeeded if acceptance_verified => Self::Done,
                RunState::Succeeded => Self::Unknown,
                RunState::Failed => Self::Failed,
                RunState::Queued | RunState::Provisioning | RunState::Starting => Self::Preparing,
                RunState::Cancelled => Self::Idle,
                RunState::Unknown => Self::Unknown,
            }
        }
    }

    /// `idle`/`done` from the Core are not success; only `NeedsReview` or
    /// `Succeeded` **with verified criteria** reach `Done`.
    pub fn from_terminal(
        status: sheeps_herdr::TerminalStatus,
        acceptance_verified: bool,
        stale: bool,
    ) -> Self {
        use sheeps_herdr::TerminalStatus;
        if stale {
            return Self::Unknown;
        }
        match status {
            TerminalStatus::Working => Self::Working,
            TerminalStatus::Blocked => Self::Blocked,
            TerminalStatus::Done if acceptance_verified => Self::Done,
            TerminalStatus::Idle | TerminalStatus::Done => Self::Unknown,
            TerminalStatus::Error => Self::Failed,
            TerminalStatus::Unknown => Self::Unknown,
        }
    }

    pub fn rank(self) -> u8 {
        match self {
            Self::Blocked => 0,
            Self::Done => 1,
            Self::Working => 2,
            Self::Failed => 3,
            Self::Preparing => 4,
            Self::Idle => 5,
            Self::Unknown => 6,
        }
    }

    pub fn header_message(self, name: &str) -> String {
        let name = name.to_lowercase();
        match self {
            Self::Working => format!("{name} is working."),
            Self::Blocked => format!("{name} needs you."),
            Self::Done => format!("{name} finished. review the result."),
            Self::Idle => format!("{name} is resting."),
            Self::Failed => format!("{name} hit a problem."),
            Self::Preparing => format!("{name} is preparing the environment."),
            Self::Unknown => format!("{name}: unknown state; reconnecting…"),
        }
    }
}

pub fn aggregate_status(statuses: impl IntoIterator<Item = BotStatus>) -> BotStatus {
    statuses
        .into_iter()
        .min_by_key(|status| status.rank())
        .unwrap_or(BotStatus::Idle)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NodeId {
    Workspace(String),
    Thread { workspace: String, thread: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SidebarSection {
    Workspaces,
    Private,
}

impl SidebarSection {
    pub fn toggle(&mut self) {
        *self = match self {
            Self::Workspaces => Self::Private,
            Self::Private => Self::Workspaces,
        };
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Accessory {
    None,
    Bow,
    Crown,
    Flower,
    Headphones,
    TopHat,
    WitchHat,
}

impl Accessory {
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Bow => "bow",
            Self::Crown => "crown",
            Self::Flower => "flower",
            Self::Headphones => "headphones",
            Self::TopHat => "top hat",
            Self::WitchHat => "witch hat",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Navigate,
    Observe,
    Attach,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    None,
    AppMenu,
    Palette,
    Search,
    Goto,
    Help,
    Menu,
    Approval,
    Quit,
    Settings,
    About,
    Integrations,
    /// Full-screen pasture view of the flock (see `canvas`).
    Canvas,
    Capataz,
    Accounts,
    Memory,
}

/// Why the TUI loop ended. Detach only closes the TUI; quit explicitly stops
/// the runtime and its agents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitAction {
    Detach,
    Quit,
}

#[derive(Debug, Clone)]
pub struct BotView {
    pub id: BotId,
    pub name: String,
    pub provider: String,
    pub workspace: String,
    pub status: BotStatus,
    pub task: String,
    pub elapsed: Duration,
    pub accessory: Accessory,
    pub unread: bool,
    pub seen: bool,
    pub run_id: Option<RunId>,
    pub cost_usd: f64,
    pub acceptance_criteria: Vec<String>,
    /// Pending approval coming from the runtime; `None` when there is no decision to make.
    pub approval: Option<super::runtime::Approval>,
}

#[derive(Debug, Clone)]
pub struct ThreadView {
    /// Presentation grouping; it is not a new canonical entity.
    pub workspace: String,
    pub id: String,
    pub name: String,
    pub kind: ThreadKind,
    pub expanded: bool,
    pub bot_ids: Vec<BotId>,
    pub unread: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadKind {
    Channel,
    Private,
}

#[derive(Debug, Clone)]
pub struct WorkspaceView {
    pub workspace: String,
    pub name: String,
    pub path: String,
    pub expanded: bool,
    pub threads: Vec<ThreadView>,
    pub bot_ids: Vec<BotId>,
}

/// Authoritative source already aggregated for the view.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub workspaces: Vec<WorkspaceView>,
    pub bots: Vec<BotView>,
    pub connection: ConnectionState,
}

impl Snapshot {
    /// Honest state before any read from the real runtime.
    pub fn empty() -> Self {
        Self {
            workspaces: Vec::new(),
            bots: Vec::new(),
            connection: ConnectionState::Unavailable,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Connected,
    Reconnecting,
    LostEvents,
    Unavailable,
}

impl ConnectionState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Connected => "core connected",
            Self::Reconnecting => "reconnecting",
            Self::LostEvents => "lost events · reconciling",
            Self::Unavailable => "runtime unavailable",
        }
    }
}

pub fn greeting(hour: u32) -> &'static str {
    match hour {
        5..=11 => "good morning",
        12..=17 => "good afternoon",
        _ => "good evening",
    }
}

pub fn local_hour() -> u32 {
    // Local time directly from the system time zone, without a subprocess: the fork/exec of
    // `date` was the largest startup cost of the TUI and ran on every open.
    if let Ok(now) = time::OffsetDateTime::now_local() {
        return u32::from(now.hour());
    }
    hour_via_date()
}

/// Rare fallback when the time zone is indeterminate (e.g. invalid `TZ`).
fn hour_via_date() -> u32 {
    // `date +%H` uses the local time zone without introducing a time dependency.
    std::process::Command::new("date")
        .arg("+%H")
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(12)
}

/// Generates a fixture run ID through the canonical identity port.
#[cfg(test)]
pub(crate) fn next_run_id() -> RunId {
    let mut ids = UlidIdGenerator;
    ids.run_id().expect("ULID generator")
}

#[cfg(test)]
pub fn mock_snapshot(selected: Option<BotId>) -> Snapshot {
    let ids = [
        BotId::parse("01K46SHEEPS000000000000001").expect("id mock"),
        BotId::parse("01K46SHEEPS000000000000002").expect("id mock"),
        BotId::parse("01K46SHEEPS000000000000003").expect("id mock"),
        BotId::parse("01K46SHEEPS000000000000004").expect("id mock"),
        BotId::parse("01K46SHEEPS000000000000005").expect("id mock"),
        BotId::parse("01K46SHEEPS000000000000006").expect("id mock"),
    ];
    let selected = selected.unwrap_or(ids[0]);
    let mut bots: Vec<_> = vec![
        bot(
            ids[0],
            "Mimosa",
            BotStatus::Working,
            "reviewing auth",
            Duration::from_secs(132),
            Accessory::Bow,
            "opencode",
        ),
        bot(
            ids[1],
            "Pudim",
            BotStatus::Blocked,
            "deploy approval",
            Duration::from_secs(58),
            Accessory::Flower,
            "codex",
        ),
        bot(
            ids[2],
            "Canela",
            BotStatus::Done,
            "integration tests",
            Duration::from_secs(421),
            Accessory::Crown,
            "opencode",
        ),
        bot(
            ids[3],
            "Nuvem",
            BotStatus::Idle,
            "no active task",
            Duration::ZERO,
            Accessory::Headphones,
            "claude",
        ),
        bot(
            ids[4],
            "Bolota",
            BotStatus::Unknown,
            "lost signal",
            Duration::ZERO,
            Accessory::TopHat,
            "opencode",
        ),
        bot(
            ids[5],
            "Amora",
            BotStatus::Preparing,
            "preparing sandbox",
            Duration::from_secs(9),
            Accessory::WitchHat,
            "codex",
        ),
    ]
    .into_iter()
    .map(|mut value| {
        value.seen = value.id == selected;
        value
    })
    .collect();
    let mut run_ids = std::collections::HashSet::new();
    for bot in &mut bots {
        let run_id = bot.run_id.get_or_insert_with(next_run_id);
        assert!(
            run_ids.insert(*run_id),
            "each mock bot must have a unique run"
        );
    }

    Snapshot {
        bots,
        connection: ConnectionState::Connected,
        workspaces: vec![
            WorkspaceView {
                workspace: "ws-sheeps".into(),
                name: "sheeps".into(),
                path: "~/dev/sheeps".into(),
                expanded: true,
                threads: vec![
                    ThreadView {
                        workspace: "ws-sheeps".into(),
                        id: "review".into(),
                        name: "review".into(),
                        kind: ThreadKind::Channel,
                        expanded: true,
                        bot_ids: vec![ids[0]],
                        unread: 1,
                    },
                    ThreadView {
                        workspace: "ws-sheeps".into(),
                        id: "general".into(),
                        name: "general".into(),
                        kind: ThreadKind::Channel,
                        expanded: true,
                        bot_ids: vec![ids[1], ids[5]],
                        unread: 1,
                    },
                    ThreadView {
                        workspace: "ws-sheeps".into(),
                        id: "infra".into(),
                        name: "infra".into(),
                        kind: ThreadKind::Channel,
                        expanded: true,
                        bot_ids: vec![ids[4]],
                        unread: 0,
                    },
                ],
                bot_ids: vec![ids[0], ids[1], ids[2], ids[4], ids[5]],
            },
            WorkspaceView {
                workspace: "ws-labs".into(),
                name: "labs".into(),
                path: "~/dev/labs".into(),
                expanded: true,
                threads: vec![ThreadView {
                    workspace: "ws-labs".into(),
                    id: "experiments".into(),
                    name: "experiments".into(),
                    kind: ThreadKind::Channel,
                    expanded: true,
                    bot_ids: vec![ids[3]],
                    unread: 0,
                }],
                bot_ids: vec![ids[3]],
            },
        ],
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn bot(
    id: BotId,
    name: &str,
    status: BotStatus,
    task: &str,
    elapsed: Duration,
    accessory: Accessory,
    provider: &str,
) -> BotView {
    BotView {
        id,
        name: name.into(),
        provider: provider.into(),
        workspace: "sheeps".into(),
        status,
        task: task.into(),
        elapsed,
        accessory,
        unread: matches!(status, BotStatus::Blocked | BotStatus::Done),
        seen: false,
        run_id: Some(next_run_id()),
        cost_usd: 0.12,
        acceptance_criteria: vec!["tests pass".into(), "diff reviewed".into()],
        approval: (status == BotStatus::Blocked).then(|| super::runtime::Approval {
            id: "apr_fixture_deploy".into(),
            action: "publish image sheeps:latest (fixture)".into(),
            destination: "ghcr.io / test environment".into(),
            payload: "{\"tag\":\"latest\",\"dry_run\":true}".into(),
            expires_in: Duration::from_secs(184),
        }),
    }
}

/// Unique IDs, in presentation order, for keyboard selection.
pub fn visible_bot_ids(snapshot: &Snapshot) -> Vec<BotId> {
    let mut seen = HashSet::new();
    snapshot
        .workspaces
        .iter()
        .filter(|workspace| workspace.expanded)
        .flat_map(|workspace| {
            workspace
                .threads
                .iter()
                .filter(|thread| thread.expanded)
                .flat_map(|thread| thread.bot_ids.iter().copied())
        })
        .chain(snapshot.bots.iter().map(|bot| bot.id))
        .filter(|id| seen.insert(*id))
        .collect()
}

pub fn workspace_status(snapshot: &Snapshot, workspace: &WorkspaceView) -> BotStatus {
    let ids: HashSet<_> = workspace.bot_ids.iter().copied().collect();
    aggregate_status(
        snapshot
            .bots
            .iter()
            .filter(|bot| ids.contains(&bot.id))
            .map(|bot| bot.status),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greeting_respects_day_ranges() {
        assert_eq!(greeting(5), "good morning");
        assert_eq!(greeting(11), "good morning");
        assert_eq!(greeting(12), "good afternoon");
        assert_eq!(greeting(17), "good afternoon");
        assert_eq!(greeting(18), "good evening");
        assert_eq!(greeting(3), "good evening");
    }

    #[test]
    fn aggregation_prioritizes_block_before_done() {
        assert_eq!(
            aggregate_status([BotStatus::Working, BotStatus::Blocked, BotStatus::Done]),
            BotStatus::Blocked
        );
        assert_eq!(
            aggregate_status([BotStatus::Idle, BotStatus::Done, BotStatus::Unknown]),
            BotStatus::Done
        );
        assert_eq!(
            aggregate_status([BotStatus::Idle, BotStatus::Unknown]),
            BotStatus::Idle
        );
    }

    #[test]
    fn core_idle_and_done_are_not_success() {
        use sheeps_herdr::TerminalStatus;
        assert_eq!(
            BotStatus::from_terminal(TerminalStatus::Idle, true, false),
            BotStatus::Unknown
        );
        assert_eq!(
            BotStatus::from_terminal(TerminalStatus::Done, false, false),
            BotStatus::Unknown
        );
        assert_eq!(
            BotStatus::from_terminal(TerminalStatus::Done, true, false),
            BotStatus::Done
        );
    }

    #[test]
    fn from_run_requires_acceptance_for_succeeded() {
        assert_eq!(
            BotStatus::from_run(RunState::Running, true, false),
            BotStatus::Unknown
        );
        assert_eq!(
            BotStatus::from_run(RunState::Succeeded, false, false),
            BotStatus::Unknown
        );
        assert_eq!(
            BotStatus::from_run(RunState::Succeeded, false, true),
            BotStatus::Done
        );
    }
}
