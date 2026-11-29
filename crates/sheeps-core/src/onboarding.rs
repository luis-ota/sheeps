//! Pure onboarding decisions for the `f0` phase.
//!
//! Everything here is local, deterministic and side-effect free: the binary
//! collects metadata (installed binaries, auth flags, session counts), this
//! module scores it and nothing else. No network, no prompt text and no
//! session content ever reaches these types.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::time::Timestamp;

/// The single onboarding state, persisted in `config.toml` and in the local
/// draft. There is no second copy: strings never carry this value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OnboardingState {
    /// The arrival bubble is still running.
    #[default]
    Welcome,
    /// Choosing the brain CLI.
    CliSelect,
    /// Pinning the three models and the fallback.
    Brain,
    /// Bento is activated and the team chat is open.
    TeamChat,
    /// A team draft exists and is being reviewed.
    Proposal,
    /// The confirmation card is on screen.
    Confirming,
    /// The team was confirmed.
    Done,
}

impl OnboardingState {
    /// Lowercase wire value, identical to the serde representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Welcome => "welcome",
            Self::CliSelect => "cli_select",
            Self::Brain => "brain",
            Self::TeamChat => "team_chat",
            Self::Proposal => "proposal",
            Self::Confirming => "confirming",
            Self::Done => "done",
        }
    }

    /// Whether onboarding already created the first team.
    pub const fn is_done(self) -> bool {
        matches!(self, Self::Done)
    }
}

impl fmt::Display for OnboardingState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How onboarding learns whether an engine is signed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginCheck {
    /// A credential file or variable is read locally: no network call and no
    /// execution of the engine binary.
    Local,
    /// No safe local probe exists. The person confirms the login inside the
    /// engine's own CLI. Such an engine is never executed during detection,
    /// so its version is never probed and it is never ranked as verified.
    Manual,
}

/// Engines the `f0` onboarding knows how to look for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineSpec {
    /// Stable engine id stored in the config (`opencode`, `codex`, ...).
    pub id: &'static str,
    /// Binary looked up on `PATH`.
    pub binary: &'static str,
    /// Lowercase instruction shown when the engine is missing.
    pub install_hint: &'static str,
    /// Exact command the human runs to authenticate the engine.
    pub login_hint: &'static str,
    /// How the login is checked; see [`LoginCheck`].
    pub login_check: LoginCheck,
}

/// Fixed supported order, alphabetical. Used as the final tie-break.
pub const SUPPORTED_ENGINES: &[EngineSpec] = &[
    EngineSpec {
        id: "agy",
        binary: "agy",
        install_hint: "install the antigravity cli (agy) and add it to path",
        login_hint: "run agy and finish its sign-in there; sheeps cannot check it",
        login_check: LoginCheck::Manual,
    },
    EngineSpec {
        id: "aider",
        binary: "aider",
        install_hint: "install the aider cli and add it to path",
        login_hint: "aider --api-key <key>",
        login_check: LoginCheck::Local,
    },
    EngineSpec {
        id: "claude",
        binary: "claude",
        install_hint: "install the claude cli and add it to path",
        login_hint: "claude login",
        login_check: LoginCheck::Local,
    },
    EngineSpec {
        id: "codex",
        binary: "codex",
        install_hint: "install the codex cli and add it to path",
        login_hint: "codex login",
        login_check: LoginCheck::Local,
    },
    EngineSpec {
        id: "gemini",
        binary: "gemini",
        install_hint: "install the gemini cli and add it to path",
        login_hint: "gemini login",
        login_check: LoginCheck::Local,
    },
    EngineSpec {
        id: "opencode",
        binary: "opencode",
        install_hint: "install the opencode cli and add it to path",
        login_hint: "opencode auth login",
        login_check: LoginCheck::Local,
    },
];

/// Detection budget. Past this, onboarding falls back to the manual list.
pub const DETECTION_BUDGET_MS: u64 = 1_500;

/// Default display name of the capataz sheep.
pub const DEFAULT_BENTO_NAME: &str = "bento";

const WEEK_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
const MONTH_MS: u64 = 30 * 24 * 60 * 60 * 1_000;

/// Returns the spec for a supported engine id.
pub fn engine_spec(id: &str) -> Option<&'static EngineSpec> {
    SUPPORTED_ENGINES.iter().find(|spec| spec.id == id)
}

/// Returns whether the id is one of the supported engines.
pub fn is_supported_engine(id: &str) -> bool {
    engine_spec(id).is_some()
}

/// Returns all supported engine ids, in the fixed supported order.
pub fn supported_engine_ids() -> Vec<&'static str> {
    SUPPORTED_ENGINES.iter().map(|spec| spec.id).collect()
}

/// Generates an identity for the local config file.
///
/// This is intentionally not a domain [`crate::ports::IdGenerator`] call:
/// onboarding identities live in the human-readable config, never in the
/// SQLite store.
pub fn new_config_id() -> String {
    ulid::Ulid::new().to_string()
}

/// Whether `value` is a ULID, the only id format onboarding writes.
pub fn is_config_id(value: &str) -> bool {
    ulid::Ulid::from_string(value).is_ok()
}

/// Metadata collected for one engine, before scoring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EngineEvidence {
    /// Stable engine id.
    pub id: String,
    /// Binary was found on `PATH`.
    pub installed: bool,
    /// Version probe succeeded. `None` means not probed or not usable.
    pub version: Option<String>,
    /// A local credential was found without a network call.
    pub authenticated: bool,
    /// The binary is installed but its login cannot be checked locally (see
    /// [`LoginCheck::Manual`]). This is "unknown", not "signed out": the
    /// person confirms the login in the engine's own CLI.
    #[serde(default)]
    pub login_unchecked: bool,
    /// Metadata files changed in the last 7 days.
    pub sessions_7d: u32,
    /// Metadata files changed in the last 30 days.
    pub sessions_30d: u32,
    /// Newest session artifact timestamp.
    pub last_session: Option<Timestamp>,
    /// Another harness (or the environment) declares this default.
    pub declared_default: bool,
    /// Optional shell-history mentions in the last 30 days.
    pub shell_mentions_30d: Option<u32>,
}

impl EngineEvidence {
    /// Builds minimal evidence for tests and forced choices.
    pub fn new(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            installed: true,
            version: Some("unknown".to_owned()),
            authenticated: false,
            login_unchecked: false,
            sessions_7d: 0,
            sessions_30d: 0,
            last_session: None,
            declared_default: false,
            shell_mentions_30d: None,
        }
    }

    /// A usable candidate needs a binary that passed the version probe.
    pub fn is_candidate(&self) -> bool {
        self.installed && self.version.is_some()
    }
}

/// One scored signal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SignalScore {
    /// Stable signal id (`s1` ... `s6`).
    pub id: String,
    /// Points added by this signal.
    pub points: u32,
}

impl SignalScore {
    /// Lowercase label used in evidence lines.
    pub fn label(&self) -> &'static str {
        signal_label(&self.id)
    }
}

/// Lowercase description of a signal id.
pub fn signal_label(id: &str) -> &'static str {
    match id {
        "s1" => "recent session",
        "s2" => "session volume",
        "s3" => "recency",
        "s4" => "authenticated",
        "s5" => "declared default",
        "s6" => "shell history mentions",
        _ => "unknown signal",
    }
}

/// Confidence of a recommendation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    /// Score below 40 or margin below 10.
    Low,
    /// Score at least 40 and margin at least 10.
    Medium,
    /// Score at least 70 and margin at least 20.
    High,
}

impl Confidence {
    /// Lowercase wire value.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

impl fmt::Display for Confidence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Overall detection state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DetectionState {
    /// At least two authenticated candidates; a ranked recommendation exists.
    Ready,
    /// Exactly one authenticated candidate; detection was skipped.
    Single,
    /// No usable engine was found.
    Blocked,
    /// Engines exist but none is authenticated.
    WaitingInput,
    /// The scan exceeded its budget; the manual list must be offered.
    TimedOut,
}

impl DetectionState {
    /// Lowercase snake-case wire value.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Single => "single",
            Self::Blocked => "blocked",
            Self::WaitingInput => "waiting_input",
            Self::TimedOut => "timed_out",
        }
    }
}

impl fmt::Display for DetectionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Where the chosen engine came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DetectionSource {
    /// Accepted the ranked recommendation.
    Detection,
    /// Explicit `--engine` flag.
    Flag,
    /// Explicit `SHEEPS_ENGINE` environment variable.
    Env,
    /// The human typed another engine while confirming.
    Human,
}

impl DetectionSource {
    /// Lowercase wire value.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Detection => "detection",
            Self::Flag => "flag",
            Self::Env => "env",
            Self::Human => "human",
        }
    }
}

impl fmt::Display for DetectionSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One engine with its evidence and signal points.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EngineScore {
    /// Collected metadata.
    pub evidence: EngineEvidence,
    /// Usable candidate (`installed` and version probe passed).
    pub candidate: bool,
    /// Capped 0-100 score.
    pub score: u32,
    /// All six signals, including the ones worth zero points.
    pub signals: Vec<SignalScore>,
}

impl EngineScore {
    /// Stable engine id.
    pub fn id(&self) -> &str {
        &self.evidence.id
    }

    /// Points for one signal id.
    pub fn points(&self, signal: &str) -> u32 {
        self.signals
            .iter()
            .find(|item| item.id == signal)
            .map_or(0, |item| item.points)
    }

    /// Age of the newest session in whole days, when known.
    pub fn last_session_age_days(&self, now: Timestamp) -> Option<u64> {
        self.evidence
            .last_session
            .and_then(|last| now.duration_since(last))
            .map(|millis| millis / (24 * 60 * 60 * 1_000))
    }

    /// One-line lowercase evidence summary.
    pub fn summary_line(&self, now: Timestamp) -> String {
        let auth = if self.evidence.authenticated {
            "authenticated"
        } else if self.evidence.login_unchecked {
            "login not checked"
        } else if self.evidence.installed {
            "needs login"
        } else {
            "not installed"
        };
        let sessions = format!(
            "{} session{} in 30d",
            self.evidence.sessions_30d,
            if self.evidence.sessions_30d == 1 {
                ""
            } else {
                "s"
            }
        );
        let recency = match self.last_session_age_days(now) {
            Some(0) => "last session today".to_owned(),
            Some(1) => "last session 1d ago".to_owned(),
            Some(days) => format!("last session {days}d ago"),
            None => "no recent session".to_owned(),
        };
        format!(
            "{} - {} - {} - {} - score {}",
            self.evidence.id, auth, sessions, recency, self.score
        )
    }
}

/// Result of scoring every supported engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DetectionReport {
    /// Every supported engine, sorted by rank.
    pub engines: Vec<EngineScore>,
    /// Recommended engine; `None` when blocked, waiting or timed out.
    pub recommendation: Option<EngineScore>,
    /// Next usable candidate considered for the margin.
    pub runner_up: Option<EngineScore>,
    /// Score difference against the runner-up.
    pub margin: u32,
    /// Confidence of the recommendation.
    pub confidence: Option<Confidence>,
    /// Overall state.
    pub state: DetectionState,
    /// Time spent collecting evidence.
    pub elapsed_ms: u64,
}

impl DetectionReport {
    /// Recommended engine id, when there is one.
    pub fn recommended_id(&self) -> Option<&str> {
        self.recommendation.as_ref().map(EngineScore::id)
    }

    /// Engines that are installed but have no local credential. Engines whose
    /// login is unchecked are not listed here: they are not known to be signed
    /// out, see [`DetectionReport::manual_login`].
    pub fn needs_login(&self) -> Vec<&EngineScore> {
        self.engines
            .iter()
            .filter(|engine| {
                engine.evidence.installed
                    && !engine.evidence.authenticated
                    && !engine.evidence.login_unchecked
            })
            .collect()
    }

    /// Installed engines whose login the person must confirm in the engine's
    /// own CLI, because sheeps has no safe local check for them.
    pub fn manual_login(&self) -> Vec<&EngineScore> {
        self.engines
            .iter()
            .filter(|engine| engine.evidence.installed && engine.evidence.login_unchecked)
            .collect()
    }

    /// Engines with no binary on `PATH`.
    pub fn missing(&self) -> Vec<&EngineScore> {
        self.engines
            .iter()
            .filter(|engine| !engine.evidence.installed)
            .collect()
    }

    /// Finds one engine by id.
    pub fn engine(&self, id: &str) -> Option<&EngineScore> {
        self.engines.iter().find(|engine| engine.evidence.id == id)
    }
}

/// Scores one engine. `include_history` controls signal `s6`.
pub fn score_engine(evidence: &EngineEvidence, now: Timestamp) -> EngineScore {
    let last_age = evidence
        .last_session
        .and_then(|last| now.duration_since(last));

    let recent_session = last_age.is_some_and(|age| age <= WEEK_MS);
    let s1 = if recent_session { 30 } else { 0 };
    let s2 = match evidence.sessions_30d {
        0 => 0,
        1..=4 => 10,
        5..=19 => 20,
        _ => 30,
    };
    let s3 = match last_age {
        Some(age) if age <= WEEK_MS => 20,
        Some(age) if age <= MONTH_MS => 10,
        _ => 0,
    };
    let s4 = if evidence.authenticated { 10 } else { 0 };
    let s5 = if evidence.declared_default { 10 } else { 0 };
    let s6 = if evidence.shell_mentions_30d.is_some_and(|count| count > 0) {
        10
    } else {
        0
    };

    let score = (s1 + s2 + s3 + s4 + s5 + s6).min(100);
    EngineScore {
        evidence: evidence.clone(),
        candidate: evidence.is_candidate(),
        score,
        signals: vec![
            SignalScore {
                id: "s1".to_owned(),
                points: s1,
            },
            SignalScore {
                id: "s2".to_owned(),
                points: s2,
            },
            SignalScore {
                id: "s3".to_owned(),
                points: s3,
            },
            SignalScore {
                id: "s4".to_owned(),
                points: s4,
            },
            SignalScore {
                id: "s5".to_owned(),
                points: s5,
            },
            SignalScore {
                id: "s6".to_owned(),
                points: s6,
            },
        ],
    }
}

/// Assesses every engine and returns the onboarding recommendation.
pub fn assess(evidence: &[EngineEvidence], now: Timestamp, elapsed_ms: u64) -> DetectionReport {
    let mut engines: Vec<EngineScore> = evidence
        .iter()
        .map(|item| score_engine(item, now))
        .collect();
    engines.sort_by(|left, right| compare_rank(left, right, now));

    let installed = engines.iter().any(|item| item.evidence.installed);
    let candidates: Vec<&EngineScore> = engines.iter().filter(|item| item.candidate).collect();
    let authenticated: Vec<&EngineScore> = candidates
        .iter()
        .copied()
        .filter(|item| item.evidence.authenticated)
        .collect();

    let timed_out = elapsed_ms > DETECTION_BUDGET_MS;
    let state = if timed_out {
        DetectionState::TimedOut
    } else if !installed {
        DetectionState::Blocked
    } else if authenticated.is_empty() {
        // An installed binary without a credential (or without a version
        // answer) is never recommended; it needs a human step first.
        if engines
            .iter()
            .any(|item| item.evidence.installed && item.evidence.authenticated)
        {
            DetectionState::Blocked
        } else {
            DetectionState::WaitingInput
        }
    } else if authenticated.len() == 1 {
        DetectionState::Single
    } else {
        DetectionState::Ready
    };

    if timed_out {
        return DetectionReport {
            engines,
            recommendation: None,
            runner_up: None,
            margin: 0,
            confidence: None,
            state,
            elapsed_ms,
        };
    }

    let recommendation = authenticated.first().map(|item| (*item).clone());
    let runner_up = match recommendation.as_ref() {
        Some(chosen) => candidates
            .iter()
            .copied()
            .find(|item| item.evidence.id != chosen.evidence.id)
            .cloned(),
        None => None,
    };
    let margin = match (&recommendation, &runner_up) {
        (Some(chosen), Some(runner)) => chosen.score.saturating_sub(runner.score),
        (Some(chosen), None) => chosen.score,
        _ => 0,
    };
    let confidence = recommendation
        .as_ref()
        .map(|chosen| confidence_for(chosen.score, margin));

    DetectionReport {
        engines,
        recommendation,
        runner_up,
        margin,
        confidence,
        state,
        elapsed_ms,
    }
}

/// Confidence rule from the product spec.
pub fn confidence_for(score: u32, margin: u32) -> Confidence {
    if score >= 70 && margin >= 20 {
        Confidence::High
    } else if score >= 40 && margin >= 10 {
        Confidence::Medium
    } else {
        Confidence::Low
    }
}

fn compare_rank(left: &EngineScore, right: &EngineScore, now: Timestamp) -> std::cmp::Ordering {
    right
        .score
        .cmp(&left.score)
        .then_with(
            || match (left.evidence.last_session, right.evidence.last_session) {
                (Some(a), Some(b)) => b.cmp(&a),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            },
        )
        .then_with(|| {
            right
                .evidence
                .authenticated
                .cmp(&left.evidence.authenticated)
        })
        .then_with(|| left.evidence.id.cmp(&right.evidence.id))
        .then_with(|| {
            let left_age = left.last_session_age_days(now);
            let right_age = right.last_session_age_days(now);
            left_age.cmp(&right_age)
        })
}

/// Normalizes a display name with the allowlist `[a-z0-9][a-z0-9_-]{0,63}`.
///
/// Workspaces, channels and sheep names all pass through here, so a name can
/// never smuggle a path separator, whitespace, a control character or a
/// unicode format character into the config.
pub fn normalize_display_name(raw: &str) -> Option<String> {
    let value = raw.trim().to_lowercase();
    if value.is_empty() || value.len() > 64 {
        return None;
    }
    let mut chars = value.chars();
    let first = chars.next()?;
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return None;
    }
    if !value
        .chars()
        .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-')
    {
        return None;
    }
    Some(value)
}

/// Lowercase slug used for workspace names derived from a directory.
pub fn normalize_slug(raw: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in raw.trim().to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            slug.push(ch);
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
    }
    let slug = slug.trim_matches(|ch| ch == '-' || ch == '_').to_owned();
    let slug: String = slug.chars().take(64).collect();
    if slug.is_empty() {
        "sheeps".to_owned()
    } else {
        slug
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(millis: u64) -> Timestamp {
        Timestamp::from_millis(millis)
    }

    fn evidence(id: &str) -> EngineEvidence {
        EngineEvidence::new(id)
    }

    fn with_sessions(mut item: EngineEvidence, count: u32, last: Timestamp) -> EngineEvidence {
        item.sessions_7d = count;
        item.sessions_30d = count;
        item.last_session = Some(last);
        item
    }

    #[test]
    fn recent_and_frequent_engine_wins_with_high_confidence() {
        let now = ts(100 * 24 * 60 * 60 * 1_000);
        let day = 24 * 60 * 60 * 1_000;
        let mut first = with_sessions(evidence("opencode"), 12, now.checked_add(0).unwrap());
        first.sessions_7d = 3;
        first.last_session = Some(ts(now.as_millis() - day));
        first.authenticated = true;

        let mut second = with_sessions(evidence("codex"), 1, ts(now.as_millis() - 40 * day));
        second.sessions_7d = 0;
        second.sessions_30d = 0;
        second.authenticated = true;

        let report = assess(&[first, second], now, 100);
        assert_eq!(report.state, DetectionState::Ready);
        assert_eq!(report.recommended_id(), Some("opencode"));
        assert_eq!(report.confidence, Some(Confidence::High));
        let chosen = report.recommendation.expect("recommendation");
        assert_eq!(chosen.points("s1"), 30);
        assert_eq!(chosen.points("s2"), 20);
        assert_eq!(chosen.points("s3"), 20);
        assert_eq!(chosen.points("s4"), 10);
        assert_eq!(chosen.score, 80);
        assert!(report.margin >= 20);
    }

    #[test]
    fn narrow_margin_is_low_confidence() {
        let now = ts(10 * 24 * 60 * 60 * 1_000);
        let mut first = evidence("opencode");
        first.authenticated = true;
        let mut second = evidence("codex");
        second.authenticated = true;

        let report = assess(&[first, second], now, 10);
        assert_eq!(report.state, DetectionState::Ready);
        assert_eq!(report.confidence, Some(Confidence::Low));
        assert_eq!(report.margin, 0);
    }

    #[test]
    fn unauthenticated_top_engine_is_never_recommended() {
        let now = ts(100 * 24 * 60 * 60 * 1_000);
        let day = 24 * 60 * 60 * 1_000;
        let mut busy = with_sessions(evidence("opencode"), 40, ts(now.as_millis() - day));
        busy.authenticated = false;
        let mut quiet = with_sessions(evidence("codex"), 1, ts(now.as_millis() - day));
        quiet.authenticated = true;

        let report = assess(&[busy, quiet], now, 10);
        assert_eq!(report.state, DetectionState::Single);
        assert_eq!(report.recommended_id(), Some("codex"));
        let login = report.needs_login();
        assert_eq!(login.len(), 1);
        assert_eq!(login[0].id(), "opencode");
    }

    #[test]
    fn single_authenticated_engine_skips_detection() {
        let now = ts(1_000);
        let mut only = evidence("claude");
        only.authenticated = true;

        let report = assess(&[only], now, 10);
        assert_eq!(report.state, DetectionState::Single);
        assert_eq!(report.recommended_id(), Some("claude"));
    }

    #[test]
    fn no_usable_engine_is_blocked() {
        let now = ts(1_000);
        let mut missing = evidence("opencode");
        missing.installed = false;
        missing.version = None;

        let report = assess(&[missing], now, 10);
        assert_eq!(report.state, DetectionState::Blocked);
        assert!(report.recommendation.is_none());
        assert_eq!(report.missing().len(), 1);
    }

    #[test]
    fn installed_without_credentials_waits_for_input() {
        let now = ts(1_000);
        let mut installed = evidence("gemini");
        installed.authenticated = false;
        installed.version = Some("1.0.0".to_owned());

        let report = assess(&[installed], now, 10);
        assert_eq!(report.state, DetectionState::WaitingInput);
        assert!(report.recommendation.is_none());
        assert_eq!(report.needs_login().len(), 1);
    }

    #[test]
    fn timeout_falls_back_to_manual_list() {
        let now = ts(1_000);
        let mut first = evidence("opencode");
        first.authenticated = true;
        let mut second = evidence("codex");
        second.authenticated = true;

        let report = assess(&[first, second], now, DETECTION_BUDGET_MS + 1);
        assert_eq!(report.state, DetectionState::TimedOut);
        assert!(report.recommendation.is_none());
    }

    #[test]
    fn score_is_capped_and_history_is_optional() {
        let now = ts(100 * 24 * 60 * 60 * 1_000);
        let day = 24 * 60 * 60 * 1_000;
        let mut item = with_sessions(evidence("codex"), 40, ts(now.as_millis() - day));
        item.authenticated = true;
        item.declared_default = true;
        item.shell_mentions_30d = Some(99);

        let score = score_engine(&item, now);
        assert_eq!(score.score, 100);
        assert_eq!(score.points("s5"), 10);
        assert_eq!(score.points("s6"), 10);
    }

    #[test]
    fn tie_break_uses_most_recent_session_then_alphabetical_order() {
        let now = ts(100 * 24 * 60 * 60 * 1_000);
        let day = 24 * 60 * 60 * 1_000;
        let mut older = with_sessions(evidence("opencode"), 2, ts(now.as_millis() - 5 * day));
        older.authenticated = true;
        let mut newer = with_sessions(evidence("codex"), 2, ts(now.as_millis() - day));
        newer.authenticated = true;

        let report = assess(&[older.clone(), newer.clone()], now, 10);
        assert_eq!(report.recommended_id(), Some("codex"));

        let report = assess(&[older, newer], now, 10);
        assert_eq!(report.recommended_id(), Some("codex"));

        let mut a = evidence("aider");
        a.authenticated = true;
        let mut c = evidence("claude");
        c.authenticated = true;
        let report = assess(&[c, a], now, 10);
        assert_eq!(report.recommended_id(), Some("aider"));
    }

    #[test]
    fn summary_line_is_lowercase_and_has_no_session_content() {
        let now = ts(3 * 24 * 60 * 60 * 1_000);
        let mut item = with_sessions(evidence("opencode"), 12, ts(1_000));
        item.authenticated = true;
        let score = score_engine(&item, now);
        let line = score.summary_line(now);
        assert_eq!(
            line,
            "opencode - authenticated - 12 sessions in 30d - last session 2d ago - score 80"
        );
        assert!(!line.chars().any(char::is_uppercase));
    }

    #[test]
    fn names_are_normalized_to_lowercase() {
        assert_eq!(normalize_display_name(" Bento ").as_deref(), Some("bento"));
        assert_eq!(normalize_display_name("Mimosa"), Some("mimosa".to_owned()));
        assert!(normalize_display_name("   ").is_none());
        assert!(normalize_display_name("two words").is_none());
        assert_eq!(normalize_slug("My Project!"), "my-project");
        assert_eq!(normalize_slug("___"), "sheeps");
        assert_eq!(normalize_slug("!!!"), "sheeps");
    }

    #[test]
    fn display_names_follow_the_allowlist() {
        assert_eq!(normalize_display_name("scout").as_deref(), Some("scout"));
        assert_eq!(
            normalize_display_name("repo_scout-2").as_deref(),
            Some("repo_scout-2")
        );
        assert_eq!(normalize_display_name("7sheep").as_deref(), Some("7sheep"));
        for bad in [
            "-scout",
            "_scout",
            "scout/../",
            "scout fx",
            "scout\nfx",
            "scout\u{200b}fx",
            "scout!",
            "scout#x",
        ] {
            assert!(
                normalize_display_name(bad).is_none(),
                "{bad:?} was accepted"
            );
        }
        let long = "a".repeat(65);
        assert!(normalize_display_name(&long).is_none());
        let limit = "a".repeat(64);
        assert_eq!(normalize_display_name(&limit), Some(limit));
    }

    #[test]
    fn slugs_are_safe_workspace_names() {
        let long = format!("{}!", "A".repeat(80));
        let slug = normalize_slug(&long);
        assert_eq!(slug.chars().count(), 64);
        assert_eq!(
            normalize_display_name(&slug).as_deref(),
            Some(slug.as_str())
        );
        for raw in ["../escape", "My Project!", "-dash-", "___", "!!!"] {
            let slug = normalize_slug(raw);
            assert_eq!(
                normalize_display_name(&slug).as_deref(),
                Some(slug.as_str()),
                "{raw:?} produced an invalid slug {slug:?}"
            );
        }
    }

    #[test]
    fn signal_labels_are_lowercase() {
        for id in ["s1", "s2", "s3", "s4", "s5", "s6"] {
            assert!(!signal_label(id).chars().any(char::is_uppercase));
        }
    }

    #[test]
    fn every_supported_engine_has_a_lowercase_id() {
        for spec in SUPPORTED_ENGINES {
            assert_eq!(spec.id, spec.id.to_lowercase());
            assert_eq!(spec.binary, spec.binary.to_lowercase());
            assert!(spec.install_hint.chars().all(|ch| !ch.is_uppercase()));
            assert!(spec.login_hint.chars().all(|ch| !ch.is_uppercase()));
            assert!(is_supported_engine(spec.id));
        }
    }
}

#[cfg(test)]
mod manual_login_tests {
    use super::*;

    fn now() -> Timestamp {
        Timestamp::from_millis(1_000_000_000)
    }

    /// Installed, login unknown, no version answer: what detection reports for agy.
    fn unchecked(id: &str) -> EngineEvidence {
        let mut item = EngineEvidence::new(id);
        item.version = None;
        item.login_unchecked = true;
        item
    }

    fn verified(id: &str) -> EngineEvidence {
        let mut item = EngineEvidence::new(id);
        item.authenticated = true;
        item
    }

    #[test]
    fn agy_is_the_only_manual_login_engine() {
        let manual: Vec<&str> = SUPPORTED_ENGINES
            .iter()
            .filter(|spec| spec.login_check == LoginCheck::Manual)
            .map(|spec| spec.id)
            .collect();
        assert_eq!(manual, vec!["agy"]);
        assert_eq!(engine_spec("agy").map(|spec| spec.binary), Some("agy"));
        assert!(is_supported_engine("agy"));
        assert!(supported_engine_ids().contains(&"agy"));
    }

    #[test]
    fn unchecked_login_is_neither_signed_in_nor_signed_out() {
        let report = assess(&[unchecked("agy")], now(), 0);
        let agy = report.engine("agy").expect("agy is scored");
        assert!(!agy.evidence.authenticated);
        assert!(!agy.candidate, "no version answer, so never ranked");
        assert!(
            report.needs_login().is_empty(),
            "not reported as signed out"
        );
        assert_eq!(report.manual_login().len(), 1);
        let line = agy.summary_line(now());
        assert!(line.contains("login not checked"), "{line}");
        assert!(!line.contains("needs login"), "{line}");
    }

    #[test]
    fn unchecked_login_never_becomes_the_recommendation() {
        let alone = assess(&[unchecked("agy")], now(), 0);
        assert_eq!(alone.state, DetectionState::WaitingInput);
        assert!(alone.recommendation.is_none());

        let mixed = assess(&[unchecked("agy"), verified("claude")], now(), 0);
        assert_eq!(mixed.recommended_id(), Some("claude"));
        assert!(mixed.runner_up.is_none());
    }

    #[test]
    fn engine_that_is_not_installed_is_not_a_manual_login() {
        let mut missing = unchecked("agy");
        missing.installed = false;
        missing.login_unchecked = false;
        let report = assess(&[missing], now(), 0);
        assert!(report.manual_login().is_empty());
        assert_eq!(report.state, DetectionState::Blocked);
    }
}
