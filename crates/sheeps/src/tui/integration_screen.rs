//! State and decisions of the integrations overlay.
//!
//! Probing and writing live in `crate::integrations`. This module decides what
//! a key or a click asks for, and it never runs a command. Install and login
//! are returned to the event loop, which gives the terminal to the owner only
//! after they confirm.

use std::path::PathBuf;

use sheeps_core::integrations::IntegrationsConfig;

use crate::integrations::{Action, ExternalCommand, Report, store};

/// Signature of a probe. The default probes the real CLIs; tests inject fixtures.
pub type Probe = fn(&IntegrationsConfig) -> Vec<Report>;

/// What the overlay shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    /// One row per integration.
    List,
    /// One integration, with its actions below.
    Detail(usize),
}

/// One selectable row of the detail view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    /// An action the report offers.
    Do(Action),
    /// Returns to the list.
    Back,
}

impl Row {
    /// Lowercase row text.
    pub fn label(self) -> &'static str {
        match self {
            Self::Do(action) => action.label(),
            Self::Back => "back to list",
        }
    }
}

/// An action waiting for the owner's confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pending {
    pub index: usize,
    pub action: Action,
}

/// The overlay state. The config file is `None` when no config location exists,
/// and then every write is refused.
pub struct Screen {
    view: View,
    pub reports: Vec<Report>,
    pending: Option<Pending>,
    message: Option<String>,
    pub config_file: Option<PathBuf>,
    probe: Probe,
}

impl Screen {
    /// An empty screen. Nothing is probed until [`Screen::open`].
    pub fn new(probe: Probe, config_file: Option<PathBuf>) -> Self {
        Self {
            view: View::List,
            reports: Vec::new(),
            pending: None,
            message: None,
            config_file,
            probe,
        }
    }

    /// Replaces the probe. Tests use fixtures so no real CLI is run.
    #[cfg(test)]
    pub fn set_probe(&mut self, probe: Probe) {
        self.probe = probe;
    }

    /// The current view.
    pub fn view(&self) -> View {
        self.view
    }

    /// The action waiting for confirmation, if any.
    pub fn pending(&self) -> Option<Pending> {
        self.pending
    }

    /// The last message, lowercase.
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// Opens the list and probes every integration.
    pub fn open(&mut self) {
        self.view = View::List;
        self.pending = None;
        self.refresh();
    }

    /// Probes again against the grants on disk.
    pub fn refresh(&mut self) {
        let config = match store::load(self.config_file.as_deref()) {
            Ok(config) => config,
            Err(error) => {
                self.message = Some(format!("config not read: {error}"));
                Default::default()
            }
        };
        self.reports = (self.probe)(&config.integrations);
    }

    /// The rows of the detail view for the integration at `index`.
    pub fn rows(&self, index: usize) -> Vec<Row> {
        let mut rows: Vec<Row> = self
            .reports
            .get(index)
            .map(|report| {
                report
                    .actions
                    .iter()
                    .map(|action| Row::Do(*action))
                    .collect()
            })
            .unwrap_or_default();
        rows.push(Row::Back);
        rows
    }

    /// Selectable entries in the current view. A confirmation has two.
    pub fn entry_count(&self) -> usize {
        if self.pending.is_some() {
            return 2;
        }
        match self.view {
            View::List => self.reports.len(),
            View::Detail(index) => self.rows(index).len(),
        }
    }

    /// Runs entry `index` of the current view. Returns a command only when the
    /// owner has confirmed an install or a login.
    pub fn activate(&mut self, index: usize) -> Option<ExternalCommand> {
        if let Some(pending) = self.pending.take() {
            if index == 0 {
                return self.confirm(pending);
            }
            self.message = Some("cancelled".to_owned());
            return None;
        }
        match self.view {
            View::List => {
                if index < self.reports.len() {
                    self.view = View::Detail(index);
                    self.message = None;
                }
                None
            }
            View::Detail(integration) => match self.rows(integration).get(index).copied() {
                Some(Row::Back) => {
                    self.view = View::List;
                    None
                }
                Some(Row::Do(action)) => {
                    self.request(integration, action);
                    None
                }
                None => None,
            },
        }
    }

    /// Leaves the detail view. Returns the integration to keep selected.
    pub fn back(&mut self) -> Option<usize> {
        match self.view {
            View::Detail(index) => {
                self.view = View::List;
                Some(index)
            }
            View::List => None,
        }
    }

    /// Drops a pending confirmation.
    pub fn cancel(&mut self) {
        self.pending = None;
        self.message = Some("cancelled".to_owned());
    }

    /// Reports how a confirmed command ended, then probes again.
    pub fn finish(&mut self, outcome: Result<Option<i32>, String>) {
        self.message = Some(match outcome {
            Ok(Some(0)) => "command finished (exit 0); refreshing".to_owned(),
            Ok(Some(code)) => format!("command finished (exit {code}); refreshing"),
            Ok(None) => "command ended by a signal; refreshing".to_owned(),
            Err(error) => format!("command did not start: {error}"),
        });
        self.refresh();
    }

    fn request(&mut self, index: usize, action: Action) {
        match action {
            Action::Refresh => {
                self.refresh();
                self.message = Some("refreshed".to_owned());
            }
            Action::Deactivate => self.set_grant(index, false),
            Action::Install if self.reports[index].install.is_none() => {
                self.message =
                    Some("no automatic command here; follow the official guide".to_owned());
            }
            Action::Install | Action::Reauthenticate | Action::Activate => {
                self.pending = Some(Pending { index, action });
            }
        }
    }

    fn confirm(&mut self, pending: Pending) -> Option<ExternalCommand> {
        if pending.action == Action::Activate {
            self.set_grant(pending.index, true);
            return None;
        }
        self.reports
            .get(pending.index)
            .and_then(|report| match pending.action {
                Action::Install => report.install.clone(),
                Action::Reauthenticate => report.login.clone(),
                _ => None,
            })
    }

    fn set_grant(&mut self, index: usize, active: bool) {
        let Some(id) = self.reports.get(index).map(|report| report.id) else {
            return;
        };
        let path = self.config_file.as_deref();
        let result = if active {
            store::activate(path, id)
        } else {
            store::deactivate(path, id)
        };
        self.message = Some(match result {
            Ok(()) if active => format!("{id} activated; sheeps still asks at each use"),
            Ok(()) => format!("{id} deactivated"),
            Err(error) => format!("not saved: {error}"),
        });
        self.refresh();
    }
}
