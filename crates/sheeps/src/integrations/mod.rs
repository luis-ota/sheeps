//! Third-party integrations: the owner's official vendor CLIs.
//!
//! Each integration is detected by a validated path, probed through a read-only
//! command whose answer carries no credential, and granted by the owner. sheeps
//! never reads, copies or writes a token; the vendor CLI keeps its own store.
//! Install and login are shown as the exact official command and run only after
//! the owner confirms, in the foreground terminal, where every prompt is theirs.
//! Adding an integration means implementing [`Integration`] and listing it in
//! [`registry`]; the TUI and the CLI render it without changes.

pub mod cli;
mod install;
mod parse;
mod process;
pub mod store;
mod tools;

#[cfg(test)]
mod tests;

use std::path::Path;

use sheeps_core::integrations::IntegrationsConfig;

use crate::accounts::PinnedExecutable;

use self::install::Manager;
pub(crate) use self::process::ExternalCommand;
use self::process::Found;

/// What the owner sees for one integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// The vendor CLI is not on a trusted PATH directory.
    NotInstalled,
    /// Installed, but the CLI reports no usable login.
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
    /// Probes again.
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
    /// Official install command, when sheeps can run it for this system.
    pub install: Option<ExternalCommand>,
    /// Official interactive login, when the state needs one.
    pub login: Option<ExternalCommand>,
    pub docs: &'static str,
}

/// One official vendor CLI. Implementors never print or store a credential.
pub trait Integration {
    /// Stable lowercase id, used in config and on the command line.
    fn id(&self) -> &'static str;
    /// Display name.
    fn name(&self) -> &'static str;
    /// Executable name on PATH.
    fn binary(&self) -> &'static str;
    /// Official documentation, shown to the owner.
    fn docs(&self) -> &'static str;
    /// Read-only login probe. Its output is parsed and then dropped.
    fn auth(&self, binary: &PinnedExecutable) -> Auth;
    /// Official interactive login command for this binary.
    fn login(&self, binary: &Path) -> ExternalCommand;
    /// Arguments that print the version.
    fn version_args(&self) -> &'static [&'static str] {
        &["--version"]
    }
    /// Official package-manager install command, or `None` for a manual step.
    fn install(&self, manager: Option<Manager>) -> Option<ExternalCommand> {
        let argv = manager.and_then(|manager| install::recipe(self.id(), manager))?;
        ExternalCommand::from_argv(argv)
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

/// Whether `id` names a registered integration.
pub fn is_known(id: &str) -> bool {
    registry().iter().any(|integration| integration.id() == id)
}

/// Probes every registered integration against the owner's grants.
pub fn probe_all(config: &IntegrationsConfig) -> Vec<Report> {
    let manager = install::detect_manager();
    registry()
        .iter()
        .map(|integration| {
            let active = config
                .grant(integration.id())
                .is_some_and(|grant| grant.active);
            let found = process::find_on_path(integration.binary());
            report_for(integration.as_ref(), found, active, manager)
        })
        .collect()
}

/// Builds the report for one integration from what was found on disk.
///
/// The probe runs only on a trusted, pinned executable. A refused or missing
/// executable is never run.
pub fn report_for(
    integration: &dyn Integration,
    found: Found,
    active: bool,
    manager: Option<Manager>,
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
            report.install = integration.install(manager);
            report.actions = vec![Action::Install, Action::Refresh];
            report.details.push(match &report.install {
                Some(command) => format!("install: {}", command.display()),
                None => "install: no automatic command here; follow the official guide".to_owned(),
            });
        }
        Found::Refused(reason) => {
            report.summary = format!("cli refused: {reason}");
            report
                .details
                .push("the executable is not trusted, so nothing was run".to_owned());
        }
        Found::Trusted(binary, path) => {
            report.details.push(format!(
                "version: {}",
                version(&binary, integration.version_args())
            ));
            report.details.push(if active {
                "grant: active, recorded by the owner".to_owned()
            } else {
                "grant: not active".to_owned()
            });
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
                    report.login = Some(integration.login(&path));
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
    report
}

/// First line of the CLI's version output, sanitized and capped.
fn version(binary: &PinnedExecutable, args: &[&str]) -> String {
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
    .map(|line| crate::sanitize::text(&line).chars().take(80).collect())
    .unwrap_or_else(|| "unknown".to_owned())
}

/// `1 box` or `3 boxes`, with the owner's wording chosen by the caller.
fn count_phrase(count: usize, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {many}")
    }
}
