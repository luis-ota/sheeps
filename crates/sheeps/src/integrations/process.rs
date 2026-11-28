//! Process execution for integrations.
//!
//! Probes run a vendor CLI with a cleared environment (PATH and HOME only), no
//! stdin, a deadline and a byte cap. Their output is data: it is parsed into a
//! fixed answer and never shown raw or interpreted. Foreground commands (install
//! and login) inherit the terminal, so every prompt is the owner's to answer.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::accounts::{PinnedExecutable, pin_executable};

/// Largest stdout a login or auth probe may return.
pub const PROBE_LIMIT: usize = 1024 * 1024;
/// Largest stdout a version probe may return.
pub const VERSION_LIMIT: usize = 4 * 1024;
/// Deadline for an auth probe.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// Deadline for a version probe.
pub const VERSION_TIMEOUT: Duration = Duration::from_secs(3);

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

/// Result of looking for a vendor CLI on PATH.
pub enum Found {
    /// No candidate exists on a trusted PATH directory.
    Missing,
    /// A candidate exists but fails the trust checks. Fixed reason.
    Refused(&'static str),
    /// A trusted executable, pinned by descriptor, and its absolute path.
    Trusted(PinnedExecutable, PathBuf),
}

/// Looks `name` up in PATH through the trust checks.
pub fn find_on_path(name: &str) -> Found {
    let dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    find_in(dirs, name)
}

/// Looks `name` up in `dirs`, in order. Symlinks are refused, and every
/// candidate must pass [`pin_executable`], which checks each ancestor and the
/// file itself for owner and group/other write permission.
pub fn find_in(dirs: impl IntoIterator<Item = PathBuf>, name: &str) -> Found {
    let mut refusal = None;
    for dir in dirs {
        if !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join(name);
        match std::fs::symlink_metadata(&candidate) {
            Err(_) => {}
            Ok(metadata) if metadata.file_type().is_symlink() => {
                refusal = Some("symbolic links are refused");
            }
            Ok(_) => match pin_executable(&candidate) {
                Ok(pinned) => return Found::Trusted(pinned, candidate),
                Err(_) => refusal = Some("owner or permissions refused"),
            },
        }
    }
    refusal.map_or(Found::Missing, Found::Refused)
}

/// Runs a pinned CLI with a cleared environment and returns its exit code and
/// at most `limit` bytes of stdout. Stderr is discarded, never shown.
pub fn probe(
    binary: &PinnedExecutable,
    args: &[&str],
    limit: usize,
    timeout: Duration,
) -> Result<Output, ProbeFailure> {
    let mut command = binary.command();
    command
        .args(args)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", std::env::var_os("HOME").unwrap_or_default())
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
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

    let bytes = match receiver.recv_timeout(timeout) {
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
    let deadline = Instant::now() + timeout;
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

fn finish(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// A foreground command the owner confirmed. It inherits stdin, stdout and
/// stderr, so sudo and login prompts appear here and are answered by the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalCommand {
    pub program: String,
    pub args: Vec<String>,
}

impl ExternalCommand {
    /// Builds a command from a fixed argv. `None` when the argv is empty.
    pub fn from_argv(argv: &[&str]) -> Option<Self> {
        let (program, args) = argv.split_first()?;
        Some(Self {
            program: (*program).to_owned(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        })
    }

    /// Runs `program` at an absolute path that was already validated.
    pub fn at(path: &Path, args: &[&str]) -> Self {
        Self {
            program: path.display().to_string(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        }
    }

    /// The command line as the owner reads it before confirming.
    pub fn display(&self) -> String {
        std::iter::once(self.program.as_str())
            .chain(self.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Runs the command in the foreground and returns its exit code, when it
    /// has one.
    pub fn run(&self) -> Result<Option<i32>, String> {
        let status = Command::new(&self.program)
            .args(&self.args)
            .status()
            .map_err(|error| format!("could not start {}: {error}", self.program))?;
        Ok(status.code())
    }
}
