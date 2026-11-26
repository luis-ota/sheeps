//! Local draft, resume point and configuration writes for the onboarding
//! screen.
//!
//! The draft lives in `onboarding.toml` and never creates a workspace,
//! channel or sheep: it holds the single [`OnboardingState`], the brain choice,
//! the one [`ModelPlan`], the project line and the one [`SetupProposal`]. The
//! authoritative `config.toml` is written at activation (flock, workspace,
//! pasture, engine, bento) and again, once, when the human accepts the
//! confirmation card.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sheeps_core::Timestamp;
use sheeps_core::config::{
    BentoConfig, DetectionSummary, EngineConfig, FlockConfig, PastureConfig, SetupConfig,
    SheepsConfig, WorkspaceConfig,
};
use sheeps_core::models::ModelPlan;
use sheeps_core::onboarding::{
    DetectionReport, DetectionSource, EngineScore, OnboardingState, confidence_for, engine_spec,
    is_config_id, is_supported_engine, new_config_id, normalize_slug,
};
use sheeps_core::proposal::{GitState, SetupProposal};

use super::super::detect::LocalEnvironment;
use super::super::write;

/// Everything onboarding needs to resume after `esc`, a reboot or a crash.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(crate) struct Draft {
    pub arrival_seen: bool,
    pub state: Option<OnboardingState>,
    pub flock_id: Option<String>,
    pub workspace_id: Option<String>,
    pub engine: Option<String>,
    pub models: Option<ModelPlan>,
    pub fallback_cli: Option<String>,
    pub project: Option<String>,
    pub proposal: Option<SetupProposal>,
    pub bots_asked: bool,
    pub adjust_rounds: u8,
    pub saved_at: Option<u64>,
}

impl Draft {
    /// Checks every field that comes from an untrusted file. The draft is not
    /// authoritative, but a corrupt draft must never drive a write.
    pub fn validate(&self) -> Result<(), String> {
        if let Some(id) = &self.flock_id {
            validate_ulid(id, "flock id")?;
        }
        if let Some(id) = &self.workspace_id {
            validate_ulid(id, "workspace id")?;
        }
        if let Some(engine) = &self.engine {
            validate_engine(engine)?;
        }
        if let Some(fallback) = &self.fallback_cli {
            validate_engine(fallback)?;
            if Some(fallback) == self.engine.as_ref() {
                return Err("the fallback cli cannot be the brain cli".to_owned());
            }
        }
        if let Some(models) = &self.models {
            validate_model(&models.simple)?;
            validate_model(&models.medium)?;
            validate_model(&models.complex)?;
        }
        if let Some(project) = &self.project {
            if project.chars().count() > 200 {
                return Err("the project line is too long".to_owned());
            }
            if project.chars().any(char::is_control) {
                return Err("the project line has a control character".to_owned());
            }
        }
        if self.adjust_rounds > 3 {
            return Err("the draft has more adjustment rounds than allowed".to_owned());
        }
        if let Some(proposal) = &self.proposal {
            proposal.validate()?;
        }
        Ok(())
    }
}

impl TryFrom<&Draft> for Draft {
    type Error = String;

    fn try_from(draft: &Draft) -> Result<Self, String> {
        draft.validate()?;
        Ok(draft.clone())
    }
}

fn validate_ulid(id: &str, label: &str) -> Result<(), String> {
    if is_config_id(id) {
        Ok(())
    } else {
        Err(format!("the draft {label} is not a ulid"))
    }
}

fn validate_engine(engine: &str) -> Result<(), String> {
    if engine != engine.to_lowercase() || !is_supported_engine(engine) {
        return Err(format!("the draft names an unknown engine `{engine}`"));
    }
    Ok(())
}

fn validate_model(model: &str) -> Result<(), String> {
    if model.is_empty() || model.len() > 128 {
        return Err("the draft has an empty or oversized model id".to_owned());
    }
    if !model.chars().all(|ch| {
        ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '-' | '_' | '.' | ':')
    }) {
        return Err(format!(
            "the draft model `{model}` has an invalid character"
        ));
    }
    Ok(())
}

/// Resolved paths and the environment snapshot used by the screen.
pub(crate) struct Context {
    pub env: LocalEnvironment,
    pub config_path: PathBuf,
    pub draft_path: PathBuf,
    pub workspace_path: PathBuf,
    pub hostname: String,
    pub existing: Option<SheepsConfig>,
    pub draft: Draft,
}

impl Context {
    /// Reads the real environment and the existing config/draft.
    pub fn load(workspace: Option<PathBuf>) -> Result<Self, String> {
        let env = LocalEnvironment::current();
        let config_dir = env
            .config_dir()
            .ok_or_else(|| "could not determine the config directory".to_owned())?;
        let config_path = write::config_path(&config_dir);
        let draft_path = config_dir.join("onboarding.toml");
        let existing = write::read_existing(&config_path)
            .map_err(|error| format!("could not read {}: {error}", config_path.display()))?;
        let draft = read_draft(&draft_path)?;
        let path = workspace.as_ref().unwrap_or(&env.cwd);
        let workspace_path = std::fs::canonicalize(path)
            .map_err(|error| format!("workspace path {} is not usable: {error}", path.display()))?;
        if !workspace_path.is_dir() {
            return Err(format!(
                "workspace path {} is not a directory",
                workspace_path.display()
            ));
        }
        let hostname = env.hostname.clone();
        Ok(Self {
            env,
            config_path,
            draft_path,
            workspace_path,
            hostname,
            existing,
            draft,
        })
    }

    /// Lowercase workspace name derived from the directory, as `sheeps init`
    /// does.
    pub fn workspace_slug(&self) -> String {
        self.workspace_path
            .file_name()
            .and_then(|name| name.to_str())
            .map(normalize_slug)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "sheeps".to_owned())
    }

    /// Persists the draft and its resume point. The state comes from the
    /// screen's single state machine.
    pub fn save_draft(&mut self) -> Result<(), String> {
        self.draft.saved_at = Some(now().as_millis());
        self.draft.validate()?;
        let encoded = toml::to_string_pretty(&self.draft)
            .map_err(|error| format!("could not encode the onboarding draft: {error}"))?;
        let contents = format!(
            "# sheeps onboarding draft - resume point only\n\
             # no credentials are stored here\n\n{encoded}"
        );
        write::write_atomic(&self.draft_path, &contents, true)
            .map_err(|error| format!("could not save {}: {error}", self.draft_path.display()))
    }

    /// Writes the authoritative config at the activation step.
    pub fn activate(
        &mut self,
        engine: &str,
        plan: Option<&ModelPlan>,
        fallback: Option<&str>,
        report: &DetectionReport,
        source: DetectionSource,
    ) -> Result<(), String> {
        let chosen = report
            .engine(engine)
            .ok_or_else(|| format!("engine `{engine}` disappeared from the scan"))?;
        let mut config = self.base_config(engine, plan, fallback, chosen, report, source);
        let bento = config
            .bento
            .as_ref()
            .ok_or_else(|| "activation produced no bento config".to_owned())?;
        if bento.grants_destructive_mutation() {
            return Err(
                "refusing to write a bento config that grants destructive mutations".to_owned(),
            );
        }
        let workspace = config.workspace.as_ref().map(|item| item.name.clone());
        config.setup = Some(SetupConfig {
            state: OnboardingState::TeamChat,
            project: None,
            workspace,
            channels: Vec::new(),
            sheep: Vec::new(),
            bots_talk: false,
            updated_at: Some(now()),
        });
        write::write_config(&self.config_path, &config, true)
            .map_err(|error| format!("could not write {}: {error}", self.config_path.display()))?;
        self.existing = Some(config);
        if let Some(flock) = self.existing.as_ref().and_then(|cfg| cfg.flock.clone()) {
            self.draft.flock_id = Some(flock.id);
        }
        if let Some(workspace) = self.existing.as_ref().and_then(|cfg| cfg.workspace.clone()) {
            self.draft.workspace_id = Some(workspace.id);
        }
        self.draft.state = Some(OnboardingState::TeamChat);
        self.save_draft()
    }

    /// Writes the confirmed team, only after the p1 card. This is the single
    /// write of the final state: nothing calls a second "mark done" step.
    pub fn confirm(&mut self, project: &str, proposal: &SetupProposal) -> Result<(), String> {
        proposal.validate()?;
        let mut config = self
            .existing
            .clone()
            .ok_or_else(|| "no flock config to confirm; activate bento first".to_owned())?;
        if let Some(workspace) = config.workspace.as_mut() {
            workspace.name = proposal.workspace.clone();
        }
        config.setup = Some(SetupConfig {
            state: OnboardingState::Done,
            project: Some(project.to_owned()),
            workspace: Some(proposal.workspace.clone()),
            channels: proposal.channels.clone(),
            sheep: proposal.sheep.clone(),
            bots_talk: proposal.bots_talk,
            updated_at: Some(now()),
        });
        write::write_config(&self.config_path, &config, true)
            .map_err(|error| format!("could not write {}: {error}", self.config_path.display()))?;
        self.existing = Some(config);
        self.draft.state = Some(OnboardingState::Done);
        self.save_draft()
    }

    fn base_config(
        &self,
        engine: &str,
        plan: Option<&ModelPlan>,
        fallback: Option<&str>,
        chosen: &EngineScore,
        report: &DetectionReport,
        source: DetectionSource,
    ) -> SheepsConfig {
        let existing = self.existing.clone().unwrap_or_default();
        let flock_id = existing
            .flock
            .as_ref()
            .map(|flock| flock.id.clone())
            .or_else(|| self.draft.flock_id.clone())
            .unwrap_or_else(new_config_id);
        let workspace_id = existing
            .workspace
            .as_ref()
            .map(|workspace| workspace.id.clone())
            .or_else(|| self.draft.workspace_id.clone())
            .unwrap_or_else(new_config_id);
        let workspace_name = existing
            .workspace
            .as_ref()
            .map(|workspace| workspace.name.clone())
            .unwrap_or_else(|| self.workspace_slug());
        let pasture = existing.pasture.clone().unwrap_or_else(|| PastureConfig {
            path: self.workspace_path.display().to_string(),
            machine: self.hostname.clone(),
            fence: "read".to_owned(),
        });
        let mut bento = BentoConfig::f0(engine).with_fallback(fallback);
        if let Some(plan) = plan {
            bento = bento.with_models(plan);
        }
        let confidence = report
            .confidence
            .unwrap_or_else(|| confidence_for(chosen.score, report.margin));
        let detection = DetectionSummary {
            score: chosen.score,
            confidence,
            margin: report.margin,
            source,
            chosen: engine.to_owned(),
            authenticated: chosen.evidence.authenticated,
            sessions_7d: chosen.evidence.sessions_7d,
            sessions_30d: chosen.evidence.sessions_30d,
            last_session: chosen.evidence.last_session,
            signals: chosen.signals.clone(),
            elapsed_ms: report.elapsed_ms,
            detected_at: now(),
        };
        SheepsConfig {
            flock: Some(FlockConfig { id: flock_id }),
            workspace: Some(WorkspaceConfig {
                id: workspace_id,
                name: workspace_name,
            }),
            pasture: Some(pasture),
            engine: EngineConfig {
                default: Some(engine.to_owned()),
                detection: Some(detection),
            },
            bento: Some(bento),
            ..existing
        }
    }
}

/// Synthetic context used by state-machine tests; no real engine is read.
#[cfg(test)]
impl Context {
    pub(crate) fn synthetic(
        workspace: PathBuf,
        existing: Option<SheepsConfig>,
        draft: Draft,
    ) -> Self {
        let env = LocalEnvironment {
            home: None,
            cwd: workspace.clone(),
            path_dirs: Vec::new(),
            variables: std::collections::BTreeMap::new(),
            hostname: "laptop".to_owned(),
        };
        Self {
            env,
            config_path: workspace.join("config.toml"),
            draft_path: workspace.join("onboarding.toml"),
            workspace_path: workspace,
            hostname: "laptop".to_owned(),
            existing,
            draft,
        }
    }
}

/// Reads the local draft. A missing, unparseable or invalid draft is not an
/// error: the draft is only a resume point, never authoritative, so onboarding
/// starts fresh instead of writing from data it cannot trust.
fn read_draft(path: &Path) -> Result<Draft, String> {
    let contents = match write::read_private(path) {
        Ok(Some(contents)) => contents,
        Ok(None) => return Ok(Draft::default()),
        Err(error) => return Err(format!("could not read {}: {error}", path.display())),
    };
    let parsed: Draft = match toml::from_str(&contents) {
        Ok(parsed) => parsed,
        Err(_) => return Ok(Draft::default()),
    };
    Ok(Draft::try_from(&parsed).unwrap_or_default())
}

/// A git command with the system config, hooks and prompts disabled and a
/// clean environment. Only the working tree status is read, never the network.
fn git_command(path: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-c")
        .arg("core.fsmonitor=false")
        .arg("-c")
        .arg("core.pager=cat")
        .arg("-C")
        .arg(path)
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

/// Local Git state of the pasture. Reads only the working tree status with no
/// network access; a missing `git` or a non-repository is `None`.
pub(crate) fn git_state(path: &Path) -> Option<GitState> {
    let inside = git_command(path)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .ok()?;
    if !inside.status.success() || String::from_utf8_lossy(&inside.stdout).trim() != "true" {
        return None;
    }
    let status = git_command(path)
        .args(["status", "--porcelain"])
        .output()
        .ok()?;
    if !status.status.success() {
        return None;
    }
    if status.stdout.iter().any(|byte| !byte.is_ascii_whitespace()) {
        Some(GitState::Dirty)
    } else {
        Some(GitState::Clean)
    }
}

/// Install lines for engines that are not on `PATH`.
pub(crate) fn missing_lines(report: &DetectionReport) -> Vec<String> {
    report
        .missing()
        .iter()
        .filter_map(|engine| engine_spec(engine.id()))
        .map(|spec| format!("{} - {}", spec.id, spec.install_hint))
        .collect()
}

/// Exact login lines for engines that are installed but not authenticated.
pub(crate) fn login_lines(report: &DetectionReport) -> Vec<String> {
    report
        .needs_login()
        .iter()
        .filter_map(|engine| engine_spec(engine.id()))
        .map(|spec| format!("{} - {}", spec.id, spec.login_hint))
        .collect()
}

pub(crate) fn now() -> Timestamp {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
        .min(u128::from(u64::MAX)) as u64;
    Timestamp::from_millis(millis)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sheeps_core::onboarding::OnboardingState;
    use sheeps_core::proposal::{GitState, SetupProposal, SetupSheep};

    fn proposal() -> SetupProposal {
        SetupProposal::suggest(
            "a control plane",
            "sheeps",
            Some(GitState::Dirty),
            "opencode",
        )
    }

    #[test]
    fn draft_roundtrips_and_rebuilds_the_proposal() {
        let draft = Draft {
            state: Some(OnboardingState::Proposal),
            engine: Some("opencode".to_owned()),
            models: ModelPlan::defaults("opencode"),
            project: Some("a control plane".to_owned()),
            proposal: Some(proposal()),
            bots_asked: true,
            ..Draft::default()
        };
        draft.validate().expect("valid draft");
        let encoded = toml::to_string_pretty(&draft).expect("encode");
        let decoded: Draft = toml::from_str(&encoded).expect("decode");
        assert_eq!(decoded, draft);
    }

    #[test]
    fn an_empty_draft_is_valid() {
        Draft::default().validate().expect("empty draft");
    }

    #[test]
    fn draft_rejects_unknown_engines_and_invalid_names() {
        let mut draft = Draft {
            engine: Some("../evil".to_owned()),
            ..Draft::default()
        };
        assert!(draft.validate().is_err());

        draft.engine = Some("opencode".to_owned());
        draft.fallback_cli = Some("opencode".to_owned());
        assert!(draft.validate().is_err());

        draft.fallback_cli = None;
        draft.project = Some("line\u{1b}[2J".to_owned());
        assert!(draft.validate().is_err());

        draft.project = None;
        let mut bad = proposal();
        bad.channels.push("bad name".to_owned());
        draft.proposal = Some(bad);
        assert!(draft.validate().is_err());
    }

    #[test]
    fn draft_rejects_a_foreign_fence_and_too_many_channels() {
        let mut draft = Draft {
            proposal: Some(proposal()),
            ..Draft::default()
        };
        if let Some(proposal) = draft.proposal.as_mut() {
            proposal.sheep[0].fence = "act".to_owned();
        }
        assert!(draft.validate().is_err());

        if let Some(proposal) = draft.proposal.as_mut() {
            proposal.sheep[0].fence = "read".to_owned();
            proposal.channels = vec![
                "sheeps".to_owned(),
                "reviews".to_owned(),
                "releases".to_owned(),
                "ops".to_owned(),
            ];
        }
        assert!(draft.validate().is_err());
    }

    #[test]
    fn incomplete_proposal_is_rejected_by_validate() {
        let mut bad = proposal();
        bad.sheep[0].channel = "missing".to_owned();
        assert!(bad.validate().is_err());
    }

    #[test]
    fn draft_limits_are_enforced() {
        let long_project = Draft {
            project: Some("a".repeat(201)),
            ..Draft::default()
        };
        assert!(long_project.validate().is_err());

        let too_many_rounds = Draft {
            adjust_rounds: 4,
            ..Draft::default()
        };
        assert!(too_many_rounds.validate().is_err());

        let bad_id = Draft {
            flock_id: Some("../etc/passwd".to_owned()),
            ..Draft::default()
        };
        assert!(bad_id.validate().is_err());

        let bad_model = Draft {
            models: Some(ModelPlan {
                simple: "Model With Space".to_owned(),
                medium: "deepseek-v4.1-flash".to_owned(),
                complex: "deepseek-v4-pro".to_owned(),
            }),
            ..Draft::default()
        };
        assert!(bad_model.validate().is_err());

        let good_models = Draft {
            models: Some(ModelPlan {
                simple: "glm-5.3-flash".to_owned(),
                medium: "deepseek-v4.1-flash".to_owned(),
                complex: "deepseek-v4-pro".to_owned(),
            }),
            ..Draft::default()
        };
        good_models
            .validate()
            .expect("known model ids are accepted");
    }

    #[test]
    fn an_untrusted_draft_is_discarded() {
        let dir = std::env::temp_dir().join(format!(
            "sheeps-onboarding-draft-{}-{}",
            std::process::id(),
            now().as_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let path = dir.join("onboarding.toml");

        // An old schema with an unknown field and an invalid engine cannot
        // drive a write; the screen starts fresh.
        write_private(&path, "stage = \"welcome\"\nengine = \"../evil\"\n");
        assert_eq!(read_draft(&path).unwrap(), Draft::default());

        write_private(&path, "state = \"done\"\nengine = \"../evil\"\n");
        assert_eq!(read_draft(&path).unwrap(), Draft::default());

        write_private(&path, "state = \"done\"\nengine = \"opencode\"\n");
        let draft = read_draft(&path).unwrap();
        assert_eq!(draft.state, Some(OnboardingState::Done));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_plain_directory_is_not_a_git_repo() {
        let dir = std::env::temp_dir().join(format!(
            "sheeps-onboarding-git-{}-{}",
            std::process::id(),
            now().as_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(git_state(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Writes a draft-shaped file with the private mode the reader expects,
    /// independent of the ambient umask.
    fn write_private(path: &Path, contents: &str) {
        std::fs::write(path, contents).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    #[test]
    fn setup_sheep_is_serializable_once() {
        let sheep = SetupSheep {
            name: "scout".to_owned(),
            template: "repo-scout".to_owned(),
            fence: "read".to_owned(),
            channel: "sheeps".to_owned(),
            cli: "opencode".to_owned(),
        };
        let encoded = toml::to_string_pretty(&sheep).expect("encode");
        let decoded: SetupSheep = toml::from_str(&encoded).expect("decode");
        assert_eq!(decoded, sheep);
    }
}
