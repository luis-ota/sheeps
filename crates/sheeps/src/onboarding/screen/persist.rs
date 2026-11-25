//! Local draft, resume point and configuration writes for the onboarding
//! screen.
//!
//! The draft lives in `onboarding.toml` and never creates a workspace,
//! channel or sheep. The authoritative `config.toml` is written at activation
//! (flock, workspace, pasture, engine, bento) and again when the human accepts
//! the confirmation card (the team draft becomes `confirmed`).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sheeps_core::Timestamp;
use sheeps_core::config::{
    BentoConfig, DetectionSummary, EngineConfig, FlockConfig, PastureConfig, SetupConfig,
    SetupSheepConfig, SheepsConfig, WorkspaceConfig,
};
use sheeps_core::models::ModelPlan;
use sheeps_core::onboarding::{
    DetectionReport, DetectionSource, EngineScore, confidence_for, engine_spec, new_config_id,
    normalize_slug,
};
use sheeps_core::proposal::{GitState, SetupProposal};

use super::super::detect::LocalEnvironment;
use super::super::write;

/// One sheep of the persisted draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(crate) struct DraftSheep {
    pub name: String,
    pub template: String,
    pub fence: String,
    pub channel: String,
    pub cli: String,
}

impl Default for DraftSheep {
    fn default() -> Self {
        Self {
            name: String::new(),
            template: String::new(),
            fence: "read".to_owned(),
            channel: String::new(),
            cli: String::new(),
        }
    }
}

/// Everything onboarding needs to resume after `esc`, a reboot or a crash.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(crate) struct Draft {
    pub arrival_seen: bool,
    pub stage: Option<String>,
    pub flock_id: Option<String>,
    pub workspace_id: Option<String>,
    pub engine: Option<String>,
    pub simple_model: Option<String>,
    pub medium_model: Option<String>,
    pub complex_model: Option<String>,
    pub fallback_cli: Option<String>,
    pub project: Option<String>,
    pub workspace_name: Option<String>,
    pub channels: Vec<String>,
    pub sheep: Vec<DraftSheep>,
    pub bots_talk: Option<bool>,
    pub adjust_rounds: u8,
    pub saved_at: Option<u64>,
}

impl Draft {
    /// Copies the suggestion into the draft.
    pub fn from_proposal(project: &str, proposal: &SetupProposal, bots_talk: Option<bool>) -> Self {
        Self {
            project: Some(project.to_owned()),
            workspace_name: Some(proposal.workspace.clone()),
            channels: proposal.channels.clone(),
            sheep: proposal
                .sheep
                .iter()
                .map(|sheep| DraftSheep {
                    name: sheep.name.clone(),
                    template: sheep.template.clone(),
                    fence: sheep.fence.clone(),
                    channel: sheep.channel.clone(),
                    cli: sheep.cli.clone(),
                })
                .collect(),
            bots_talk,
            ..Self::default()
        }
    }

    /// Proposal rebuilt from the draft, when it is complete.
    pub fn proposal(&self) -> Option<SetupProposal> {
        let workspace = self.workspace_name.clone()?;
        if self.channels.is_empty() {
            return None;
        }
        Some(SetupProposal {
            workspace,
            channels: self.channels.clone(),
            sheep: self
                .sheep
                .iter()
                .map(|sheep| sheeps_core::proposal::SetupSheep {
                    name: sheep.name.clone(),
                    template: sheep.template.clone(),
                    fence: sheep.fence.clone(),
                    channel: sheep.channel.clone(),
                    cli: sheep.cli.clone(),
                })
                .collect(),
            bots_talk: self.bots_talk.unwrap_or(false),
        })
    }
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

    /// Persists the draft and its resume point.
    pub fn save_draft(&mut self, stage: &str) -> Result<(), String> {
        self.draft.stage = Some(stage.to_owned());
        self.draft.saved_at = Some(now().as_millis());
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
        plan: &ModelPlan,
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
        config.setup = Some(SetupConfig {
            state: "team_chat".to_owned(),
            status: "draft".to_owned(),
            project: None,
            workspace: config.workspace.as_ref().map(|item| item.name.clone()),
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
        self.save_draft("team_chat")
    }

    /// Writes the confirmed team, only after the p1 card.
    pub fn confirm(&mut self, project: &str, proposal: &SetupProposal) -> Result<(), String> {
        let mut config = self
            .existing
            .clone()
            .ok_or_else(|| "no flock config to confirm; activate bento first".to_owned())?;
        if let Some(workspace) = config.workspace.as_mut() {
            workspace.name = proposal.workspace.clone();
        }
        config.setup = Some(SetupConfig {
            state: "setup_done".to_owned(),
            status: "confirmed".to_owned(),
            project: Some(project.to_owned()),
            workspace: Some(proposal.workspace.clone()),
            channels: proposal.channels.clone(),
            sheep: proposal
                .sheep
                .iter()
                .map(|sheep| SetupSheepConfig {
                    name: sheep.name.clone(),
                    template: sheep.template.clone(),
                    fence: sheep.fence.clone(),
                    channel: sheep.channel.clone(),
                    cli: sheep.cli.clone(),
                })
                .collect(),
            bots_talk: proposal.bots_talk,
            updated_at: Some(now()),
        });
        write::write_config(&self.config_path, &config, true)
            .map_err(|error| format!("could not write {}: {error}", self.config_path.display()))?;
        self.existing = Some(config);
        self.save_draft("setup_done")
    }

    /// Records a resume point without touching the authoritative config.
    pub fn mark_done(&mut self) -> Result<(), String> {
        if let Some(config) = self.existing.as_mut() {
            if let Some(setup) = config.setup.as_mut() {
                setup.state = "setup_done".to_owned();
            }
        }
        if let Some(config) = self.existing.as_ref() {
            write::write_config(&self.config_path, config, true).map_err(|error| {
                format!("could not write {}: {error}", self.config_path.display())
            })?;
        }
        self.save_draft("setup_done")
    }

    fn base_config(
        &self,
        engine: &str,
        plan: &ModelPlan,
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
            bento: Some(
                BentoConfig::f0(engine)
                    .with_models(plan)
                    .with_fallback(fallback)
                    .activate(),
            ),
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

fn read_draft(path: &Path) -> Result<Draft, String> {
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Draft::default()),
        Err(error) => return Err(format!("could not read {}: {error}", path.display())),
    };
    toml::from_str(&contents).map_err(|error| {
        format!(
            "could not parse {}: {}",
            path.display(),
            error.to_string().to_lowercase()
        )
    })
}

/// Local Git state of the pasture. Reads only the working tree status with no
/// network access; a missing `git` or a non-repository is `None`.
pub(crate) fn git_state(path: &Path) -> Option<GitState> {
    let inside = Command::new("git")
        .args([
            "-C",
            &path.display().to_string(),
            "rev-parse",
            "--is-inside-work-tree",
        ])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !inside.status.success() || String::from_utf8_lossy(&inside.stdout).trim() != "true" {
        return None;
    }
    let status = Command::new("git")
        .args(["-C", &path.display().to_string(), "status", "--porcelain"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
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

    #[test]
    fn draft_roundtrips_and_rebuilds_the_proposal() {
        let proposal = SetupProposal::suggest(
            "a control plane",
            "sheeps",
            Some(GitState::Dirty),
            "opencode",
        );
        let mut draft = Draft::from_proposal("a control plane", &proposal, Some(false));
        draft.stage = Some("proposal".to_owned());
        let encoded = toml::to_string_pretty(&draft).expect("encode");
        let decoded: Draft = toml::from_str(&encoded).expect("decode");
        assert_eq!(decoded.proposal(), Some(proposal));
        assert_eq!(decoded.stage.as_deref(), Some("proposal"));
    }

    #[test]
    fn incomplete_draft_has_no_proposal() {
        assert!(Draft::default().proposal().is_none());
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
}
