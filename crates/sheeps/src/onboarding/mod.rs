//! `sheeps init` — the `f0` onboarding path.
//!
//! Detects the most-used local engine from metadata, shows the evidence and
//! confidence, asks for one confirmation and writes a read-only Bento config.
//! It never writes to an engine config, never starts a login, never calls the
//! network and never grants a destructive mutation.

mod catalog;
mod detect;
mod project;
mod prompt;
pub(crate) mod screen;
pub(crate) mod write;

use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use sheeps_core::Timestamp;
use sheeps_core::config::{
    BentoConfig, DetectionSummary, EngineConfig, FlockConfig, PastureConfig, SetupConfig,
    SheepsConfig, WorkspaceConfig,
};
use sheeps_core::models::ModelPlan;
use sheeps_core::onboarding::{
    Confidence, DEFAULT_BENTO_NAME, DetectionReport, DetectionSource, DetectionState, EngineScore,
    OnboardingState, confidence_for, engine_spec, is_supported_engine, new_config_id,
    normalize_slug, supported_engine_ids,
};
use sheeps_core::proposal::SetupProposal;

use detect::LocalEnvironment;

const EXIT_OK: u8 = 0;
const EXIT_USAGE: u8 = 2;
const EXIT_WAITING: u8 = 3;
const EXIT_FAILURE: u8 = 4;
const EXIT_TIMEOUT: u8 = 5;
const EXIT_INTERRUPTED: u8 = 130;

/// Arguments accepted by `sheeps init`.
#[derive(Debug, Clone, Default)]
pub(crate) struct InitOptions {
    /// Explicit engine id; skips the recommendation.
    pub engine: Option<String>,
    /// Workspace path; defaults to the current directory.
    pub workspace: Option<PathBuf>,
    /// Accept every default without prompting.
    pub no_input: bool,
    /// Emit one JSON object per step instead of human text.
    pub json: bool,
    /// Include shell-history command counts (signal `s6`, off by default).
    pub scan_history: bool,
}

/// Runs onboarding and returns the process exit code.
pub(crate) fn run(options: &InitOptions) -> u8 {
    match run_inner(options) {
        Ok(code) => code,
        Err(error) => {
            report_error(options, &error);
            error.code()
        }
    }
}

#[derive(Debug)]
enum InitError {
    Usage(String),
    Blocked(String),
    Waiting(String),
    TimedOut(String),
    Failure(String),
    Interrupted,
}

impl InitError {
    fn code(&self) -> u8 {
        match self {
            Self::Usage(_) => EXIT_USAGE,
            Self::Blocked(_) | Self::Waiting(_) => EXIT_WAITING,
            Self::TimedOut(_) => EXIT_TIMEOUT,
            Self::Failure(_) => EXIT_FAILURE,
            Self::Interrupted => EXIT_INTERRUPTED,
        }
    }

    fn message(&self) -> &str {
        match self {
            Self::Usage(message)
            | Self::Blocked(message)
            | Self::Waiting(message)
            | Self::TimedOut(message)
            | Self::Failure(message) => message,
            Self::Interrupted => "interrupted",
        }
    }

    fn state(&self) -> &'static str {
        match self {
            Self::Usage(_) => "invalid",
            Self::Blocked(_) => "blocked",
            Self::Waiting(_) => "waiting_input",
            Self::TimedOut(_) => "timed_out",
            Self::Failure(_) => "failed",
            Self::Interrupted => "interrupted",
        }
    }
}

fn run_inner(options: &InitOptions) -> Result<u8, InitError> {
    let env = LocalEnvironment::current();
    let config_dir = env
        .config_dir()
        .ok_or_else(|| InitError::Failure("could not determine the config directory".to_owned()))?;
    let config_path = write::config_path(&config_dir);

    if let Some(existing) = write::read_existing(&config_path).map_err(|error| {
        InitError::Failure(format!("could not read {}: {error}", config_path.display()))
    })? {
        report_existing(options, &config_path, &existing);
        return Ok(EXIT_OK);
    }

    let forced = forced_engine(options, &env)?;
    let report = detect::detect(&env, options.scan_history);
    let now = now();

    if options.json {
        print_json_step(
            "detect",
            json!({
                "state": report.state.as_str(),
                "elapsed_ms": report.elapsed_ms,
                "engines": report.engines.iter().map(json_engine).collect::<Vec<_>>(),
            }),
        );
    } else {
        print_detection(&report);
    }

    let (chosen_id, source) = match forced {
        Some((id, source)) => {
            validate_forced(&report, &id)?;
            (id, source)
        }
        None => choose_engine(options, &report)?,
    };
    let chosen = report.engine(&chosen_id).cloned().ok_or_else(|| {
        InitError::Failure(format!("engine `{chosen_id}` disappeared from the scan"))
    })?;

    if !options.json {
        print_evidence(&report, &chosen, source);
    }

    let workspace_path = resolve_workspace(options, &env)?;
    let machine = env.hostname.clone();
    let workspace_name = workspace_name(&workspace_path);
    let facts = project::scan(&workspace_path)
        .map_err(|error| InitError::Failure(format!("could not inspect the project: {error}")))?;
    let catalogs = catalog::discover(&env, &workspace_path);
    let plan = catalogs
        .get(&chosen_id)
        .and_then(|models| models.default_model())
        .map(|model| ModelPlan::uniform(Some(model.to_owned())));
    let fallback = report
        .engines
        .iter()
        .find(|engine| {
            engine.id() != chosen_id
                && engine.evidence.authenticated
                && engine.candidate
                && catalogs
                    .get(engine.id())
                    .is_some_and(|models| models.has_models())
        })
        .map(|engine| engine.id().to_owned());
    let proposal = SetupProposal::suggest(
        "",
        &facts,
        &chosen_id,
        plan.as_ref().and_then(|plan| plan.medium.as_deref()),
    );
    proposal.validate().map_err(InitError::Failure)?;
    let flock_id = new_config_id();
    let workspace_id = new_config_id();
    let confidence = report
        .confidence
        .unwrap_or_else(|| confidence_for(chosen.score, report.margin));

    let detection = DetectionSummary {
        score: chosen.score,
        confidence,
        margin: report.margin,
        source,
        chosen: chosen_id.clone(),
        authenticated: chosen.evidence.authenticated,
        login_unchecked: chosen.evidence.login_unchecked,
        sessions_7d: chosen.evidence.sessions_7d,
        sessions_30d: chosen.evidence.sessions_30d,
        last_session: chosen.evidence.last_session,
        signals: chosen.signals.clone(),
        elapsed_ms: report.elapsed_ms,
        detected_at: now,
    };
    let mut bento = BentoConfig::f0(chosen_id.clone()).with_fallback(fallback.as_deref());
    if let Some(plan) = &plan {
        bento = bento.with_models(plan);
    }
    if bento.grants_destructive_mutation() {
        return Err(InitError::Failure(
            "refusing to write a bento config that grants destructive mutations".to_owned(),
        ));
    }
    let config = SheepsConfig {
        flock: Some(FlockConfig {
            id: flock_id.clone(),
        }),
        workspace: Some(WorkspaceConfig {
            id: workspace_id.clone(),
            name: workspace_name.clone(),
        }),
        pasture: Some(PastureConfig {
            path: workspace_path.display().to_string(),
            machine: machine.clone(),
            fence: "read".to_owned(),
        }),
        engine: EngineConfig {
            default: Some(chosen_id.clone()),
            detection: Some(detection),
        },
        bento: Some(bento),
        setup: Some(SetupConfig {
            workspace: Some(workspace_name.clone()),
            channels: proposal.channels.clone(),
            sheep: proposal.sheep.clone(),
            ..SetupConfig::new(OnboardingState::Done)
        }),
        ..SheepsConfig::default()
    };

    match write::write_new_config(&config_path, &config) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let existing = write::read_existing(&config_path).map_err(|error| {
                InitError::Failure(format!("could not read {}: {error}", config_path.display()))
            })?;
            if let Some(existing) = existing {
                report_existing(options, &config_path, &existing);
                return Ok(EXIT_OK);
            }
            return Err(InitError::Failure(format!(
                "could not create a new config at {}",
                config_path.display()
            )));
        }
        Err(error) => {
            return Err(InitError::Failure(format!(
                "could not write {}: {error}",
                config_path.display()
            )));
        }
    }

    if options.json {
        print_json_step(
            "confirm",
            json!({
                "state": "ready",
                "engine": &chosen_id,
                "confidence": confidence.as_str(),
                "source": source.as_str(),
                "score": chosen.score,
                "margin": report.margin,
            }),
        );
        print_json_step(
            "write",
            json!({
                "state": "ready",
                "path": config_path.display().to_string(),
                "fence": "read",
                "phase": "f0",
            }),
        );
        print_json_final(json!({
            "step": "done",
            "state": "ready",
            "flock_id": flock_id,
            "capataz_id": "capataz",
            "bento": {
                "display_name": DEFAULT_BENTO_NAME,
                "engine": &chosen_id,
                "models": &plan,
                "fallback_cli": &fallback,
                "fence": "read",
                "phase": "f0",
            },
            "workspace": {
                "id": workspace_id,
                "name": workspace_name,
            },
            "pasture": {
                "path": workspace_path.display().to_string(),
                "machine": machine,
            },
            "engine": {
                "default": &chosen_id,
            },
            "detection": {
                "score": chosen.score,
                "confidence": confidence.as_str(),
                "margin": report.margin,
                "source": source.as_str(),
                "state": report.state.as_str(),
                "sessions_7d": chosen.evidence.sessions_7d,
                "sessions_30d": chosen.evidence.sessions_30d,
                "elapsed_ms": report.elapsed_ms,
            },
            "config_path": config_path.display().to_string(),
        }));
    } else {
        print_created(&config_path, &config, &workspace_path);
    }

    Ok(EXIT_OK)
}

fn now() -> Timestamp {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
        .min(u128::from(u64::MAX)) as u64;
    Timestamp::from_millis(millis)
}

fn forced_engine(
    options: &InitOptions,
    env: &LocalEnvironment,
) -> Result<Option<(String, DetectionSource)>, InitError> {
    let from_flag = options
        .engine
        .as_ref()
        .map(|value| (value.trim().to_lowercase(), DetectionSource::Flag));
    let from_env = env
        .var("SHEEPS_ENGINE")
        .map(|value| (value.trim().to_lowercase(), DetectionSource::Env));
    let forced = from_flag.or(from_env);
    if let Some((id, _)) = forced.as_ref().filter(|(id, _)| !is_supported_engine(id)) {
        return Err(InitError::Usage(format!(
            "unknown engine `{id}`; supported: {}",
            supported_list()
        )));
    }
    Ok(forced)
}

fn validate_forced(report: &DetectionReport, id: &str) -> Result<(), InitError> {
    let engine = report.engine(id).ok_or_else(|| {
        InitError::Usage(format!(
            "unknown engine `{id}`; supported: {}",
            supported_list()
        ))
    })?;
    if !engine.evidence.installed {
        return Err(InitError::Usage(format!(
            "engine `{id}` is not installed; supported: {}",
            supported_list()
        )));
    }
    if engine.evidence.login_unchecked {
        // Named explicitly by the person: the login is confirmed in the
        // engine's own CLI, and sheeps never runs it during detection.
        return Ok(());
    }
    if !engine.evidence.authenticated {
        return Err(InitError::Waiting(format!(
            "engine `{id}` needs login before sheeps init can use it"
        )));
    }
    if !engine.candidate {
        return Err(InitError::Waiting(format!(
            "engine `{id}` did not answer --version; check the installation"
        )));
    }
    Ok(())
}

fn choose_engine(
    options: &InitOptions,
    report: &DetectionReport,
) -> Result<(String, DetectionSource), InitError> {
    match report.state {
        DetectionState::Blocked => Err(InitError::Blocked(
            "no supported engine is installed; install one and run sheeps init again".to_owned(),
        )),
        DetectionState::WaitingInput => Err(InitError::Waiting(
            "no authenticated engine found; sign in to one and run sheeps init again".to_owned(),
        )),
        DetectionState::TimedOut => {
            if !is_interactive(options) {
                return Err(InitError::TimedOut(
                    "engine detection timed out; run sheeps init interactively or pass --engine"
                        .to_owned(),
                ));
            }
            confirm_engine(report, None)
        }
        DetectionState::Single | DetectionState::Ready => {
            let recommended = report.recommendation.as_ref().ok_or_else(|| {
                InitError::Failure("detection found no recommendation".to_owned())
            })?;
            if !is_interactive(options) {
                if report.state == DetectionState::Ready
                    && report.confidence == Some(Confidence::Low)
                {
                    return Err(InitError::Waiting(format!(
                        "low confidence; pass --engine <id> to choose explicitly (recommended: {})",
                        recommended.id()
                    )));
                }
                return Ok((recommended.id().to_owned(), DetectionSource::Detection));
            }
            confirm_engine(report, Some(recommended.id()))
        }
    }
}

fn is_interactive(options: &InitOptions) -> bool {
    !options.no_input && !options.json && io::stdin().is_terminal() && io::stdout().is_terminal()
}

fn confirm_engine(
    report: &DetectionReport,
    recommended: Option<&str>,
) -> Result<(String, DetectionSource), InitError> {
    let fallback = recommended
        .map(str::to_owned)
        .or_else(|| {
            report
                .engines
                .iter()
                .find(|engine| engine.evidence.authenticated && engine.candidate)
                .map(|engine| engine.id().to_owned())
        })
        .ok_or_else(|| InitError::Waiting("no authenticated engine to choose".to_owned()))?;

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();
    for _ in 0..3 {
        match prompt::read_choice(&mut reader, &mut writer, &fallback) {
            Ok(prompt::Choice::Accept) => {
                return Ok((fallback, DetectionSource::Detection));
            }
            Ok(prompt::Choice::Quit) => return Err(InitError::Interrupted),
            Ok(prompt::Choice::Engine(id)) => {
                if !prompt::is_known_engine(&id) {
                    let _ = writeln!(
                        writer,
                        "unknown engine `{id}`; supported: {}",
                        prompt::supported_list()
                    );
                    continue;
                }
                let Some(engine) = report.engine(&id) else {
                    let _ = writeln!(writer, "engine `{id}` is not available");
                    continue;
                };
                if !engine.evidence.installed {
                    let _ = writeln!(writer, "engine `{id}` is not installed");
                    continue;
                }
                if !engine.evidence.authenticated && !engine.evidence.login_unchecked {
                    let _ = writeln!(writer, "engine `{id}` needs login");
                    continue;
                }
                return Ok((id, DetectionSource::Human));
            }
            Err(error) => {
                return Err(InitError::Failure(format!(
                    "could not read the confirmation: {error}"
                )));
            }
        }
    }
    Err(InitError::Waiting(
        "no valid engine chosen after three attempts".to_owned(),
    ))
}

fn resolve_workspace(options: &InitOptions, env: &LocalEnvironment) -> Result<PathBuf, InitError> {
    let path = options.workspace.as_ref().unwrap_or(&env.cwd);
    let path = fs::canonicalize(path).map_err(|error| {
        InitError::Usage(format!(
            "workspace path {} is not usable: {error}",
            path.display()
        ))
    })?;
    if !path.is_dir() {
        return Err(InitError::Usage(format!(
            "workspace path {} is not a directory",
            path.display()
        )));
    }
    Ok(path)
}

fn workspace_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(normalize_slug)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "sheeps".to_owned())
}

fn supported_list() -> String {
    supported_engine_ids().join(", ")
}

fn print_detection(report: &DetectionReport) {
    println!("sheeps init - f0");
    println!();
    println!("checking local engines (read-only, no network)");
    println!();
    let now = now();
    for engine in &report.engines {
        if engine.evidence.installed {
            println!("  {}", engine.summary_line(now));
        } else if let Some(spec) = engine_spec(engine.id()) {
            println!("  {} - not installed - {}", spec.id, spec.install_hint);
        }
    }
    println!();
    match report.state {
        DetectionState::TimedOut => {
            println!("detection timed out; choose an engine from the list");
        }
        DetectionState::Blocked => {
            println!("no supported engine is installed");
            for engine in report.missing() {
                if let Some(spec) = engine_spec(engine.id()) {
                    println!("  {} - {}", spec.id, spec.install_hint);
                }
            }
        }
        DetectionState::WaitingInput => {
            println!("no authenticated engine found");
            for engine in report.needs_login() {
                println!("  {} - needs login", engine.id());
            }
            for engine in report.manual_login() {
                if let Some(spec) = engine_spec(engine.id()) {
                    println!(
                        "  {} - login not checked: {} (then pass --engine {})",
                        spec.id, spec.login_hint, spec.id
                    );
                }
            }
        }
        DetectionState::Single => {
            println!("detection skipped - one authenticated engine");
        }
        DetectionState::Ready => {}
    }
}

fn print_evidence(report: &DetectionReport, chosen: &EngineScore, source: DetectionSource) {
    if matches!(report.state, DetectionState::Ready | DetectionState::Single) {
        if source == DetectionSource::Detection {
            println!("recommendation: {}", chosen.id());
        } else {
            println!("chosen: {}", chosen.id());
        }
        let confidence = report
            .confidence
            .unwrap_or_else(|| confidence_for(chosen.score, report.margin));
        println!(
            "  score {} - margin {} - {} confidence - source {}",
            chosen.score, report.margin, confidence, source
        );
        for signal in &chosen.signals {
            if signal.points > 0 {
                println!("  {} {}: +{}", signal.id, signal.label(), signal.points);
            }
        }
        println!();
    }
}

fn print_created(config_path: &Path, config: &SheepsConfig, pasture: &Path) {
    let flock_id = config
        .flock
        .as_ref()
        .map(|flock| flock.id.as_str())
        .unwrap_or("unknown");
    let workspace_name = config
        .workspace
        .as_ref()
        .map(|workspace| workspace.name.as_str())
        .unwrap_or("unknown");
    let machine = config
        .pasture
        .as_ref()
        .map(|pasture| pasture.machine.as_str())
        .unwrap_or("unknown");
    let engine = config.engine.default.as_deref().unwrap_or("unknown");
    println!("created {}", config_path.display());
    println!("  flock       {flock_id}");
    println!("  workspace   {workspace_name}");
    println!("  pasture     {}", pasture.display());
    println!("  machine     {machine}");
    println!("  engine      {engine}");
    if let Some(model) = config
        .bento
        .as_ref()
        .and_then(|bento| bento.models.as_ref())
        .and_then(|plan| plan.medium.as_deref())
    {
        println!("  model       {model}");
    }
    println!(
        "  fallback    {}",
        config
            .bento
            .as_ref()
            .and_then(|bento| bento.fallback_cli.as_deref())
            .unwrap_or("none")
    );
    println!("  bento       {DEFAULT_BENTO_NAME} (capataz) - fence read - f0");
    println!("  mutations   read only - destructive actions are denied");
    println!("next: sheeps doctor");
}

fn report_existing(options: &InitOptions, path: &Path, config: &SheepsConfig) {
    let engine = config.engine.default.as_deref().unwrap_or("unknown");
    if options.json {
        print_json_final(json!({
            "step": "done",
            "state": "ready",
            "existing": true,
            "config_path": path.display().to_string(),
            "flock_id": config.flock.as_ref().map(|flock| flock.id.clone()),
            "engine": {"default": engine},
            "bento": config.bento.as_ref().map(|bento| json!({
                "display_name": &bento.display_name,
                "engine": &bento.engine,
                "fence": &bento.fence,
                "phase": &bento.phase,
            })),
            "workspace": config.workspace.as_ref().map(|workspace| json!({
                "id": &workspace.id,
                "name": &workspace.name,
            })),
            "pasture": config.pasture.as_ref().map(|pasture| json!({
                "path": &pasture.path,
                "machine": &pasture.machine,
            })),
        }));
    } else {
        println!("flock already initialized at {}", path.display());
        println!("  engine      {engine}");
        if let Some(bento) = &config.bento {
            println!(
                "  bento       {} ({}) - fence {} - {}",
                bento.display_name, bento.id, bento.fence, bento.phase
            );
        }
        println!("next: sheeps doctor");
    }
}

fn report_error(options: &InitOptions, error: &InitError) {
    if options.json {
        print_json_final(json!({
            "step": "done",
            "state": error.state(),
            "reason": error.message(),
        }));
    } else {
        eprintln!("sheeps init: {}", crate::sanitize::text(error.message()));
        if matches!(error, InitError::Blocked(_)) {
            eprintln!("supported engines: {}", supported_list());
        }
    }
}

fn json_engine(engine: &EngineScore) -> Value {
    json!({
        "id": engine.id(),
        "installed": engine.evidence.installed,
        "authenticated": engine.evidence.authenticated,
        "login_unchecked": engine.evidence.login_unchecked,
        "status": if engine.evidence.authenticated {
            "authenticated"
        } else if engine.evidence.login_unchecked {
            "login_not_checked"
        } else if engine.evidence.installed {
            "needs_login"
        } else {
            "not_installed"
        },
        "version": engine.evidence.version,
        "sessions_7d": engine.evidence.sessions_7d,
        "sessions_30d": engine.evidence.sessions_30d,
        "last_session": engine.evidence.last_session,
        "candidate": engine.candidate,
        "score": engine.score,
        "signals": engine.signals.iter().map(|signal| json!({
            "id": signal.id,
            "points": signal.points,
        })).collect::<Vec<_>>(),
    })
}

fn print_json_step(step: &str, mut value: Value) {
    if let Some(object) = value.as_object_mut() {
        object.insert("step".to_owned(), Value::String(step.to_owned()));
    }
    println!("{value}");
}

fn print_json_final(value: Value) {
    println!("{value}");
}
