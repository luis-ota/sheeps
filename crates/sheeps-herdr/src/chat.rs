//! Chat adapter over the real `HerdrPort`.
//!
//! One terminal per session, ownership labels, delivery through
//! `terminal.send` and observation through `terminal.get`. `started: None`
//! never becomes a confirmed delivery; `idle` and exit zero never become
//! success. The adapter declares `turn_end = status` and does not expose
//! structured actions (the CLI is opaque).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use sheeps_core::chat::{
    AckEvidence, AckKind, AdapterError, AdapterErrorClass, AdapterHealth, AdapterObservation,
    ChatAdapter, DeliveryEnvelope, DeliveryReceipt, EnsureTerminalRequest, InterruptMode, Manifest,
    StreamMode, TerminalBinding, TurnEndMode, TurnState,
};
use sheeps_core::hash::ContentHash;
use sheeps_core::time::Timestamp;

use crate::HerdrPort;
use crate::capabilities::PROTOCOL_GENERATION;
use crate::error::HerdrError;
use crate::events::{EventSubscription, EventUpdate, SnapshotCause};
use crate::model::{
    BOT_LABEL, EventFilter, LabelPatch, ProgramStatus, ReadRequest, SendRequest, SpawnRequest,
    TerminalFilter, TerminalRecord, TerminalRef, TerminalSize, TerminalState, TerminalStatus,
};

/// Variables copied from the coordinator process into the sheep terminal.
/// Only names are listed; the values still come from the operator's
/// environment, and obvious secret carriers are deliberately absent.
pub const DEFAULT_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "COLORTERM",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TMPDIR",
    "NO_COLOR",
    "XDG_RUNTIME_DIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "CARGO_HOME",
    "RUSTUP_HOME",
];

/// Environment and argv hardening applied to every spawn.
///
/// `hc` only accepts environment overrides, not an `env_clear` flag, so the
/// adapter uses `env -i` as the argv prefix: the kernel still starts `env`
/// with `hc`'s environment, but `env -i` erases it before execing the sheep.
/// Only the allowlisted variables are re-injected as explicit assignments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxConfig {
    /// Prefix that clears the environment before the sheep starts.
    pub prefix: Vec<String>,
    /// Variable names copied from the current process.
    pub env_allowlist: Vec<String>,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            prefix: vec!["env".into(), "-i".into()],
            env_allowlist: DEFAULT_ENV_ALLOWLIST
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
        }
    }
}

impl SandboxConfig {
    /// Builds the deterministic environment map from the current process.
    pub fn environment(&self) -> BTreeMap<String, String> {
        let mut environment = BTreeMap::new();
        for name in &self.env_allowlist {
            if let Ok(value) = std::env::var(name) {
                if !value.is_empty() && !value.contains('\0') {
                    environment.insert(name.clone(), value);
                }
            }
        }
        // `env` itself must be resolvable even when the caller has no PATH.
        environment
            .entry("PATH".to_owned())
            .or_insert_with(|| "/usr/local/bin:/usr/bin:/bin".to_owned());
        environment
    }

    /// Wraps the sheep argv with the environment-clearing prefix.
    pub fn argv(&self, argv: &[String], environment: &BTreeMap<String, String>) -> Vec<String> {
        let mut wrapped = self.prefix.clone();
        for (key, value) in environment {
            wrapped.push(format!("{key}={value}"));
        }
        // `env [-i] [name=value]... utility [argument]...`: an explicit `--`
        // before the assignments is not portable, so the assignments go
        // straight after `-i` and the program follows them.
        wrapped.extend(argv.iter().cloned());
        wrapped
    }
}

/// Loaded and validated adapter manifest with its SHA-256 hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedManifest {
    /// Validated manifest (or `Manifest::minimal` when degraded).
    pub manifest: Manifest,
    /// Canonical SHA-256 hash of the manifest JSON.
    pub manifest_hash: ContentHash,
    /// Whether the adapter degraded to `Manifest::minimal` due to an absent manifest.
    pub degraded: bool,
    /// Reason for degradation, if degraded.
    pub degrade_reason: Option<String>,
}

/// Loads and validates a manifest JSON string, degrading cleanly to
/// `Manifest::minimal` when `raw` is `None`.
pub fn load_manifest_from_str(
    adapter_id: &str,
    raw: Option<&str>,
) -> Result<LoadedManifest, AdapterError> {
    let Some(raw_json) = raw else {
        let manifest = Manifest::minimal(adapter_id);
        let manifest_hash = manifest.hash().ok_or_else(|| {
            AdapterError::new(
                AdapterErrorClass::Adapter,
                "failed to hash minimal manifest",
            )
        })?;
        return Ok(LoadedManifest {
            manifest,
            manifest_hash,
            degraded: true,
            degrade_reason: Some("manifest absent; using minimal limited profile".into()),
        });
    };

    let manifest: Manifest = serde_json::from_str(raw_json).map_err(|error| {
        AdapterError::new(
            AdapterErrorClass::Invalid,
            format!("invalid manifest JSON: {error}"),
        )
    })?;
    manifest
        .validate()
        .map_err(|error| AdapterError::new(AdapterErrorClass::Invalid, error.to_string()))?;
    if manifest.core_generation != PROTOCOL_GENERATION {
        return Err(AdapterError::new(
            AdapterErrorClass::Incompatible,
            format!(
                "manifest core_generation {} does not match protocol generation {}",
                manifest.core_generation, PROTOCOL_GENERATION
            ),
        ));
    }
    let manifest_hash = manifest
        .hash()
        .ok_or_else(|| AdapterError::new(AdapterErrorClass::Adapter, "failed to hash manifest"))?;
    Ok(LoadedManifest {
        manifest,
        manifest_hash,
        degraded: false,
        degrade_reason: None,
    })
}

/// Loads and validates a manifest from disk, degrading cleanly to
/// `Manifest::minimal` when `path` is `None` or the file does not exist.
pub fn load_manifest_from_path(
    adapter_id: &str,
    path: Option<&Path>,
) -> Result<LoadedManifest, AdapterError> {
    let Some(path) = path else {
        return load_manifest_from_str(adapter_id, None);
    };
    match std::fs::read_to_string(path) {
        Ok(contents) => load_manifest_from_str(adapter_id, Some(&contents)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            load_manifest_from_str(adapter_id, None)
        }
        Err(err) => Err(AdapterError::new(
            AdapterErrorClass::Invalid,
            format!("failed to read manifest: {err}"),
        )),
    }
}

/// Tracked cursor for `events.subscribe` gap detection.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EventCursorState {
    /// Last reported Core identity.
    pub core_id: Option<String>,
    /// Current subscription epoch.
    pub epoch: u64,
    /// Highest contiguous sequence number processed in `epoch`.
    pub seq: u64,
}

/// Outcome emitted while draining `events.subscribe`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventPollOutcome {
    /// Contiguous event applied at `seq`.
    Applied {
        /// Event sequence number.
        seq: u64,
    },
    /// Heartbeat observed at `seq`.
    Heartbeat {
        /// Heartbeat sequence number.
        seq: u64,
    },
    /// `Missed` / `events_lost`, sequence gap, or lag detected.
    GapDetected {
        /// Stable gap reason (`events_lost`, `seq_gap`, `lagged`, ...).
        reason: String,
        /// Sequence expected next.
        expected_seq: u64,
        /// Observed sequence, if any.
        observed_seq: Option<u64>,
    },
    /// The Core restarted with a different `core_id`.
    CoreIdChanged {
        /// Previous Core ID.
        previous: String,
        /// Current Core ID.
        current: String,
    },
    /// Local consumer lagged behind the event stream.
    Lagged {
        /// Number of skipped notifications.
        skipped: u64,
    },
    /// Event stream disconnected.
    Disconnected {
        /// Sanitized error string.
        error: String,
    },
}

/// Capability-aware metrics parsed from a terminal record.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AdapterMetrics {
    /// Total tokens reported (only when `manifest.capabilities.tokens` is true).
    pub tokens: Option<u64>,
    /// Cost in USD reported (only when `manifest.capabilities.cost` is true).
    pub cost_usd: Option<f64>,
    /// Context tokens used (only when `manifest.capabilities.context` is true).
    pub context_used: Option<u64>,
    /// Context window limit (only when `manifest.capabilities.context` is true).
    pub context_limit: Option<u64>,
}

/// Parses `tokens`, `cost`, and `context` metrics from `record`, strictly
/// gated by the capabilities declared in `manifest`.
pub fn parse_metrics(manifest: &Manifest, record: &TerminalRecord) -> AdapterMetrics {
    let mut metrics = AdapterMetrics::default();
    let caps = &manifest.capabilities;
    if !caps.tokens && !caps.cost && !caps.context {
        return metrics;
    }

    let mut candidates: Vec<&str> = Vec::new();
    for key in ["metrics", "tokens", "cost", "context"] {
        if let Some(status) = record.records.get(key) {
            if let Some(msg) = status.msg.as_deref() {
                candidates.push(msg);
            }
            if let Some(title) = status.title.as_deref() {
                candidates.push(title);
            }
        }
    }
    if let Some(status) = record.status.as_ref() {
        if let Some(msg) = status.msg.as_deref() {
            candidates.push(msg);
        }
    }

    for text in candidates {
        let trimmed = text.trim();
        if trimmed.starts_with('{') {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
                if caps.tokens && metrics.tokens.is_none() {
                    metrics.tokens = value.get("tokens").and_then(serde_json::Value::as_u64);
                }
                if caps.cost && metrics.cost_usd.is_none() {
                    metrics.cost_usd = value
                        .get("cost_usd")
                        .or_else(|| value.get("cost"))
                        .and_then(serde_json::Value::as_f64);
                }
                if caps.context {
                    if metrics.context_used.is_none() {
                        metrics.context_used = value
                            .get("context_used")
                            .and_then(serde_json::Value::as_u64);
                    }
                    if metrics.context_limit.is_none() {
                        metrics.context_limit = value
                            .get("context_limit")
                            .and_then(serde_json::Value::as_u64);
                    }
                }
                continue;
            }
        }

        for token in trimmed.split_whitespace() {
            let Some((raw_key, raw_val)) = token.split_once('=').or_else(|| token.split_once(':'))
            else {
                continue;
            };
            let val = raw_val.trim_matches(|ch: char| ch == ',' || ch == ';');
            match raw_key {
                "tokens" if caps.tokens && metrics.tokens.is_none() => {
                    metrics.tokens = val.parse::<u64>().ok();
                }
                "cost" | "cost_usd" if caps.cost && metrics.cost_usd.is_none() => {
                    metrics.cost_usd = val.trim_start_matches('$').parse::<f64>().ok();
                }
                "context" if caps.context => {
                    if let Some((used, limit)) = val.split_once('/') {
                        if metrics.context_used.is_none() {
                            metrics.context_used = used.parse::<u64>().ok();
                        }
                        if metrics.context_limit.is_none() {
                            metrics.context_limit = limit.parse::<u64>().ok();
                        }
                    } else if metrics.context_used.is_none() {
                        metrics.context_used = val.parse::<u64>().ok();
                    }
                }
                "context_used" if caps.context && metrics.context_used.is_none() => {
                    metrics.context_used = val.parse::<u64>().ok();
                }
                "context_limit" if caps.context && metrics.context_limit.is_none() => {
                    metrics.context_limit = val.parse::<u64>().ok();
                }
                _ => {}
            }
        }
    }

    metrics
}

/// Chat adapter configuration.
#[derive(Debug, Clone)]
pub struct ChatAdapterConfig {
    /// Flock id; becomes the ownership label.
    pub herd_id: String,
    /// Validated adapter manifest.
    pub manifest: Manifest,
    /// SHA-256 hash of the validated manifest.
    pub manifest_hash: Option<ContentHash>,
    /// Whether the manifest degraded to `Manifest::minimal`.
    pub degraded: bool,
    /// Default ack deadline when the manifest declares none.
    pub ack_timeout: Duration,
    /// Size of the terminal created for the sheep.
    pub terminal_size: TerminalSize,
    /// Environment and argv hardening.
    pub sandbox: SandboxConfig,
}

impl ChatAdapterConfig {
    /// Honest configuration for an opaque CLI: no streaming, no tokens, no
    /// steering, and end-of-turn detected by the declared status.
    pub fn opaque(herd_id: impl Into<String>, adapter_id: impl Into<String>) -> Self {
        let mut manifest = Manifest::minimal(adapter_id);
        manifest.capabilities.stream = StreamMode::None;
        manifest.capabilities.turn_end = TurnEndMode::Status;
        manifest.capabilities.interrupt = InterruptMode::Signal;
        manifest.capabilities.approvals = sheeps_core::chat::ApprovalMode::Sheeps;
        manifest.capabilities.artifacts = vec!["log".into()];
        let manifest_hash = manifest.hash();
        Self {
            herd_id: herd_id.into(),
            manifest,
            manifest_hash,
            degraded: false,
            ack_timeout: Duration::from_secs(90),
            terminal_size: TerminalSize::DEFAULT,
            sandbox: SandboxConfig::default(),
        }
    }

    /// Builds configuration from a `LoadedManifest`.
    pub fn from_loaded(herd_id: impl Into<String>, loaded: LoadedManifest) -> Self {
        Self {
            herd_id: herd_id.into(),
            manifest: loaded.manifest,
            manifest_hash: Some(loaded.manifest_hash),
            degraded: loaded.degraded,
            ack_timeout: Duration::from_secs(90),
            terminal_size: TerminalSize::DEFAULT,
            sandbox: SandboxConfig::default(),
        }
    }

    /// Loads a manifest from `path`, degrading cleanly to `Manifest::minimal` if absent.
    pub fn from_manifest_path(
        herd_id: impl Into<String>,
        adapter_id: &str,
        path: Option<&Path>,
    ) -> Result<Self, AdapterError> {
        let loaded = load_manifest_from_path(adapter_id, path)?;
        Ok(Self::from_loaded(herd_id, loaded))
    }
}

/// Adapter that talks to `herdr-core` through the real client.
pub struct HerdrChatAdapter {
    port: Arc<dyn HerdrPort>,
    runtime: tokio::runtime::Runtime,
    config: ChatAdapterConfig,
    /// Nonce -> Herdr turn number, so an observation is only trusted when it
    /// belongs to the delivery that opened the turn.
    sent: BTreeMap<String, u64>,
    core_id: Option<String>,
    core_id_changed: Option<(String, String)>,
    subscription: Option<EventSubscription>,
    cursor: EventCursorState,
    last_metrics: Option<AdapterMetrics>,
}

impl std::fmt::Debug for HerdrChatAdapter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HerdrChatAdapter")
            .field("herd_id", &self.config.herd_id)
            .field("adapter", &self.config.manifest.adapter_id)
            .finish_non_exhaustive()
    }
}

impl HerdrChatAdapter {
    /// Creates the adapter with its own runtime; it is used from the TUI
    /// thread, never inside an async worker.
    pub fn new(
        port: Arc<dyn HerdrPort>,
        mut config: ChatAdapterConfig,
    ) -> Result<Self, AdapterError> {
        config
            .manifest
            .validate()
            .map_err(|error| AdapterError::new(AdapterErrorClass::Invalid, error.to_string()))?;
        if config.manifest.core_generation != PROTOCOL_GENERATION {
            return Err(AdapterError::new(
                AdapterErrorClass::Incompatible,
                format!(
                    "manifest core_generation {} does not match protocol generation {}",
                    config.manifest.core_generation, PROTOCOL_GENERATION
                ),
            ));
        }
        if config.herd_id.trim().is_empty() {
            return Err(AdapterError::new(
                AdapterErrorClass::Invalid,
                "herd_id is empty",
            ));
        }
        if config.manifest_hash.is_none() {
            config.manifest_hash = config.manifest.hash();
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| AdapterError::new(AdapterErrorClass::Adapter, error.to_string()))?;
        Ok(Self {
            port,
            runtime,
            config,
            sent: BTreeMap::new(),
            core_id: None,
            core_id_changed: None,
            subscription: None,
            cursor: EventCursorState::default(),
            last_metrics: None,
        })
    }

    /// SHA-256 hash of the validated manifest.
    pub fn manifest_hash(&self) -> Option<ContentHash> {
        self.config.manifest_hash
    }

    /// Whether the adapter degraded to `Manifest::minimal`.
    pub fn is_limited_adapter(&self) -> bool {
        self.config.degraded
    }

    /// Last reported Core identity, if known.
    pub fn core_id(&self) -> Option<&str> {
        self.core_id.as_deref()
    }

    /// Returns `(previous, current)` if `core_id` changed since the last check.
    pub fn take_core_id_changed(&mut self) -> Option<(String, String)> {
        self.core_id_changed.take()
    }

    /// Current `events.subscribe` cursor state.
    pub fn event_cursor(&self) -> &EventCursorState {
        &self.cursor
    }

    /// Most recently parsed capability-aware metrics.
    pub fn last_metrics(&self) -> Option<&AdapterMetrics> {
        self.last_metrics.as_ref()
    }

    /// Starts or replaces the `events.subscribe` stream for cursor tracking.
    pub fn subscribe_events(&mut self, filter: EventFilter) -> Result<(), AdapterError> {
        let subscription = self
            .runtime
            .block_on(self.port.subscribe(filter))
            .map_err(adapter_error)?;
        self.subscription = Some(subscription);
        Ok(())
    }

    /// Drains pending `events.subscribe` updates, tracking cursors, `Missed`
    /// (`events_lost`) gaps, sequence gaps, and `core_id` changes.
    pub fn poll_event_updates(&mut self) -> Vec<EventPollOutcome> {
        let mut outcomes = Vec::new();
        let Some(subscription) = self.subscription.as_mut() else {
            return outcomes;
        };
        while let Ok(update) = subscription.try_recv() {
            match update {
                EventUpdate::Snapshot {
                    epoch,
                    seq,
                    cause,
                    terminals,
                } => {
                    if let Some(first) = terminals.first() {
                        let next_core = first.terminal.core_id.clone();
                        if let Some(prev) = self.cursor.core_id.as_ref() {
                            if prev != &next_core {
                                outcomes.push(EventPollOutcome::CoreIdChanged {
                                    previous: prev.clone(),
                                    current: next_core.clone(),
                                });
                                self.core_id_changed = Some((prev.clone(), next_core.clone()));
                            }
                        }
                        self.cursor.core_id = Some(next_core.clone());
                        self.core_id = Some(next_core);
                    }
                    if cause == SnapshotCause::Missed {
                        outcomes.push(EventPollOutcome::GapDetected {
                            reason: "events_lost".into(),
                            expected_seq: self.cursor.seq.saturating_add(1),
                            observed_seq: Some(seq),
                        });
                    }
                    self.cursor.epoch = epoch;
                    self.cursor.seq = seq;
                }
                EventUpdate::Event { epoch, event } => {
                    if let Some(terminal) = &event.terminal {
                        if let Some(prev) = self.cursor.core_id.as_ref() {
                            if prev != &terminal.core_id {
                                outcomes.push(EventPollOutcome::CoreIdChanged {
                                    previous: prev.clone(),
                                    current: terminal.core_id.clone(),
                                });
                                self.core_id_changed =
                                    Some((prev.clone(), terminal.core_id.clone()));
                            }
                        }
                        self.cursor.core_id = Some(terminal.core_id.clone());
                        self.core_id = Some(terminal.core_id.clone());
                    }
                    if self.cursor.epoch == epoch
                        && self.cursor.seq > 0
                        && event.seq > self.cursor.seq + 1
                    {
                        outcomes.push(EventPollOutcome::GapDetected {
                            reason: "seq_gap".into(),
                            expected_seq: self.cursor.seq + 1,
                            observed_seq: Some(event.seq),
                        });
                    }
                    self.cursor.epoch = epoch;
                    self.cursor.seq = event.seq;
                    outcomes.push(EventPollOutcome::Applied { seq: event.seq });
                }
                EventUpdate::Heartbeat { epoch, seq } => {
                    self.cursor.epoch = epoch;
                    self.cursor.seq = self.cursor.seq.max(seq);
                    outcomes.push(EventPollOutcome::Heartbeat { seq });
                }
                EventUpdate::Lagged { skipped } => {
                    outcomes.push(EventPollOutcome::Lagged { skipped });
                    outcomes.push(EventPollOutcome::GapDetected {
                        reason: "lagged".into(),
                        expected_seq: self.cursor.seq.saturating_add(1),
                        observed_seq: None,
                    });
                }
                EventUpdate::ReconcileRequired { reason } => {
                    outcomes.push(EventPollOutcome::GapDetected {
                        reason,
                        expected_seq: self.cursor.seq.saturating_add(1),
                        observed_seq: None,
                    });
                }
                EventUpdate::Disconnected { error } => {
                    outcomes.push(EventPollOutcome::Disconnected { error });
                }
            }
        }
        outcomes
    }

    /// Labels that select a session's terminal. A name is not an identity. The
    /// sheep identity is deliberately not part of the match, so a terminal
    /// opened before the identity was pinned is still reused (and patched).
    fn labels(&self, request: &EnsureTerminalRequest) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("sheeps".to_owned(), "true".to_owned()),
            ("sheeps.herd".to_owned(), self.config.herd_id.clone()),
            ("sheeps.bot".to_owned(), request.bot_id.clone()),
            ("sheeps.session".to_owned(), request.session_id.to_string()),
            ("sheeps.sandbox".to_owned(), "env-i/v1".to_owned()),
        ])
    }

    /// Labels given at spawn: the match labels plus `sheeps.bot_id` when the
    /// sheep is registered, so the canvas can show it. This label alone never
    /// makes the terminal a run: `RunOwnership` needs run, attempt and spawn too.
    fn spawn_labels(&self, request: &EnsureTerminalRequest) -> BTreeMap<String, String> {
        let mut labels = self.labels(request);
        if let Some(sheep) = request.sheep_bot_id {
            labels.insert(BOT_LABEL.to_owned(), sheep.to_string());
        }
        labels
    }

    fn binding(
        &self,
        terminal: &TerminalRef,
        generation: u32,
    ) -> Result<TerminalBinding, AdapterError> {
        TerminalBinding::new(
            terminal.core_id.clone(),
            terminal.machine_id.clone(),
            terminal.terminal_id.clone(),
            generation,
        )
    }
}

fn classify(error: &HerdrError) -> AdapterErrorClass {
    match error {
        HerdrError::UnknownTerminal(_) => AdapterErrorClass::TerminalLost,
        HerdrError::UnsupportedProtocolGeneration { .. }
        | HerdrError::UnsupportedCoreVersion { .. }
        | HerdrError::UntestedCoreVersion { .. } => AdapterErrorClass::Incompatible,
        HerdrError::MissingCapability(_) => AdapterErrorClass::CapabilityMissing,
        HerdrError::Transport(_)
        | HerdrError::Unavailable(_)
        | HerdrError::Timeout { .. }
        | HerdrError::AmbiguousOperation { .. }
        | HerdrError::ReconcileRequired(_) => AdapterErrorClass::Transport,
        HerdrError::InvalidParams(_) => AdapterErrorClass::Invalid,
        _ => AdapterErrorClass::Adapter,
    }
}

fn adapter_error(error: HerdrError) -> AdapterError {
    AdapterError::new(classify(&error), error.to_string())
}

fn status_of(record: &TerminalRecord) -> Option<TerminalStatus> {
    record
        .status
        .as_ref()
        .map(|status: &ProgramStatus| status.state)
}

impl ChatAdapter for HerdrChatAdapter {
    fn manifest(&self) -> &Manifest {
        &self.config.manifest
    }

    fn health(&mut self) -> AdapterHealth {
        match self.runtime.block_on(self.port.connect()) {
            Ok(capabilities) => {
                let current = capabilities.core_id().to_owned();
                if let Some(previous) = self.core_id.as_ref() {
                    if previous != &current {
                        self.core_id_changed = Some((previous.clone(), current.clone()));
                    }
                }
                self.core_id = Some(current.clone());
                self.cursor.core_id = Some(current.clone());
                AdapterHealth::Ready { core_id: current }
            }
            Err(error) => AdapterHealth::Unavailable {
                class: classify(&error),
                message: error.to_string(),
            },
        }
    }

    fn ensure_terminal(
        &mut self,
        request: EnsureTerminalRequest,
    ) -> Result<TerminalBinding, AdapterError> {
        let labels = self.labels(&request);
        let filter = TerminalFilter {
            labels: labels.clone(),
            include_finished: false,
        };
        let snapshot = self
            .runtime
            .block_on(self.port.list(filter))
            .map_err(adapter_error)?;
        if let Some(record) = snapshot
            .terminals
            .iter()
            .find(|record| record.is_live() && record.matches_labels(&labels))
        {
            // A terminal opened before the identity was pinned gets it now.
            // Best effort: without the label the session still works, and the
            // next ensure retries the patch.
            let unlabelled = request
                .sheep_bot_id
                .filter(|_| !record.labels.contains_key(BOT_LABEL));
            if let Some(sheep) = unlabelled {
                let patch = LabelPatch(BTreeMap::from([(BOT_LABEL.to_owned(), sheep.to_string())]));
                if let Err(error) = self
                    .runtime
                    .block_on(self.port.set_labels(record.terminal_ref(), patch))
                {
                    tracing::warn!(
                        error = %error,
                        "chat terminal identity label was not written; no canvas tile until a later ensure succeeds"
                    );
                }
            }
            return self.binding(record.terminal_ref(), request.generation.max(1));
        }
        let environment = self.config.sandbox.environment();
        let argv = self.config.sandbox.argv(&request.argv, &environment);
        let mut spawn = SpawnRequest::root(argv, self.spawn_labels(&request));
        spawn.cwd = Some(std::path::PathBuf::from(request.cwd));
        spawn.environment = environment;
        spawn.size = self.config.terminal_size;
        spawn.keep = false;
        let terminal = self
            .runtime
            .block_on(self.port.spawn(spawn))
            .map_err(adapter_error)?;
        self.binding(&terminal, request.generation.max(1))
    }

    fn send(&mut self, binding: &TerminalBinding, envelope: &DeliveryEnvelope) -> DeliveryReceipt {
        let terminal = TerminalRef {
            core_id: binding.core_id.clone(),
            machine_id: binding.machine_id.clone(),
            terminal_id: binding.terminal_id.clone(),
        };
        let request = SendRequest {
            terminal: terminal.clone(),
            text: envelope.text.clone(),
            caller: Some(envelope.nonce.clone()),
            if_status: None,
        };
        match self.runtime.block_on(self.port.send(request)) {
            Ok(outcome) => {
                if outcome.started == Some(true) {
                    self.sent.insert(envelope.nonce.clone(), outcome.turn);
                    DeliveryReceipt::Accepted {
                        evidence: AckEvidence {
                            kind: AckKind::TurnStarted,
                            source: "hc.terminal.send".into(),
                            observed: "started=true".into(),
                            nonce: Some(envelope.nonce.clone()),
                            observed_at: Timestamp::from_millis(
                                std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .map(|duration| duration.as_millis() as u64)
                                    .unwrap_or(0),
                            ),
                        },
                    }
                } else {
                    // A write without confirmation is ambiguous, never delivered.
                    DeliveryReceipt::Ambiguous {
                        class: AdapterErrorClass::Adapter,
                    }
                }
            }
            Err(error) => {
                let class = classify(&error);
                if matches!(
                    class,
                    AdapterErrorClass::Invalid | AdapterErrorClass::TerminalLost
                ) {
                    DeliveryReceipt::Rejected { class }
                } else {
                    DeliveryReceipt::Ambiguous { class }
                }
            }
        }
    }

    fn observe(&mut self, binding: &TerminalBinding, nonce: &str) -> AdapterObservation {
        let Some(expected_turn) = self.sent.get(nonce).copied() else {
            // No delivery of this nonce was accepted by this adapter process;
            // the observation cannot be attributed to the open turn.
            return AdapterObservation::State(TurnState::Unknown);
        };
        let terminal = TerminalRef {
            core_id: binding.core_id.clone(),
            machine_id: binding.machine_id.clone(),
            terminal_id: binding.terminal_id.clone(),
        };
        let record = match self.runtime.block_on(self.port.get(&terminal)) {
            Ok(record) => record,
            Err(
                HerdrError::Transport(_)
                | HerdrError::Unavailable(_)
                | HerdrError::Timeout { .. }
                | HerdrError::AmbiguousOperation { .. }
                | HerdrError::ReconcileRequired(_),
            ) => return AdapterObservation::State(TurnState::Unknown),
            // A missing terminal or a non-transient error means the adapter can
            // no longer observe this session; the turn must close immediately.
            Err(_) => return AdapterObservation::Lost,
        };
        let metrics = parse_metrics(&self.config.manifest, &record);
        if metrics != AdapterMetrics::default() {
            self.last_metrics = Some(metrics);
        }
        if record.turn != expected_turn {
            // A later write opened another turn for the terminal; this nonce
            // can no longer prove what happened.
            return AdapterObservation::State(TurnState::Unknown);
        }
        if record.state == TerminalState::Finished {
            // Exit code is evidence, never a verdict.
            return AdapterObservation::Exited {
                code: record.exit_code,
            };
        }
        if record.state != TerminalState::Live {
            return AdapterObservation::State(TurnState::Unknown);
        }
        let state = match status_of(&record) {
            Some(TerminalStatus::Working) => TurnState::Running,
            // `done` is the provider's explicit declaration; `idle` is not.
            Some(TerminalStatus::Done) => TurnState::Succeeded,
            Some(TerminalStatus::Blocked) => TurnState::WaitingHuman,
            Some(TerminalStatus::Error) => TurnState::Failed,
            Some(TerminalStatus::Idle) | Some(TerminalStatus::Unknown) | None => TurnState::Unknown,
        };
        AdapterObservation::State(state)
    }

    fn read_tail(&mut self, binding: &TerminalBinding, lines: u64) -> Result<String, AdapterError> {
        let request = ReadRequest {
            terminal: TerminalRef {
                core_id: binding.core_id.clone(),
                machine_id: binding.machine_id.clone(),
                terminal_id: binding.terminal_id.clone(),
            },
            lines,
            caller: None,
        };
        self.runtime
            .block_on(self.port.read(request))
            .map(|read| read.text)
            .map_err(adapter_error)
    }

    fn interrupt(&mut self, binding: &TerminalBinding) -> Result<(), AdapterError> {
        let terminal = TerminalRef {
            core_id: binding.core_id.clone(),
            machine_id: binding.machine_id.clone(),
            terminal_id: binding.terminal_id.clone(),
        };
        self.runtime
            .block_on(self.port.interrupt(&terminal, Duration::from_secs(5)))
            .map(|_| ())
            .map_err(adapter_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox_clears_environment_and_reinjects_only_allowlist() {
        let mut sandbox = SandboxConfig {
            prefix: vec!["env".into(), "-i".into()],
            env_allowlist: vec!["PATH".into(), "SHEEPS_TEST_ONLY".into()],
        };
        sandbox
            .env_allowlist
            .push("DEFINITELY_NOT_SET_ANYWHERE".into());
        let environment = sandbox.environment();
        assert!(environment.contains_key("PATH"));
        assert!(!environment.contains_key("DEFINITELY_NOT_SET_ANYWHERE"));
        let argv = sandbox.argv(&["opencode".into()], &environment);
        assert_eq!(argv[0], "env");
        assert_eq!(argv[1], "-i");
        assert!(argv.contains(&format!("PATH={}", environment["PATH"])));
        assert!(!argv.iter().any(|token| token == "--"));
        assert_eq!(argv[argv.len() - 1], "opencode");
    }

    #[test]
    fn sandbox_argv_actually_executes_with_a_cleared_environment() {
        use std::collections::BTreeMap;

        let sandbox = SandboxConfig {
            prefix: vec!["env".into(), "-i".into()],
            env_allowlist: vec!["PATH".into(), "SHEEPS_TEST_ONLY".into()],
        };
        let environment = BTreeMap::from([
            (
                "PATH".to_owned(),
                "/usr/local/bin:/usr/bin:/bin:/bin".to_owned(),
            ),
            ("SHEEPS_TEST_ONLY".to_owned(), "injected".to_owned()),
        ]);
        let argv = sandbox.argv(
            &[
                "sh".into(),
                "-c".into(),
                r#"printf '%s|%s|%s' "$SHEEPS_TEST_ONLY" "${HOME-unset}" "${PATH-unset}""#
                    .to_owned(),
            ],
            &environment,
        );
        let output = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .output()
            .expect("the constructed argv must execute");
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "injected|unset|/usr/local/bin:/usr/bin:/bin:/bin",
            "only allowlisted variables survive `env -i`"
        );
    }
}
