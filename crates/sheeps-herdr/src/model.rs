//! Domain models exposed by the Herdr port.
//!
//! The types preserve Core facts; they do not infer success, approval or completion.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::HerdrError;

/// Durable reference to a terminal.
///
/// `terminal_id` is the Core's local ID (`t7`). For remote machines,
/// `machine_id` is the permanent ID; the current alias is resolved by the client.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TerminalRef {
    /// Permanent ID of the aggregating Core.
    pub core_id: String,
    /// Permanent ID of the remote machine; `None` for the local Core.
    pub machine_id: Option<String>,
    /// Local ID returned by the Core.
    pub terminal_id: String,
}

impl TerminalRef {
    /// Creates a local reference.
    pub fn local(core_id: impl Into<String>, terminal_id: impl Into<String>) -> Self {
        Self {
            core_id: core_id.into(),
            machine_id: None,
            terminal_id: terminal_id.into(),
        }
    }

    /// Creates a remote reference.
    pub fn remote(
        core_id: impl Into<String>,
        machine_id: impl Into<String>,
        terminal_id: impl Into<String>,
    ) -> Self {
        Self {
            core_id: core_id.into(),
            machine_id: Some(machine_id.into()),
            terminal_id: terminal_id.into(),
        }
    }

    /// Volatile address for a call to the Core.
    pub fn address(&self, machine_alias: Option<&str>) -> String {
        match (&self.machine_id, machine_alias) {
            (Some(_), Some(alias)) => format!("{alias}/{}", self.terminal_id),
            _ => self.terminal_id.clone(),
        }
    }

    /// Stable form for diagnostics, without depending on the alias.
    pub fn as_display(&self) -> String {
        match &self.machine_id {
            Some(machine) => format!("{}/{}@{}", self.core_id, machine, self.terminal_id),
            None => format!("{}/{}", self.core_id, self.terminal_id),
        }
    }

    pub(crate) fn validate(&self) -> Result<(), HerdrError> {
        if self.core_id.trim().is_empty() || self.terminal_id.trim().is_empty() {
            return Err(HerdrError::InvalidParams(
                "TerminalRef requires non-empty core_id and terminal_id".into(),
            ));
        }
        if self
            .machine_id
            .as_ref()
            .is_some_and(|machine| machine.trim().is_empty())
        {
            return Err(HerdrError::InvalidParams(
                "machine_id cannot be empty".into(),
            ));
        }
        Ok(())
    }
}

impl fmt::Display for TerminalRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_display())
    }
}

/// State of the terminal record, not of the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TerminalState {
    /// Live program, including a recovery shell not yet started.
    Live,
    /// Program ended.
    Finished,
    /// Unknown word from the Core.
    #[default]
    Unknown,
}

/// Semantic status reported by the program via OSC 7501.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TerminalStatus {
    /// Missing or unknown word.
    #[default]
    Unknown,
    /// Program waiting; not success.
    Idle,
    /// Program working.
    Working,
    /// Program blocked.
    Blocked,
    /// Result ready for inspection; not success.
    Done,
    /// Error reported by the program.
    Error,
}

impl TerminalStatus {
    /// Converts the OSC 7501 word without inventing a classification.
    pub fn from_word(word: &str) -> Self {
        match word {
            "idle" => Self::Idle,
            "working" => Self::Working,
            "blocked" => Self::Blocked,
            "done" => Self::Done,
            "error" => Self::Error,
            _ => Self::Unknown,
        }
    }

    /// Canonical word, when known.
    pub fn as_word(self) -> Option<&'static str> {
        match self {
            Self::Idle => Some("idle"),
            Self::Working => Some("working"),
            Self::Blocked => Some("blocked"),
            Self::Done => Some("done"),
            Self::Error => Some("error"),
            Self::Unknown => None,
        }
    }
}

/// Classification of a `blocked` status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlockedKind {
    /// Provider permission.
    Permission,
    /// Question to the human.
    Question,
    /// Authentication required.
    Auth,
    /// Classification missing or unknown.
    Unknown,
}

impl BlockedKind {
    /// Converts `kind` without inferring from the message.
    pub fn from_word(word: Option<&str>) -> Self {
        match word {
            Some("permission") => Self::Permission,
            Some("question") => Self::Question,
            Some("auth") => Self::Auth,
            _ => Self::Unknown,
        }
    }
}

/// An OSC 7501 record, preserving the original word.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramStatus {
    /// Classified state; `Unknown` for new words.
    pub state: TerminalStatus,
    /// Exact word sent by the program.
    pub word: String,
    /// Block classification, when present.
    pub kind: Option<BlockedKind>,
    /// Program message.
    pub msg: Option<String>,
    /// Application that reported it.
    pub app: Option<String>,
    /// Progress from 0 to 100, when reported.
    pub progress: Option<u8>,
    /// Record title.
    pub title: Option<String>,
}

/// Foreground process of the terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForegroundProcess {
    /// PID of the group leader.
    pub pid: u32,
    /// Process name.
    pub name: String,
    ///argv observed.
    pub argv: Vec<String>,
    /// Current directory resolved by the OS.
    pub cwd: String,
}

/// Full record of a terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalRecord {
    /// Durable reference.
    pub terminal: TerminalRef,
    /// Record state.
    pub state: TerminalState,
    /// Original word of `state`, for forward compatibility.
    pub state_word: String,
    /// Root OSC 7501 status.
    pub status: Option<ProgramStatus>,
    /// Other OSC 7501 records by ID.
    pub records: BTreeMap<String, ProgramStatus>,
    /// Whether the program has reported any status.
    pub reported: bool,
    /// Core turn counter.
    pub turn: u64,
    /// Parent, when present.
    pub parent: Option<TerminalRef>,
    /// Current labels; the map is complete.
    pub labels: BTreeMap<String, String>,
    /// UX name, never an identity.
    pub name: Option<String>,
    /// Current title.
    pub title: String,
    /// Reason for ending, loss or pending state.
    pub reason: Option<String>,
    /// Exit code, when available.
    pub exit_code: Option<i32>,
    /// Unix signal, when available.
    pub signal: Option<i32>,
    /// Program PID, when alive.
    pub pid: Option<u32>,
    /// Observed foreground.
    pub foreground: Option<ForegroundProcess>,
    /// Recovers with a new shell after loss; does not resume the task.
    pub keep: bool,
    /// Current dimensions.
    pub cols: u16,
    /// Current dimensions.
    pub rows: u16,
    /// Creation in milliseconds since the epoch.
    pub created_ms: u64,
    /// End in milliseconds since the epoch.
    pub finished_ms: Option<u64>,
    /// Last status change in milliseconds since the epoch.
    pub status_ms: Option<u64>,
    /// `exact` or `inexact` after a Core crash.
    pub screen: String,
    /// Initial argv.
    pub argv: Vec<String>,
    /// Initial directory.
    pub cwd: String,
}

impl TerminalRecord {
    /// Durable reference of the record.
    pub fn terminal_ref(&self) -> &TerminalRef {
        &self.terminal
    }

    /// Whether the program is alive (including a pending recovery).
    pub fn is_live(&self) -> bool {
        self.state == TerminalState::Live
    }

    /// Whether the initial spawn is still pending.
    pub fn is_spawn_pending(&self) -> bool {
        self.reason.as_deref() == Some("spawn_pending")
    }

    /// Whether all labels of the filter are present.
    pub fn matches_labels(&self, labels: &BTreeMap<String, String>) -> bool {
        labels
            .iter()
            .all(|(key, value)| self.labels.get(key) == Some(value))
    }
}

/// Explicit and deterministic initial size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSize {
    /// Columns, at least 1.
    pub cols: u16,
    /// Rows, at least 1.
    pub rows: u16,
}

impl TerminalSize {
    /// Default Sheeps size, without depending on the Core's headless default.
    pub const DEFAULT: Self = Self {
        cols: 120,
        rows: 40,
    };

    /// Validates dimensions.
    pub fn validate(&self) -> Result<(), HerdrError> {
        if self.cols == 0 || self.rows == 0 {
            return Err(HerdrError::InvalidParams(
                "initial dimensions must be greater than zero".into(),
            ));
        }
        Ok(())
    }
}

impl Default for TerminalSize {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Listing filter. The Core requires all labels.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TerminalFilter {
    /// Required labels.
    pub labels: BTreeMap<String, String>,
    /// Include ended terminals.
    pub include_finished: bool,
}

impl TerminalFilter {
    /// Canonical Sheeps terminal filter.
    pub fn sheeps(herd_id: &str) -> Self {
        Self {
            labels: BTreeMap::from([
                ("sheeps".into(), "true".into()),
                ("sheeps.herd".into(), herd_id.into()),
            ]),
            include_finished: false,
        }
    }
}

/// View of a remote machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineView {
    /// Permanent ID of the remote Core.
    pub id: String,
    /// Current alias, volatile.
    pub name: String,
    /// Advertised hostname.
    pub host: String,
    /// `hc` version when seen.
    pub version: String,
    /// Connection state.
    pub state: String,
    /// SSH target or `via` command.
    pub target: String,
    /// Remote session.
    pub session: Option<String>,
    /// Temporary-machine marker; does not destroy it.
    pub temporary: bool,
    /// Whether `target` is a provider command.
    pub via: bool,
    /// Reason for unavailability.
    pub why: Option<String>,
    /// Since when it has been disconnected, in ms since the epoch.
    pub since_ms: Option<u64>,
    /// Protection against logout, when known.
    pub keeps_running_after_logout: Option<bool>,
    /// Remote linger user.
    pub logout_linger_user: Option<String>,
}

/// Authoritative snapshot of terminals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSnapshot {
    /// Terminals returned by the Core.
    pub terminals: Vec<TerminalRecord>,
    /// Ended terminals omitted by the filter.
    pub hidden_finished: u64,
    /// Aggregated machines and their current aliases.
    pub machines: Vec<MachineView>,
}

impl TerminalSnapshot {
    /// Replaces the alias map from this snapshot.
    pub fn machine_aliases(&self) -> BTreeMap<String, String> {
        self.machines
            .iter()
            .map(|machine| (machine.id.clone(), machine.name.clone()))
            .collect()
    }
}

/// Terminal creation request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnRequest {
    /// Explicit program and arguments; never `sh -c` by default.
    pub argv: Vec<String>,
    /// Working directory.
    pub cwd: Option<std::path::PathBuf>,
    /// Environment overrides of the run.
    pub environment: BTreeMap<String, String>,
    /// Labels applied atomically in `terminal.run`.
    pub labels: BTreeMap<String, String>,
    /// Explicit parent; `None` creates a root without a parent.
    pub parent: Option<TerminalRef>,
    /// Keep the recovery shell after loss.
    pub keep: bool,
    /// Initial size.
    pub size: TerminalSize,
    /// Permanent ID of the target machine; `None` uses the local Core.
    pub machine_id: Option<String>,
    /// Optional UX name.
    pub name: Option<String>,
    /// Child may survive the parent.
    pub outlive_parent: bool,
}

impl SpawnRequest {
    /// Creates a root request with deterministic size.
    pub fn root(argv: Vec<String>, labels: BTreeMap<String, String>) -> Self {
        Self {
            argv,
            cwd: None,
            environment: BTreeMap::new(),
            labels,
            parent: None,
            keep: false,
            size: TerminalSize::DEFAULT,
            machine_id: None,
            name: None,
            outlive_parent: false,
        }
    }

    pub(crate) fn validate(&self) -> Result<(), HerdrError> {
        if self.argv.is_empty() || self.argv[0].trim().is_empty() {
            return Err(HerdrError::InvalidParams(
                "spawn requires a non-empty argv".into(),
            ));
        }
        self.size.validate()?;
        LabelPatch::from(self.labels.clone()).validate()?;
        if let Some(parent) = &self.parent {
            parent.validate()?;
        }
        if let Some(machine_id) = &self.machine_id {
            if machine_id.trim().is_empty() {
                return Err(HerdrError::InvalidParams(
                    "machine_id cannot be empty".into(),
                ));
            }
        }
        if let Some(cwd) = &self.cwd {
            if cwd.to_str().is_none() {
                return Err(HerdrError::InvalidParams(
                    "cwd must be UTF-8 for JSON-RPC".into(),
                ));
            }
        }
        if let Some(name) = &self.name {
            let valid = !name.is_empty()
                && name.len() <= 32
                && name.bytes().all(|byte| {
                    byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_.".contains(&byte)
                });
            if !valid {
                return Err(HerdrError::InvalidParams(
                    "name must have 1..32 characters a-z, 0-9, - _ .".into(),
                ));
            }
        }
        Ok(())
    }
}

/// Input send request. `force` is not exposed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendRequest {
    /// Target terminal.
    pub terminal: TerminalRef,
    /// Full text; the Core pastes and sends Enter.
    pub text: String,
    /// Opaque and stable caller to correlate wait.
    pub caller: Option<String>,
    /// Only sends if the exact status is this one.
    pub if_status: Option<TerminalStatus>,
}

/// Result of sending input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendOutcome {
    /// Turn in which the text entered.
    pub turn: u64,
    /// Exact status at the time of sending.
    pub status: Option<String>,
    /// `Some(true/false)` when observed; `None` does not prove success.
    pub started: Option<bool>,
}

/// Read request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadRequest {
    /// Target terminal.
    pub terminal: TerminalRef,
    /// History lines above the screen.
    pub lines: u64,
    /// Opaque caller for correlation.
    pub caller: Option<String>,
}

impl ReadRequest {
    /// Screen read without history.
    pub fn screen(terminal: TerminalRef) -> Self {
        Self {
            terminal,
            lines: 0,
            caller: None,
        }
    }
}

/// A read may be partial; `text` is not an authoritative transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalRead {
    /// Observed text.
    pub text: String,
    /// Whether everything requested is present.
    pub complete: bool,
    /// `screen`, `history` or `stitched`.
    pub how: String,
    /// Why only the screen was read.
    pub why: Option<String>,
}

/// Wait request. There is no `after_turn` in the Core protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitRequest {
    /// Target terminal.
    pub terminal: TerminalRef,
    /// Stable caller, the same one used in `send`.
    pub caller: String,
    /// Core check-in timeout, in seconds.
    pub timeout: Duration,
    /// Output text that ends the wait.
    pub output: Option<String>,
    /// Wait for children instead of the terminal.
    pub children: Option<ChildrenMode>,
    /// Expected turn, validated by the client when present.
    pub expected_turn: Option<u64>,
}

impl WaitRequest {
    /// Creates a wait for the sent turn.
    pub fn for_turn(terminal: TerminalRef, caller: String, turn: u64) -> Self {
        Self {
            terminal,
            caller,
            timeout: Duration::from_secs(180),
            output: None,
            children: None,
            expected_turn: Some(turn),
        }
    }
}

/// Wait mode for children.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChildrenMode {
    /// Next notice.
    Any,
    /// Until no child is working.
    All,
}

/// Full result of `terminal.wait`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitOutcome {
    /// Terminal reported by the Core.
    pub terminal: TerminalRef,
    /// `false` on timeout is a check-in, not completion.
    pub ended: bool,
    /// Exact reason returned by the Core.
    pub reason: String,
    /// Correlated turn.
    pub turn: u64,
    /// Exact status at check-in.
    pub status: Option<String>,
    /// Exit code.
    pub exit_code: Option<i32>,
    /// Unix signal.
    pub signal: Option<i32>,
    /// Sender of a message; `None` means a person.
    pub from: Option<String>,
    /// Child results, when requested.
    pub children: Vec<WaitOutcome>,
}

impl WaitOutcome {
    /// Timeout and message are check-ins.
    pub fn is_check_in(&self) -> bool {
        !self.ended || matches!(self.reason.as_str(), "timeout" | "message" | "not_started")
    }
}

/// Label patch; an empty value removes the key.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LabelPatch(pub BTreeMap<String, String>);

impl From<BTreeMap<String, String>> for LabelPatch {
    fn from(value: BTreeMap<String, String>) -> Self {
        Self(value)
    }
}

impl LabelPatch {
    /// Validates keys and values without accepting secrets or line breaks.
    pub fn validate(&self) -> Result<(), HerdrError> {
        for (key, value) in &self.0 {
            validate_label_key(key)?;
            if value.is_empty() {
                if is_ownership_key(key) {
                    return Err(HerdrError::InvalidParams(format!(
                        "ownership label {key} cannot be removed"
                    )));
                }
                continue;
            }
            validate_label_value(key, value)?;
        }
        Ok(())
    }

    /// Applies the patch to a full map.
    pub fn apply(&self, labels: &mut BTreeMap<String, String>) {
        for (key, value) in &self.0 {
            if value.is_empty() {
                labels.remove(key);
            } else {
                labels.insert(key.clone(), value.clone());
            }
        }
    }
}

/// Canonical Sheeps ownership labels.
pub const SHEEPS_MARKER: &str = "sheeps";
pub const HERD_LABEL: &str = "sheeps.herd";
pub const BOT_LABEL: &str = "sheeps.bot_id";
pub const RUN_LABEL: &str = "sheeps.run_id";
pub const ATTEMPT_LABEL: &str = "sheeps.attempt";
pub const SPAWN_LABEL: &str = "sheeps.spawn_id";

const OWNERSHIP_KEYS: &[&str] = &[
    SHEEPS_MARKER,
    HERD_LABEL,
    BOT_LABEL,
    RUN_LABEL,
    ATTEMPT_LABEL,
    SPAWN_LABEL,
];

fn is_ownership_key(key: &str) -> bool {
    OWNERSHIP_KEYS.contains(&key)
}

fn validate_label_key(key: &str) -> Result<(), HerdrError> {
    let valid = !key.is_empty()
        && key.len() <= 64
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte));
    if valid {
        Ok(())
    } else {
        Err(HerdrError::InvalidParams(format!(
            "invalid label key: {key}"
        )))
    }
}

fn validate_label_value(key: &str, value: &str) -> Result<(), HerdrError> {
    if value.len() > 256 || value.chars().any(char::is_control) {
        return Err(HerdrError::InvalidParams(format!(
            "label value {key} exceeds the limit or contains control characters"
        )));
    }
    match key {
        SHEEPS_MARKER if value != "true" => {
            return Err(HerdrError::InvalidParams(
                "sheeps label must be true".into(),
            ));
        }
        BOT_LABEL | RUN_LABEL | SPAWN_LABEL => {
            ulid::Ulid::from_string(value)
                .map_err(|_| HerdrError::InvalidParams(format!("{key} must be a ULID")))?;
        }
        ATTEMPT_LABEL => {
            let attempt: u32 = value.parse().map_err(|_| {
                HerdrError::InvalidParams("sheeps.attempt must be a positive integer".into())
            })?;
            if attempt == 0 {
                return Err(HerdrError::InvalidParams(
                    "sheeps.attempt must be a positive integer".into(),
                ));
            }
        }
        _ => {}
    }
    Ok(())
}

/// Full ownership of a run/attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunOwnership {
    /// Herd.
    pub herd_id: String,
    /// Bot ULID.
    pub bot_id: String,
    /// Run ULID.
    pub run_id: String,
    /// Positive attempt.
    pub attempt: u32,
    /// ULID token for the spawn's local idempotency.
    pub spawn_id: String,
}

impl RunOwnership {
    /// Validates and produces the canonical label map.
    pub fn labels(&self) -> Result<BTreeMap<String, String>, HerdrError> {
        if self.herd_id.trim().is_empty() || self.herd_id.len() > 128 {
            return Err(HerdrError::InvalidParams(
                "herd_id must have 1..128 characters".into(),
            ));
        }
        if self.herd_id.chars().any(char::is_control) {
            return Err(HerdrError::InvalidParams(
                "herd_id cannot contain control characters".into(),
            ));
        }
        let labels = BTreeMap::from([
            (SHEEPS_MARKER.into(), "true".into()),
            (HERD_LABEL.into(), self.herd_id.clone()),
            (BOT_LABEL.into(), self.bot_id.clone()),
            (RUN_LABEL.into(), self.run_id.clone()),
            (ATTEMPT_LABEL.into(), self.attempt.to_string()),
            (SPAWN_LABEL.into(), self.spawn_id.clone()),
        ]);
        LabelPatch::from(labels.clone()).validate()?;
        Ok(labels)
    }

    /// Reads ownership only if all canonical labels exist.
    pub fn from_labels(labels: &BTreeMap<String, String>) -> Result<Option<Self>, HerdrError> {
        let required = [HERD_LABEL, BOT_LABEL, RUN_LABEL, ATTEMPT_LABEL, SPAWN_LABEL];
        if !required.iter().all(|key| labels.contains_key(*key)) {
            return Ok(None);
        }
        let ownership = Self {
            herd_id: labels[HERD_LABEL].clone(),
            bot_id: labels[BOT_LABEL].clone(),
            run_id: labels[RUN_LABEL].clone(),
            attempt: labels[ATTEMPT_LABEL]
                .parse()
                .map_err(|_| HerdrError::Conflict("invalid attempt".into()))?,
            spawn_id: labels[SPAWN_LABEL].clone(),
        };
        ownership.labels()?;
        Ok(Some(ownership))
    }

    /// Whether the record carries exactly this ownership.
    pub fn matches(&self, labels: &BTreeMap<String, String>) -> bool {
        labels.get(SHEEPS_MARKER).map(String::as_str) == Some("true")
            && labels.get(HERD_LABEL) == Some(&self.herd_id)
            && labels.get(BOT_LABEL) == Some(&self.bot_id)
            && labels.get(RUN_LABEL) == Some(&self.run_id)
            && labels.get(ATTEMPT_LABEL) == Some(&self.attempt.to_string())
            && labels.get(SPAWN_LABEL) == Some(&self.spawn_id)
    }
}

/// Prevents overwriting ownership that is already established.
pub(crate) fn ensure_no_ownership_conflict(
    existing: &BTreeMap<String, String>,
    patch: &LabelPatch,
) -> Result<(), HerdrError> {
    for key in OWNERSHIP_KEYS {
        if let Some(next) = patch.0.get(*key) {
            if let Some(current) = existing.get(*key) {
                if current != next {
                    return Err(HerdrError::Conflict(format!(
                        "ownership label {key} already belongs to another run/spawn"
                    )));
                }
            }
        }
    }
    Ok(())
}

/// Filter for the event subscription.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EventFilter {
    /// Required labels.
    pub labels: BTreeMap<String, String>,
    /// Specific terminal.
    pub terminal: Option<TerminalRef>,
    /// Children of a terminal.
    pub children_of: Option<TerminalRef>,
}

impl EventFilter {
    /// Canonical Sheeps terminal filter.
    pub fn sheeps(herd_id: &str) -> Self {
        Self {
            labels: BTreeMap::from([
                (SHEEPS_MARKER.into(), "true".into()),
                (HERD_LABEL.into(), herd_id.into()),
            ]),
            terminal: None,
            children_of: None,
        }
    }

    pub(crate) fn validate(&self) -> Result<(), HerdrError> {
        LabelPatch::from(self.labels.clone()).validate()?;
        if let Some(terminal) = &self.terminal {
            terminal.validate()?;
        }
        if let Some(parent) = &self.children_of {
            parent.validate()?;
        }
        if self.terminal.is_some() && self.children_of.is_some() {
            return Err(HerdrError::InvalidParams(
                "event filter does not accept terminal and children_of together".into(),
            ));
        }
        Ok(())
    }
}

/// Observed effect of `terminal.interrupt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InterruptEffect {
    /// Left working or returned to the prompt.
    Stopped,
    /// Program ended.
    Exited,
    /// Kept working.
    StillWorking,
    /// Program does not report a status or unknown word.
    Unknown(String),
}

/// Interrupt result, without escalating to kill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterruptOutcome {
    /// Key sent (`esc` or `ctrl+c`).
    pub key: String,
    /// Observed effect.
    pub outcome: InterruptEffect,
}

/// Cancellation policy for a tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelPolicy {
    /// Observation time after interrupting leaves.
    pub interrupt_timeout: Duration,
    /// Total cancellation deadline.
    pub overall_timeout: Duration,
    /// Maximum number of list/kill passes.
    pub max_passes: u32,
}

impl Default for CancelPolicy {
    fn default() -> Self {
        Self {
            interrupt_timeout: Duration::from_secs(2),
            overall_timeout: Duration::from_secs(30),
            max_passes: 3,
        }
    }
}

impl CancelPolicy {
    pub(crate) fn validate(&self) -> Result<(), HerdrError> {
        if self.max_passes == 0 || self.overall_timeout.is_zero() {
            return Err(HerdrError::InvalidParams(
                "cancel policy requires max_passes > 0 and overall_timeout > 0".into(),
            ));
        }
        Ok(())
    }
}

/// Cancellation result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelOutcome {
    /// Requested root.
    pub root: TerminalRef,
    /// Interrupted terminals.
    pub interrupted: Vec<TerminalRef>,
    /// Terminals ended by kill.
    pub killed: Vec<TerminalRef>,
    /// Terminals already finished.
    pub already_finished: Vec<TerminalRef>,
    /// Terminals still alive or pending.
    pub remaining: Vec<TerminalRef>,
    /// Whether no observed terminal remains.
    pub complete: bool,
    /// Detached processes may survive even when the observed tree is empty.
    pub detached_processes_may_survive: bool,
    /// Observed partial failures.
    pub errors: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ownership() -> RunOwnership {
        RunOwnership {
            herd_id: "herd-1".into(),
            bot_id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
            run_id: "01ARZ3NDEKTSV4RRFFQ69G5FAW".into(),
            attempt: 1,
            spawn_id: "01ARZ3NDEKTSV4RRFFQ69G5FAX".into(),
        }
    }

    #[test]
    fn status_default_e_unknown() {
        assert_eq!(TerminalStatus::default(), TerminalStatus::Unknown);
        assert_eq!(TerminalStatus::from_word("future"), TerminalStatus::Unknown);
        assert_eq!(TerminalStatus::from_word("done"), TerminalStatus::Done);
    }

    #[test]
    fn ownership_validates_ulids_and_attempt() {
        let owner = ownership();
        let labels = owner.labels().unwrap();
        assert_eq!(
            RunOwnership::from_labels(&labels).unwrap(),
            Some(owner.clone())
        );

        let mut invalid = owner.clone();
        invalid.attempt = 0;
        assert!(matches!(
            invalid.labels(),
            Err(HerdrError::InvalidParams(_))
        ));
    }

    #[test]
    fn patch_does_not_overwrite_ownership() {
        let labels = ownership().labels().unwrap();
        let patch = LabelPatch(BTreeMap::from([(
            RUN_LABEL.into(),
            "01ARZ3NDEKTSV4RRFFQ69G5FAY".into(),
        )]));
        assert!(matches!(
            ensure_no_ownership_conflict(&labels, &patch),
            Err(HerdrError::Conflict(_))
        ));
    }

    #[test]
    fn label_rejects_control_and_long_secret() {
        let patch = LabelPatch(BTreeMap::from([("note".into(), "a\nb".into())]));
        assert!(patch.validate().is_err());
        let patch = LabelPatch(BTreeMap::from([("note".into(), "x".repeat(257))]));
        assert!(patch.validate().is_err());
    }

    #[test]
    fn wait_timeout_and_message_are_check_in() {
        let mut outcome = WaitOutcome {
            terminal: TerminalRef::local("core", "t1"),
            ended: false,
            reason: "timeout".into(),
            turn: 2,
            status: Some("working".into()),
            exit_code: None,
            signal: None,
            from: None,
            children: vec![],
        };
        assert!(outcome.is_check_in());
        outcome.ended = true;
        outcome.reason = "message".into();
        assert!(outcome.is_check_in());
    }
}
