//! Process execution for integrations.
//!
//! Every program sheeps runs is a [`Trusted`] executable: validated and pinned by
//! descriptor through `pin_executable`, then run as `/proc/self/fd/N`. The path
//! is only a label for the owner; the inode that was validated is the one that
//! executes, even if the path is replaced later.
//!
//! Probes run in their own process group with an allowlisted environment, no
//! stdin, a deadline and a byte cap. Their output is data, parsed into a count,
//! a boolean or a fixed phrase. Foreground commands (install and login) inherit
//! the terminal, so every prompt is the owner's to answer.

use std::ffi::OsString;
use std::fmt;
use std::io::Read;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use crate::accounts::{PinnedExecutable, pin_executable_resolved};

/// Largest stdout an auth probe may return.
pub const PROBE_LIMIT: usize = 1024 * 1024;
/// Largest stdout a version probe may return.
pub const VERSION_LIMIT: usize = 4 * 1024;
/// Deadline for an auth probe.
pub const AUTH_TIMEOUT: Duration = Duration::from_secs(4);
/// Deadline for a version probe.
pub const VERSION_TIMEOUT: Duration = Duration::from_secs(2);

/// Variables a probe may see. Nothing that carries a token is listed; the CLIs
/// find their own credential stores through these locations.
pub const PROBE_VARS: [&str; 15] = [
    "HOME",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_RUNTIME_DIR",
    "XDG_CONFIG_HOME",
    "GH_CONFIG_DIR",
    "CLOUDSDK_CONFIG",
    "RCLONE_CONFIG",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
];

/// Extra variables for foreground commands: the terminal and the locale, so
/// prompts render, plus the owner's user name. `DISPLAY`, `WAYLAND_DISPLAY` and
/// `BROWSER` let a vendor login open its page in the owner's browser; without
/// them the login falls back to printing a URL. No token variable is listed.
const FOREGROUND_VARS: [&str; 9] = [
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TERM",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "BROWSER",
];

/// Why a probe produced no usable answer. Fixed text, never tool output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeFailure {
    /// The process did not start.
    Start,
    /// The deadline passed before the answer was complete.
    Timeout,
    /// The answer exceeded the byte cap.
    TooLarge,
    /// The answer could not be read.
    Read,
}

impl ProbeFailure {
    /// Fixed reason shown to the owner.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Start => "the cli could not start",
            Self::Timeout => "the cli did not answer in time",
            Self::TooLarge => "the cli answer was too large",
            Self::Read => "the cli answer could not be read",
        }
    }
}

/// Exit code and bounded stdout of one probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
}

/// An executable that passed `pin_executable`. Cloning shares the same pinned
/// descriptor. Equality compares the label path only.
#[derive(Clone)]
pub struct Trusted {
    handle: Arc<PinnedExecutable>,
    path: PathBuf,
}

impl Trusted {
    /// The label the owner sees: the canonical path that was validated.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A command that executes the pinned descriptor, not the path.
    fn command(&self) -> std::process::Command {
        self.handle.command()
    }
}

impl PartialEq for Trusted {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
    }
}

impl Eq for Trusted {}

impl fmt::Debug for Trusted {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Trusted({})", self.path.display())
    }
}

/// Result of looking for a vendor CLI on PATH.
pub enum Found {
    /// No candidate exists on a trusted PATH directory.
    Missing,
    /// A candidate exists but no trusted target was found. Fixed reason.
    Refused(&'static str),
    /// A trusted executable.
    Trusted(Trusted),
}

/// Fixed reason when pinning is not available on this platform.
const PIN_REFUSAL: &str = if cfg!(target_os = "linux") {
    "owner or permissions refused, or no trusted target"
} else {
    "pinned executables are supported on linux only"
};

/// PATH with only absolute, non-empty entries, in the same order.
pub fn safe_path() -> OsString {
    let raw = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = Vec::new();
    for dir in std::env::split_paths(&raw) {
        if dir.is_absolute() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

/// Looks `name` up in the sanitized PATH.
pub fn find_on_path(name: &str) -> Found {
    find_in(std::env::split_paths(&safe_path()), name)
}

/// Looks `name` up in `dirs`, in order. A symlink is followed to its target,
/// and the target must pass [`pin_executable`]: every ancestor and the file are
/// checked for owner and group/other write permission. Relative entries are
/// ignored. The first trusted candidate wins.
pub fn find_in(dirs: impl IntoIterator<Item = PathBuf>, name: &str) -> Found {
    let mut refusal = None;
    for dir in dirs {
        if !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join(name);
        if std::fs::symlink_metadata(&candidate).is_err() {
            continue;
        }
        // The path returned here is the one the pin walk validated, component by
        // component. Nothing resolves the name a second time, so a symlink that
        // is swapped afterwards cannot redirect what sudo is given.
        match pin_executable_resolved(&candidate) {
            Ok((handle, path)) => {
                return Found::Trusted(Trusted {
                    handle: Arc::new(handle),
                    path,
                });
            }
            Err(_) => refusal = Some(PIN_REFUSAL),
        }
    }
    refusal.map_or(Found::Missing, Found::Refused)
}

/// The trusted executable, when `found` holds one.
pub fn trusted_or_none(found: Found) -> Option<Trusted> {
    match found {
        Found::Trusted(trusted) => Some(trusted),
        Found::Missing | Found::Refused(_) => None,
    }
}

fn allowed_env(names: &[&str]) -> Vec<(OsString, OsString)> {
    names
        .iter()
        .filter_map(|name| {
            std::env::var_os(*name)
                .filter(|value| !value.is_empty())
                .map(|value| (OsString::from(*name), value))
        })
        .collect()
}

/// The environment of a probe: allowlist, a safe PATH, no color, no terminal.
fn probe_env() -> Vec<(OsString, OsString)> {
    let mut env = allowed_env(&PROBE_VARS);
    env.push((OsString::from("PATH"), safe_path()));
    env.push((OsString::from("NO_COLOR"), OsString::from("1")));
    env.push((OsString::from("TERM"), OsString::from("dumb")));
    env
}

/// The environment of a foreground command: the probe allowlist plus the
/// terminal, locale and browser variables that prompts and logins need.
fn foreground_env() -> Vec<(OsString, OsString)> {
    let mut env = allowed_env(&PROBE_VARS);
    env.extend(allowed_env(&FOREGROUND_VARS));
    env.push((OsString::from("PATH"), safe_path()));
    env
}

/// Whether every ancestor of `path` and the file itself belong to root and are
/// not writable by group or others. Only then is a privileged program trusted
/// to run with `sudo`. A path that is a symlink or has any user-owned part is
/// refused.
#[cfg(unix)]
pub fn root_owned_chain(path: &Path) -> bool {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        if matches!(component, Component::RootDir) {
            continue;
        }
        let Ok(metadata) = std::fs::symlink_metadata(&current) else {
            return false;
        };
        if metadata.file_type().is_symlink() || metadata.uid() != 0 || metadata.mode() & 0o022 != 0
        {
            return false;
        }
    }
    true
}

/// Off unix nothing is pinned, so nothing is root-owned by proof.
#[cfg(not(unix))]
pub fn root_owned_chain(_path: &Path) -> bool {
    false
}

/// Runs a trusted CLI with the probe environment and returns its exit code and
/// at most `limit` bytes of stdout. The probe runs in its own process group,
/// which is killed as a whole on timeout or overflow. Stderr is discarded.
///
/// `timeout` is the whole budget: reading the answer and waiting for exit share
/// one deadline, so a probe never takes more than `timeout` plus the kill.
pub fn probe(
    binary: &Trusted,
    args: &[&str],
    limit: usize,
    timeout: Duration,
) -> Result<Output, ProbeFailure> {
    let deadline = Instant::now() + timeout;
    let mut command = binary.command();
    command
        .args(args)
        .env_clear()
        .envs(probe_env())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn().map_err(|_| ProbeFailure::Start)?;
    let Some(stdout) = child.stdout.take() else {
        finish(&mut child);
        return Err(ProbeFailure::Start);
    };

    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut limited = stdout.take((limit as u64).saturating_add(1));
        let read = limited.read_to_end(&mut bytes);
        let _ = sender.send(read.map(|_| bytes));
    });

    let bytes = match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) => {
            finish(&mut child);
            return Err(ProbeFailure::Read);
        }
        Err(_) => {
            finish(&mut child);
            return Err(ProbeFailure::Timeout);
        }
    };
    if bytes.len() > limit {
        finish(&mut child);
        return Err(ProbeFailure::TooLarge);
    }
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Ok(Output {
                    code: status.code(),
                    stdout: bytes,
                });
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                finish(&mut child);
                return Err(ProbeFailure::Timeout);
            }
        }
    }
}

/// Kills the child's whole process group, then the child itself, and reaps it.
fn finish(child: &mut Child) {
    #[cfg(unix)]
    {
        // The probe is its own process group, so the group kill reaches
        // background children too.
        let group = rustix::process::Pid::from_child(child);
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// A foreground command the owner confirmed. It always runs the pinned
/// executable, never a name resolved again at run time.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ExternalCommand {
    program: Trusted,
    args: Vec<String>,
}

impl ExternalCommand {
    /// Builds a command for a validated program and fixed arguments.
    pub fn new(program: Trusted, args: Vec<String>) -> Self {
        Self { program, args }
    }

    /// The command line as the owner reads it before confirming. Arguments with
    /// spaces or shell characters are single-quoted, so the line is exact.
    pub fn display(&self) -> String {
        std::iter::once(quote(&self.program.path().display().to_string()))
            .chain(self.args.iter().map(|arg| quote(arg)))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Runs the command in the foreground with the foreground environment, and
    /// returns its exit code when it has one. The terminal is shared, so Ctrl+C
    /// reaches the command; the caller decides what sheeps does meanwhile.
    pub fn run(&self) -> Result<Option<i32>, String> {
        let status = self
            .program
            .command()
            .args(&self.args)
            .env_clear()
            .envs(foreground_env())
            .status()
            .map_err(|error| {
                format!("could not start {}: {error}", self.program.path().display())
            })?;
        Ok(status.code())
    }

    /// Spawns this command inside an attached `herdr` pane instead of handing
    /// over the TUI terminal.
    #[allow(dead_code)]
    pub async fn run_in_herdr_pane(
        &self,
        port: &dyn sheeps_herdr::HerdrPort,
        cwd: Option<std::path::PathBuf>,
        parent: Option<sheeps_herdr::TerminalRef>,
        label: &str,
    ) -> Result<sheeps_herdr::TerminalRef, sheeps_herdr::HerdrError> {
        let mut argv = Vec::with_capacity(1 + self.args.len());
        argv.push(self.program.path().to_string_lossy().into_owned());
        argv.extend(self.args.iter().cloned());

        let mut labels = std::collections::BTreeMap::new();
        labels.insert("sheeps".to_owned(), "1".to_owned());
        labels.insert("integration".to_owned(), label.to_owned());

        let request = sheeps_herdr::SpawnRequest {
            argv,
            cwd,
            environment: foreground_env()
                .into_iter()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.to_string_lossy().into_owned(),
                    )
                })
                .collect(),
            labels,
            parent,
            keep: false,
            size: sheeps_herdr::TerminalSize::default(),
            machine_id: None,
            name: Some(format!("sheeps:{label}")),
            outlive_parent: false,
        };
        port.spawn(request).await
    }
}

/// Single-quotes text that is not a plain word, so the displayed line is exact.
/// Control characters are removed first, so the line cannot hide or rewrite
/// anything on the owner's screen.
fn quote(text: &str) -> String {
    let clean = crate::sanitize::text(text);
    let plain = !clean.is_empty()
        && clean
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "-_./:=@%+,".contains(ch));
    if plain {
        clean
    } else {
        format!("'{}'", clean.replace('\'', "'\\''"))
    }
}
