//! Local draft, resume point and configuration writes for the onboarding
//! screen.
//!
//! The draft lives in `onboarding.toml` and never creates a workspace,
//! channel or sheep: it holds the single [`OnboardingState`], the brain choice,
//! the one [`ModelPlan`], the project facts and the one [`SetupProposal`]. The
//! authoritative `config.toml` is written once, after the human accepts the
//! confirmation card.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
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
use sheeps_core::project::ProjectFacts;
use sheeps_core::proposal::SetupProposal;

use super::super::catalog::EngineModels;
use super::super::detect::LocalEnvironment;
use super::super::write;

/// Result of verifying the local engine binary and runtime availability during activation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ActivationCheck {
    pub hc_available: bool,
}

/// Everything revalidated and frozen by the confirmation card.
pub(crate) struct Confirmation<'a> {
    /// One-line project description.
    pub project: &'a str,
    /// The exact accepted draft.
    pub proposal: &'a SetupProposal,
    /// Bento's brain CLI.
    pub engine: &'a str,
    /// Optional concrete model tiers.
    pub plan: Option<&'a ModelPlan>,
    /// Optional authenticated fallback CLI.
    pub fallback: Option<&'a str>,
    /// Fresh local detection evidence.
    pub report: &'a DetectionReport,
    /// Where the brain choice came from.
    pub source: DetectionSource,
    /// Fresh local model configuration.
    pub catalogs: &'a BTreeMap<String, EngineModels>,
}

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
    pub facts: Option<ProjectFacts>,
    pub proposal: Option<SetupProposal>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recommended_tools: Vec<String>,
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
            for model in [
                models.simple.as_deref(),
                models.medium.as_deref(),
                models.complex.as_deref(),
            ]
            .into_iter()
            .flatten()
            {
                validate_model(model)?;
            }
        }
        if let Some(project) = &self.project {
            if project.chars().count() > 200 {
                return Err("the project line is too long".to_owned());
            }
            if project.chars().any(char::is_control) {
                return Err("the project line has a control character".to_owned());
            }
        }
        validate_recommended_tools(&self.recommended_tools)?;
        if self.adjust_rounds > 3 {
            return Err("the draft has more adjustment rounds than allowed".to_owned());
        }
        if let Some(facts) = &self.facts {
            facts.validate()?;
        }
        if let Some(proposal) = &self.proposal {
            proposal.validate()?;
        }
        Ok(())
    }
}

pub(super) fn validate_recommended_tools(tools: &[String]) -> Result<(), String> {
    if tools.len() > 4
        || tools.iter().any(|tool| {
            tool.trim().is_empty()
                || tool.chars().count() > 40
                || tool.chars().any(char::is_control)
        })
    {
        return Err("invalid recommended tools in team draft".to_owned());
    }
    Ok(())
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
    if sheeps_core::models::is_valid_model_id(model) {
        Ok(())
    } else {
        Err(format!(
            "the draft model `{model}` has an invalid character"
        ))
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
    /// Test contexts never rescan the real process environment.
    pub synthetic: bool,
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
            synthetic: false,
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

    /// Verifies the chosen engine binary on disk, checks `hc` availability, and
    /// records activation in the local draft. No flock, workspace, pasture or
    /// sheep exists until the human accepts the confirmation card.
    pub fn activate(
        &mut self,
        engine: &str,
        plan: Option<&ModelPlan>,
        fallback: Option<&str>,
        _report: &DetectionReport,
        _source: DetectionSource,
    ) -> Result<ActivationCheck, String> {
        let hc_available = if self.synthetic {
            false
        } else {
            let binary = engine_spec(engine)
                .map(|spec| spec.binary)
                .unwrap_or(engine);
            if super::super::detect::find_binary(&self.env, binary).is_none() {
                return Err(format!("engine binary `{binary}` is not reachable on path"));
            }
            super::super::detect::find_binary(&self.env, "hc").is_some()
        };
        let chosen = self
            .existing
            .as_ref()
            .and_then(|config| config.flock.as_ref())
            .map(|flock| flock.id.clone())
            .or_else(|| self.draft.flock_id.clone())
            .unwrap_or_else(new_config_id);
        let workspace = self
            .existing
            .as_ref()
            .and_then(|config| config.workspace.as_ref())
            .map(|workspace| workspace.id.clone())
            .or_else(|| self.draft.workspace_id.clone())
            .unwrap_or_else(new_config_id);
        self.draft.flock_id = Some(chosen);
        self.draft.workspace_id = Some(workspace);
        self.draft.engine = Some(engine.to_owned());
        self.draft.models = plan.cloned();
        self.draft.fallback_cli = fallback.map(str::to_owned);
        self.draft.state = Some(OnboardingState::TeamChat);
        self.save_draft()?;
        Ok(ActivationCheck { hc_available })
    }

    /// Writes the confirmed team, only after the p1 card. This is the first
    /// authoritative config write in the conversational path.
    pub fn confirm(&mut self, confirmation: Confirmation<'_>) -> Result<(), String> {
        let Confirmation {
            project: project_text,
            proposal,
            engine,
            plan,
            fallback,
            report,
            source,
            catalogs,
        } = confirmation;
        proposal.validate()?;
        validate_against_environment(
            engine,
            plan,
            fallback,
            proposal,
            report,
            catalogs,
            self.existing.as_ref(),
        )?;
        let chosen = report
            .engine(engine)
            .ok_or_else(|| format!("engine `{engine}` disappeared from the scan"))?;
        let mut config = self.base_config(engine, plan, fallback, chosen, report, source);
        let bento = config
            .bento
            .as_ref()
            .ok_or_else(|| "confirmation produced no bento config".to_owned())?;
        if bento.grants_destructive_mutation() {
            return Err(
                "refusing to write a bento config that grants destructive mutations".to_owned(),
            );
        }
        if let Some(workspace) = config.workspace.as_mut() {
            workspace.name = proposal.workspace.clone();
        }
        config.setup = Some(SetupConfig {
            state: OnboardingState::Done,
            project: Some(project_text.to_owned()),
            workspace: Some(proposal.workspace.clone()),
            channels: proposal.channels.clone(),
            sheep: proposal.sheep.clone(),
            bots_talk: proposal.bots_talk,
            updated_at: Some(now()),
        });
        // Register bots in the flock store before writing `config.toml` or
        // advancing the draft to `Done`. `register_confirmed_bots` is
        // idempotent on `NameInUse`/`NameArchived`, so a failure here leaves
        // `config.toml` untouched, matching `Stage::Failed`'s guarantee that
        // nothing was written to config.
        self.register_confirmed_bots(proposal)?;
        // The draft records the confirmed state before the authoritative write.
        // A crash between the two leaves `Done` without a confirmed config, which
        // `Screen::new` already resumes at the card. A failed save stops here.
        let previous = self.draft.state;
        self.draft.state = Some(OnboardingState::Done);
        if let Err(error) = self.save_draft() {
            self.draft.state = previous;
            return Err(error);
        }
        let written = crate::config_store::with_lock(&self.config_path, || {
            if self.existing.is_some() {
                write::write_config(&self.config_path, &config, true)
            } else {
                write::write_new_config(&self.config_path, &config)
            }
            .map_err(|error| error.to_string())
        });
        if let Err(error) = written {
            let failure = format!("could not write {}: {error}", self.config_path.display());
            self.draft.state = previous;
            return match self.save_draft() {
                Ok(()) => Err(failure),
                Err(restore) => Err(format!("{failure}; {restore}")),
            };
        }
        self.existing = Some(config);
        Ok(())
    }

    fn register_confirmed_bots(&self, proposal: &SetupProposal) -> Result<(), String> {
        let state_path = if self.synthetic {
            self.workspace_path.join("state.sqlite3")
        } else {
            crate::paths::state_dir()
                .ok_or_else(|| "could not determine the state directory".to_owned())?
                .join("state.sqlite3")
        };
        let mut store = sheeps_store::Store::open(&state_path)
            .map_err(|error| format!("could not open the flock store: {error}"))?;
        let timestamp = now();
        let names = std::iter::once("bento").chain(proposal.sheep.iter().map(|s| s.name.as_str()));
        for name in names {
            match crate::bots::add(&mut store, name, timestamp) {
                Ok(_)
                | Err(crate::bots::BotsError::NameInUse(_))
                | Err(crate::bots::BotsError::NameArchived(_)) => {}
                Err(crate::bots::BotsError::InvalidName(err)) => {
                    return Err(format!("could not register sheep `{name}`: {err}"));
                }
                Err(crate::bots::BotsError::NotFound(err)) => {
                    return Err(format!("could not register sheep `{name}`: {err}"));
                }
                Err(crate::bots::BotsError::Store(err)) => {
                    return Err(format!("could not register sheep `{name}`: {err}"));
                }
            }
        }
        Ok(())
    }
}

fn validate_against_environment(
    engine: &str,
    plan: Option<&ModelPlan>,
    fallback: Option<&str>,
    proposal: &SetupProposal,
    report: &DetectionReport,
    catalogs: &BTreeMap<String, EngineModels>,
    existing: Option<&SheepsConfig>,
) -> Result<(), String> {
    let require_authenticated = |id: &str| -> Result<(), String> {
        let score = report
            .engine(id)
            .ok_or_else(|| format!("engine `{id}` disappeared from the scan"))?;
        if score.evidence.login_unchecked {
            // Installed, with a login only the engine's own CLI can confirm.
            // The person chose it on the screen, so it is accepted as unchecked.
            return Ok(());
        }
        if !score.evidence.authenticated || !score.candidate {
            return Err(format!("engine `{id}` is not authenticated and ready"));
        }
        Ok(())
    };
    require_authenticated(engine)?;
    if let Some(fallback) = fallback {
        require_authenticated(fallback)?;
        if fallback == engine {
            return Err("the fallback cli cannot be the brain cli".to_owned());
        }
        if !catalogs
            .get(fallback)
            .is_some_and(|models| models.has_models())
        {
            return Err(format!(
                "fallback cli `{fallback}` has no locally verified model catalog"
            ));
        }
    }
    if let Some(plan) = plan {
        for model in [
            plan.simple.as_deref(),
            plan.medium.as_deref(),
            plan.complex.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if !model_known(engine, model, catalogs, existing) {
                return Err(format!(
                    "model `{model}` is not in the local config for `{engine}`"
                ));
            }
        }
    }
    for sheep in &proposal.sheep {
        require_authenticated(&sheep.cli)?;
        if let Some(model) = &sheep.model {
            if !model_known(&sheep.cli, model, catalogs, existing) {
                return Err(format!(
                    "model `{model}` is not in the local config for `{}`",
                    sheep.cli
                ));
            }
        }
    }
    Ok(())
}

/// Whether `model` belongs to `engine`. A model id is only evidence for the
/// engine that owns it: a bento plan of another CLI never validates a sheep
/// that runs `engine`, even when the id text is identical.
fn model_known(
    engine: &str,
    model: &str,
    catalogs: &BTreeMap<String, EngineModels>,
    existing: Option<&SheepsConfig>,
) -> bool {
    let observed = catalogs
        .get(engine)
        .is_some_and(|models| models.models.iter().any(|item| item == model));
    let bento_plan = existing
        .and_then(|config| config.bento.as_ref())
        .filter(|bento| bento.engine == engine)
        .and_then(|bento| bento.models.as_ref())
        .is_some_and(|plan| {
            [
                plan.simple.as_deref(),
                plan.medium.as_deref(),
                plan.complex.as_deref(),
            ]
            .into_iter()
            .flatten()
            .any(|item| item == model)
        });
    let setup_sheep = existing
        .and_then(|config| config.setup.as_ref())
        .is_some_and(|setup| {
            setup
                .sheep
                .iter()
                .any(|sheep| sheep.cli == engine && sheep.model.as_deref() == Some(model))
        });
    observed || bento_plan || setup_sheep
}

impl Context {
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
            login_unchecked: chosen.evidence.login_unchecked,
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
            credentials: std::collections::BTreeSet::new(),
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
            synthetic: true,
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

/// Install lines for engines that are not on `PATH`.
pub(crate) fn missing_lines(report: &DetectionReport) -> Vec<String> {
    report
        .missing()
        .iter()
        .filter_map(|engine| engine_spec(engine.id()))
        .map(|spec| format!("{} - {}", spec.id, spec.install_hint))
        .collect()
}

/// Exact login lines. Installed engines without a credential read
/// `needs login: <id> - <hint>`; engines whose login sheeps cannot check read
/// `login not checked: <id> - <hint>`, so an unknown login is never shown as
/// a signed-out one.
pub(crate) fn login_lines(report: &DetectionReport) -> Vec<String> {
    let needs = report
        .needs_login()
        .into_iter()
        .filter_map(|engine| engine_spec(engine.id()))
        .map(|spec| format!("needs login: {} - {}", spec.id, spec.login_hint));
    let unchecked = report
        .manual_login()
        .into_iter()
        .filter_map(|engine| engine_spec(engine.id()))
        .map(|spec| format!("login not checked: {} - {}", spec.id, spec.login_hint));
    needs.chain(unchecked).collect()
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
    use sheeps_core::project::{GitState, ProjectFacts};
    use sheeps_core::proposal::{SetupProposal, SetupSheep};

    fn proposal() -> SetupProposal {
        let mut facts = ProjectFacts::plain("sheeps");
        facts.git = Some(GitState::Dirty);
        SetupProposal::suggest("fix a control plane", &facts, "opencode", None)
    }

    #[test]
    fn draft_roundtrips_and_rebuilds_the_proposal() {
        let draft = Draft {
            state: Some(OnboardingState::Proposal),
            engine: Some("opencode".to_owned()),
            models: Some(ModelPlan::uniform(Some("provider/model".to_owned()))),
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
                simple: Some("Model With Space".to_owned()),
                medium: Some("deepseek-v4.1-flash".to_owned()),
                complex: Some("deepseek-v4-pro".to_owned()),
            }),
            ..Draft::default()
        };
        assert!(bad_model.validate().is_err());

        let good_models = Draft {
            models: Some(ModelPlan {
                simple: Some("glm-5.3-flash".to_owned()),
                medium: Some("deepseek-v4.1-flash".to_owned()),
                complex: Some("deepseek-v4-pro".to_owned()),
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
        assert_eq!(super::super::super::project::git_state(&dir), None);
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

    /// Regression: a model id validates a sheep only for the engine that owns it.
    #[test]
    fn model_known_is_scoped_to_the_engine_that_owns_the_model() {
        let mut claude = EngineModels::new("claude");
        claude.add_model("claude-sonnet-model");
        let mut catalogs = BTreeMap::new();
        catalogs.insert("claude".to_owned(), claude);
        assert!(model_known(
            "claude",
            "claude-sonnet-model",
            &catalogs,
            None
        ));
        assert!(!model_known(
            "opencode",
            "claude-sonnet-model",
            &catalogs,
            None
        ));

        let plan = ModelPlan::uniform(Some("provider/model".to_owned()));
        let existing = SheepsConfig {
            bento: Some(BentoConfig::f0("opencode").with_models(&plan)),
            ..SheepsConfig::default()
        };
        let empty = BTreeMap::new();
        assert!(model_known(
            "opencode",
            "provider/model",
            &empty,
            Some(&existing)
        ));
        assert!(!model_known(
            "claude",
            "provider/model",
            &empty,
            Some(&existing)
        ));
    }

    #[test]
    fn setup_sheep_is_serializable_once() {
        let sheep = SetupSheep {
            name: "scout".to_owned(),
            template: "repo-scout".to_owned(),
            fence: "read".to_owned(),
            channel: "sheeps".to_owned(),
            cli: "opencode".to_owned(),
            model: Some("provider/model".to_owned()),
        };
        let encoded = toml::to_string_pretty(&sheep).expect("encode");
        let decoded: SetupSheep = toml::from_str(&encoded).expect("decode");
        assert_eq!(decoded, sheep);
    }

    #[test]
    fn confirm_does_not_write_config_when_bot_registration_fails() {
        let dir = std::env::temp_dir().join(format!(
            "sheeps-onboarding-confirm-fail-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("state.sqlite3")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }

        let mut ctx = Context::synthetic(
            dir.clone(),
            None,
            Draft {
                state: Some(OnboardingState::Confirming),
                ..Draft::default()
            },
        );
        let timestamp = now();
        let mut evidence = sheeps_core::onboarding::EngineEvidence::new("opencode");
        evidence.authenticated = true;
        evidence.sessions_30d = 4;
        evidence.sessions_7d = 1;
        evidence.last_session = Some(timestamp);
        let report = sheeps_core::onboarding::assess(&[evidence], timestamp, 10);
        let proposal = proposal();
        let catalogs = BTreeMap::new();

        let result = ctx.confirm(Confirmation {
            project: "fix a control plane",
            proposal: &proposal,
            engine: "opencode",
            plan: None,
            fallback: None,
            report: &report,
            source: DetectionSource::Detection,
            catalogs: &catalogs,
        });

        assert!(result.is_err(), "expected bot registration failure");
        assert!(
            !ctx.config_path.exists(),
            "config.toml must not be written when bot registration fails"
        );
        assert!(ctx.existing.is_none());
        assert_eq!(ctx.draft.state, Some(OnboardingState::Confirming));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_recommended_tools_enforces_limits_and_characters() {
        assert!(validate_recommended_tools(&[]).is_ok());
        assert!(
            validate_recommended_tools(&[
                "gh".to_owned(),
                "linear".to_owned(),
                "posthog".to_owned(),
                "a".repeat(40),
            ])
            .is_ok()
        );

        // More than 4 tools.
        assert!(
            validate_recommended_tools(&[
                "a".to_owned(),
                "b".to_owned(),
                "c".to_owned(),
                "d".to_owned(),
                "e".to_owned(),
            ])
            .is_err()
        );

        // Empty or whitespace-only tool name.
        assert!(validate_recommended_tools(&["".to_owned()]).is_err());
        assert!(validate_recommended_tools(&["   ".to_owned()]).is_err());

        // Tool name exceeding 40 characters.
        assert!(validate_recommended_tools(&["x".repeat(41)]).is_err());

        // Control characters in tool name.
        assert!(validate_recommended_tools(&["gh\ncli".to_owned()]).is_err());
        assert!(validate_recommended_tools(&["gh\u{1b}[2J".to_owned()]).is_err());

        // Draft::validate delegates to validate_recommended_tools.
        let mut draft = Draft {
            recommended_tools: vec!["gh".to_owned(), "bad\ntool".to_owned()],
            ..Draft::default()
        };
        assert!(draft.validate().is_err());
        draft.recommended_tools = vec!["gh".to_owned(), "cargo-nextest".to_owned()];
        assert!(draft.validate().is_ok());
    }
}
