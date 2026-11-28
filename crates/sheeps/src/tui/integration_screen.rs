//! State and decisions of the integrations overlay.
//!
//! Probes run on background threads, one per integration, and report through a
//! channel that the event loop drains on every tick. The screen never blocks on
//! a CLI. This module decides what a key or a click asks for, and it never runs
//! a command: install and login are returned to the event loop, which hands the
//! terminal to the owner only after they confirm.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use sheeps_core::integrations::IntegrationsConfig;

use crate::integrations::{
    Action, ExternalCommand, Report, catalog, failed_report, set_granted, store,
};

/// Signature of a probe: one integration id and the grants. Tests inject
/// fixtures; the default runs the real CLI.
pub type Probe = fn(&str, &IntegrationsConfig) -> Report;

/// A check still running after this long is reported as failed, so the owner
/// is never left looking at "checking..." forever. The worst real case is a
/// version probe (2 s) followed by an auth probe (4 s), each with one shared
/// deadline, plus the kill of its process group; 15 s leaves room above that.
const CHECK_DEADLINE: Duration = Duration::from_secs(15);

/// A confirmation cannot be accepted this soon after it appears, so a key or a
/// click already in flight cannot run a command the owner has not read.
const CONFIRM_GRACE: Duration = Duration::from_millis(300);

/// The probe used by the running application.
#[cfg(not(test))]
pub fn default_probe() -> Probe {
    crate::integrations::probe_one
}

/// Tests must inject a probe. The default answers with a failure, so a test
/// that forgets to inject one cannot run a real CLI.
#[cfg(test)]
pub fn default_probe() -> Probe {
    fn not_injected(_id: &str, _: &IntegrationsConfig) -> Report {
        failed_report(
            "unknown",
            "unknown",
            "",
            "no probe was injected in this test",
        )
    }
    not_injected
}

/// The config the running application reads.
#[cfg(not(test))]
pub fn default_config_file() -> Option<PathBuf> {
    store::config_file()
}

/// Tests never read the owner's config file.
#[cfg(test)]
pub fn default_config_file() -> Option<PathBuf> {
    None
}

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

/// One integration row. `report` is `None` while its check runs.
#[derive(Debug, Clone)]
pub struct Slot {
    pub id: &'static str,
    pub name: &'static str,
    pub docs: &'static str,
    pub report: Option<Report>,
    generation: u64,
    started: Option<Instant>,
}

/// A finished probe, tagged with the generation that started it.
struct Probed {
    index: usize,
    generation: u64,
    report: Report,
}

/// The overlay state. The config file is `None` when no config location exists,
/// and then every write is refused.
pub struct Screen {
    view: View,
    slots: Vec<Slot>,
    pending: Option<Pending>,
    running: Option<usize>,
    message: Option<String>,
    pub config_file: Option<PathBuf>,
    probe: Probe,
    results: Sender<Probed>,
    inbox: Receiver<Probed>,
    generation: u64,
    confirm_opened: Option<Instant>,
    drain: bool,
}

impl Screen {
    /// An empty screen. Nothing is probed until [`Screen::open`].
    pub fn new(probe: Probe, config_file: Option<PathBuf>) -> Self {
        let (results, inbox) = mpsc::channel();
        Self {
            view: View::List,
            slots: Vec::new(),
            pending: None,
            running: None,
            message: None,
            config_file,
            probe,
            results,
            inbox,
            generation: 0,
            confirm_opened: None,
            drain: false,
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

    /// One row per integration, in presentation order.
    pub fn slots(&self) -> &[Slot] {
        &self.slots
    }

    /// The report of the integration at `index`, once its check has finished.
    pub fn report(&self, index: usize) -> Option<&Report> {
        self.slots.get(index)?.report.as_ref()
    }

    /// Opens the list and starts one background check per integration. Keys
    /// queued before the list appeared are dropped.
    pub fn open(&mut self) {
        self.view = View::List;
        self.pending = None;
        self.running = None;
        self.confirm_opened = None;
        if self.slots.is_empty() {
            self.slots = catalog()
                .into_iter()
                .map(|(id, name, docs)| Slot {
                    id,
                    name,
                    docs,
                    report: None,
                    generation: 0,
                    started: None,
                })
                .collect();
        }
        for index in 0..self.slots.len() {
            self.start_probe(index);
        }
        self.drain = true;
    }

    /// Drops every report, pending confirmation and running command, so the pinned
    /// handles they hold are closed. Results still in flight stay in the channel
    /// until the next poll, which drops them without applying them.
    pub fn release(&mut self) {
        self.slots.clear();
        self.pending = None;
        self.running = None;
        self.confirm_opened = None;
        self.view = View::List;
        self.message = None;
        while self.inbox.try_recv().is_ok() {}
    }

    /// Checks again: one integration (`Some`), or every integration that is not
    /// checking already (`None`). A row that is checking is never restarted, so
    /// a second `r` cannot stack checks on the same row.
    pub fn refresh(&mut self, index: Option<usize>) {
        match index {
            Some(index) => {
                if self
                    .slots
                    .get(index)
                    .is_some_and(|slot| slot.report.is_none())
                {
                    self.message = Some("already checking".to_owned());
                    return;
                }
                self.start_probe(index);
            }
            None => {
                let idle: Vec<usize> = self
                    .slots
                    .iter()
                    .enumerate()
                    .filter(|(_, slot)| slot.report.is_some())
                    .map(|(index, _)| index)
                    .collect();
                for index in idle {
                    self.start_probe(index);
                }
            }
        }
        self.message = Some("checking...".to_owned());
    }

    /// Takes the request to discard queued input, set when a list or a
    /// confirmation appears.
    pub fn take_drain(&mut self) -> bool {
        std::mem::take(&mut self.drain)
    }

    /// Applies finished checks and expires stuck ones. Returns whether anything
    /// changed, so the caller redraws.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(probed) = self.inbox.try_recv() {
            changed |= self.apply(probed);
        }
        changed |= self.expire();
        changed
    }

    /// The rows of the detail view for the integration at `index`. Until its
    /// check finishes, only `back` is offered.
    pub fn rows(&self, index: usize) -> Vec<Row> {
        let mut rows: Vec<Row> = self
            .report(index)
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
            View::List => self.slots.len(),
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
                if index < self.slots.len() {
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

    /// Reports how a confirmed command ended, then checks that integration again.
    pub fn finish(&mut self, outcome: Result<Option<i32>, String>) {
        self.message = Some(match outcome {
            Ok(Some(0)) => "command finished (exit 0); checking again".to_owned(),
            Ok(Some(code)) => format!("command finished (exit {code}); checking again"),
            Ok(None) => "command ended by a signal; checking again".to_owned(),
            Err(error) => format!("command did not start: {error}"),
        });
        if let Some(index) = self.running.take() {
            self.start_probe(index);
        }
    }

    fn request(&mut self, index: usize, action: Action) {
        match action {
            Action::Refresh => self.refresh(Some(index)),
            Action::Deactivate => self.set_grant(index, false),
            Action::Install
                if self
                    .report(index)
                    .and_then(|report| report.install.as_ref())
                    .is_none() =>
            {
                self.message =
                    Some("no trusted install command here; follow the official guide".to_owned());
            }
            Action::Install | Action::Reauthenticate | Action::Activate => {
                self.pending = Some(Pending { index, action });
                self.confirm_opened = Some(Instant::now());
                self.drain = true;
            }
        }
    }

    fn confirm(&mut self, pending: Pending) -> Option<ExternalCommand> {
        if self
            .confirm_opened
            .is_some_and(|opened| opened.elapsed() < CONFIRM_GRACE)
        {
            self.pending = Some(pending);
            self.message = Some("confirm again in a moment".to_owned());
            return None;
        }
        self.confirm_opened = None;
        match pending.action {
            Action::Activate => {
                self.set_grant(pending.index, true);
                None
            }
            Action::Install | Action::Reauthenticate => {
                let install = pending.action == Action::Install;
                let command = self.report(pending.index).and_then(|report| {
                    if install {
                        report.install.clone()
                    } else {
                        report.login.clone()
                    }
                });
                match command {
                    Some(command) => {
                        self.running = Some(pending.index);
                        Some(command)
                    }
                    None => {
                        self.message = Some("no trusted command for this system".to_owned());
                        None
                    }
                }
            }
            _ => None,
        }
    }

    /// Writes the grant under the config lock, then updates the row locally.
    /// No probe runs.
    fn set_grant(&mut self, index: usize, active: bool) {
        let Some(id) = self.slots.get(index).map(|slot| slot.id) else {
            return;
        };
        let path = self.config_file.as_deref();
        let result = if active {
            store::activate(path, id)
        } else {
            store::deactivate(path, id)
        };
        match result {
            Ok(()) => {
                if let Some(report) = self
                    .slots
                    .get_mut(index)
                    .and_then(|slot| slot.report.as_mut())
                {
                    set_granted(report, active);
                }
                self.message = Some(if active {
                    format!("{id} activated; sheeps still asks at each use")
                } else {
                    format!("{id} deactivated")
                });
            }
            Err(error) => self.message = Some(format!("not saved: {error}")),
        }
    }

    /// Starts one check on a background thread. The result is ignored unless
    /// its generation is still the slot's current one.
    fn start_probe(&mut self, index: usize) {
        let config = match store::load(self.config_file.as_deref()) {
            Ok(config) => config.integrations,
            Err(error) => {
                self.message = Some(format!("config not read: {error}"));
                IntegrationsConfig::default()
            }
        };
        self.generation += 1;
        let generation = self.generation;
        let Some(slot) = self.slots.get_mut(index) else {
            return;
        };
        slot.generation = generation;
        slot.started = Some(Instant::now());
        slot.report = None;
        let id = slot.id;
        let probe = self.probe;
        let sender = self.results.clone();
        std::thread::spawn(move || {
            let report = probe(id, &config);
            let _ = sender.send(Probed {
                index,
                generation,
                report,
            });
        });
    }

    fn apply(&mut self, probed: Probed) -> bool {
        match self.slots.get_mut(probed.index) {
            Some(slot) if slot.generation == probed.generation && slot.report.is_none() => {
                slot.report = Some(probed.report);
                slot.started = None;
                true
            }
            _ => false,
        }
    }

    fn expire(&mut self) -> bool {
        let now = Instant::now();
        let mut changed = false;
        for slot in self.slots.iter_mut() {
            let stuck = slot.report.is_none()
                && slot
                    .started
                    .is_some_and(|started| now.duration_since(started) > CHECK_DEADLINE);
            if stuck {
                slot.report = Some(failed_report(
                    slot.id,
                    slot.name,
                    slot.docs,
                    "the check did not finish in time",
                ));
                slot.started = None;
                slot.generation = 0;
                changed = true;
            }
        }
        changed
    }

    /// Waits for every running check. Tests use it to see final rows.
    #[cfg(test)]
    pub fn settle(&mut self) {
        while self.slots.iter().any(|slot| slot.report.is_none()) {
            match self.inbox.recv_timeout(Duration::from_secs(20)) {
                Ok(probed) => {
                    self.apply(probed);
                }
                Err(_) => break,
            }
        }
    }
}
