//! Third-party integrations: the owner's official vendor CLIs.
//!
//! Each integration is detected by a validated executable, probed through a
//! read-only command whose answer carries no credential, and granted by the
//! owner. sheeps never reads, copies or writes a token; the vendor CLI keeps its
//! own store. Install and login are shown as the exact official command and run
//! only after the owner confirms, in the foreground terminal, where every prompt
//! is theirs. Adding an integration means implementing [`Integration`] and
//! listing it in [`registry`].

pub mod cli;
mod install;
mod parse;
pub(crate) mod process;
pub mod store;
mod tools;

#[cfg(test)]
pub(crate) mod tests;

use sheeps_core::integrations::IntegrationsConfig;

use self::install::Tools;
pub(crate) use self::process::ExternalCommand;
use self::process::{Found, Trusted};
#[cfg(test)]
pub use self::store::authorize_integration_action;

/// What the owner sees for one integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// The vendor CLI is not on a trusted PATH entry.
    NotInstalled,
    /// Installed, but the CLI reports no usable login (or an expired one).
    NeedsAuth,
    /// Installed and logged in; the owner has not activated it.
    Inactive,
    /// Installed, logged in and activated by the owner.
    Active,
    /// The check failed; the summary says why, without secrets.
    Error,
}

impl State {
    /// Lowercase badge text. Color is never the only signal.
    pub fn label(self) -> &'static str {
        match self {
            Self::NotInstalled => "not installed",
            Self::NeedsAuth => "needs auth",
            Self::Inactive => "inactive",
            Self::Active => "active",
            Self::Error => "error",
        }
    }
}

/// An operation the owner can request for an integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Runs the official install command after confirmation.
    Install,
    /// Runs the official interactive login after confirmation.
    Reauthenticate,
    /// Records the owner's permission. Writes config only.
    Activate,
    /// Removes the owner's permission. Writes config only.
    Deactivate,
    /// Probes this integration again.
    Refresh,
}

impl Action {
    /// Lowercase button text.
    pub fn label(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Reauthenticate => "reauthenticate",
            Self::Activate => "activate",
            Self::Deactivate => "deactivate",
            Self::Refresh => "refresh",
        }
    }
}

/// Result of an integration's read-only login probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Auth {
    /// The CLI reports a usable login. `detail` is a short fixed phrase.
    Signed { detail: String },
    /// The CLI reports no login, or an expired one.
    Missing { reason: &'static str },
    /// The probe could not decide. `reason` is fixed text, never tool output.
    Unknown { reason: &'static str },
}

/// Everything the TUI and the CLI show about one integration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub id: &'static str,
    pub name: &'static str,
    pub state: State,
    pub summary: String,
    pub details: Vec<String>,
    pub actions: Vec<Action>,
    /// Official install command, when sheeps can run it with trusted executables.
    pub install: Option<ExternalCommand>,
    /// Official interactive login, when the state needs one.
    pub login: Option<ExternalCommand>,
    pub docs: &'static str,
}

/// One official vendor CLI. Implementors never print or store a credential.
pub trait Integration {
    /// Stable lowercase id, used in config and on the command line.
    fn id(&self) -> &'static str;
    /// Display name, lowercase.
    fn name(&self) -> &'static str;
    /// Executable name on PATH.
    fn binary(&self) -> &'static str;
    /// Official documentation, shown to the owner.
    fn docs(&self) -> &'static str;
    /// Read-only login probe on a trusted executable. Its output is parsed and
    /// then dropped.
    fn auth(&self, binary: &Trusted) -> Auth;
    /// Arguments of the official interactive login.
    fn login_args(&self) -> &'static [&'static str];
    /// Arguments that print the version.
    fn version_args(&self) -> &'static [&'static str] {
        &["--version"]
    }
    /// Official install command, or `None` for a manual step.
    fn install(&self, tools: &Tools) -> Option<ExternalCommand> {
        install::install_command(self.id(), tools)
    }
}

/// The integrations sheeps knows about, in presentation order.
pub fn registry() -> Vec<Box<dyn Integration>> {
    let integrations: Vec<Box<dyn Integration>> = vec![
        Box::new(tools::Instabox),
        Box::new(tools::Stripe),
        Box::new(tools::Github),
        Box::new(tools::Rclone),
        Box::new(tools::Gcloud),
    ];
    integrations
}

/// `(id, name, docs)` of every integration, in presentation order.
pub fn catalog() -> Vec<(&'static str, &'static str, &'static str)> {
    registry()
        .iter()
        .map(|integration| (integration.id(), integration.name(), integration.docs()))
        .collect()
}

/// Whether `id` names a registered integration.
pub fn is_known(id: &str) -> bool {
    registry().iter().any(|integration| integration.id() == id)
}

/// Probes one integration against the owner's grants. Detects the tools itself,
/// so it can run on a background thread.
pub fn probe_one(id: &str, config: &IntegrationsConfig) -> Report {
    let Some(integration) = registry().into_iter().find(|item| item.id() == id) else {
        return failed_report("unknown", "unknown", "", "unknown integration");
    };
    let tools = Tools::detect();
    let active = config
        .grant(integration.id())
        .is_some_and(|grant| grant.active);
    let found = process::find_on_path(integration.binary());
    report_for(integration.as_ref(), found, active, &tools)
}

/// Probes every integration in parallel, in presentation order.
pub fn probe_all(config: &IntegrationsConfig) -> Vec<Report> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = catalog()
            .into_iter()
            .map(|(id, _, _)| scope.spawn(move || probe_one(id, config)))
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("probe thread"))
            .collect()
    })
}

/// A report for a check that could not finish. The owner sees the reason and
/// can refresh.
pub fn failed_report(
    id: &'static str,
    name: &'static str,
    docs: &'static str,
    summary: &str,
) -> Report {
    Report {
        id,
        name,
        state: State::Error,
        summary: crate::sanitize::text(summary),
        details: vec![format!("docs: {docs}")],
        actions: vec![Action::Refresh],
        install: None,
        login: None,
        docs,
    }
}

/// Builds the report for one integration from what was found on disk.
///
/// The probe runs only on a trusted executable. A refused or missing one is
/// never run. Summary and detail lines are sanitized here, so the screen and
/// the JSON output receive only clean text.
pub fn report_for(
    integration: &dyn Integration,
    found: Found,
    active: bool,
    tools: &Tools,
) -> Report {
    let mut report = Report {
        id: integration.id(),
        name: integration.name(),
        state: State::Error,
        summary: String::new(),
        details: Vec::new(),
        actions: vec![Action::Refresh],
        install: None,
        login: None,
        docs: integration.docs(),
    };
    match found {
        Found::Missing => {
            report.state = State::NotInstalled;
            report.summary = format!("{} is not on PATH", integration.binary());
            report.install = integration.install(tools);
            report.actions = vec![Action::Install, Action::Refresh];
            report.details.push(match &report.install {
                Some(command) => format!("install: {}", command.display()),
                None => manual_install_line(),
            });
        }
        Found::Refused(reason) => {
            report.summary = format!("cli refused: {reason}");
            report
                .details
                .push("the executable is not trusted, so nothing was run".to_owned());
        }
        Found::Trusted(binary) => {
            report.details.push(format!(
                "version: {}",
                version(&binary, integration.version_args())
            ));
            report.details.push(grant_line(active));
            match integration.auth(&binary) {
                Auth::Signed { detail } => {
                    report.state = if active {
                        State::Active
                    } else {
                        State::Inactive
                    };
                    report.summary = format!("signed in · {detail}");
                    report.actions = if active {
                        vec![Action::Deactivate, Action::Refresh]
                    } else {
                        vec![Action::Activate, Action::Refresh]
                    };
                }
                Auth::Missing { reason } => {
                    report.state = State::NeedsAuth;
                    report.summary = reason.to_owned();
                    report.login = Some(ExternalCommand::new(
                        binary.clone(),
                        integration
                            .login_args()
                            .iter()
                            .map(|arg| (*arg).to_owned())
                            .collect(),
                    ));
                    report.actions = if active {
                        vec![Action::Reauthenticate, Action::Deactivate, Action::Refresh]
                    } else {
                        vec![Action::Reauthenticate, Action::Refresh]
                    };
                }
                Auth::Unknown { reason } => {
                    report.summary = reason.to_owned();
                }
            }
        }
    }
    report.details.push(format!("docs: {}", report.docs));
    report.summary = crate::sanitize::text(&report.summary);
    report.details = report
        .details
        .iter()
        .map(|line| crate::sanitize::text(line))
        .collect();
    report
}

/// Updates a report after the owner activated or deactivated it locally. No
/// probe runs: only the badge, the actions and the grant line change.
pub fn set_granted(report: &mut Report, active: bool) {
    match (report.state, active) {
        (State::Inactive, true) => {
            report.state = State::Active;
            report.actions = vec![Action::Deactivate, Action::Refresh];
        }
        (State::Active, false) => {
            report.state = State::Inactive;
            report.actions = vec![Action::Activate, Action::Refresh];
        }
        _ => {}
    }
    for line in report.details.iter_mut() {
        if line.starts_with("grant:") {
            *line = grant_line(active);
        }
    }
}

fn grant_line(active: bool) -> String {
    if active {
        "grant: active, recorded by the owner".to_owned()
    } else {
        "grant: not active".to_owned()
    }
}

fn manual_install_line() -> String {
    if cfg!(target_os = "linux") {
        "install: no trusted install command here; follow the official guide".to_owned()
    } else {
        "install: automatic install needs linux; follow the official guide".to_owned()
    }
}

/// First line of the CLI's version output, sanitized and capped. A line that
/// looks like a credential is never shown.
fn version(binary: &Trusted, args: &[&str]) -> String {
    process::probe(
        binary,
        args,
        process::VERSION_LIMIT,
        process::VERSION_TIMEOUT,
    )
    .ok()
    .and_then(|output| {
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_owned)
    })
    .filter(|line| !looks_like_secret(line))
    .map(|line| crate::sanitize::text(&line).chars().take(80).collect())
    .unwrap_or_else(|| "unknown".to_owned())
}

/// A word of 24 or more token characters is treated as a credential.
fn looks_like_secret(text: &str) -> bool {
    text.split_whitespace().any(|word| {
        word.len() >= 24
            && word
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    })
}

/// `1 box` or `3 boxes`, with the owner's wording chosen by the caller.
fn count_phrase(count: usize, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {many}")
    }
}
