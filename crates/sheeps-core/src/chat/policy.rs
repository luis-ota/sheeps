//! Fence policy in fixed order. The order is the contract, not a detail.
//!
//! Nothing here takes a boolean that says "inside the fence". The declared
//! root is a typed [`Fence`] and the verdict is computed from the command.

use std::path::{Component, Path, PathBuf};

use crate::chat::gate::{ActionCommand, ActionKind, Grant, RiskClass};
use crate::error::{DomainError, DomainResult};
use crate::time::Timestamp;

/// Whether the adapter declared support for mediated actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterSupport {
    /// The manifest declares the capability.
    Declared,
    /// The manifest does not; the action cannot run.
    Missing,
}

impl AdapterSupport {
    /// Reads the proof from the adapter manifest instead of a caller boolean.
    pub fn from_manifest(manifest: &crate::chat::adapter::Manifest, kind: ActionKind) -> Self {
        if manifest.declares(kind) {
            Self::Declared
        } else {
            Self::Missing
        }
    }
}

/// Verdict of the declared fence for one command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceVerdict {
    /// The command runs inside the declared root.
    Inside,
    /// The command runs outside it or uses an unsafe path.
    Outside,
}

/// Declared write scope of one flock. Commands must run inside it.
///
/// The root is canonicalized when it is declared. [`Fence::check`] resolves
/// the command cwd, every path-like argument and the declared affected paths
/// through the filesystem, so a symlink cannot be used to escape the root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fence {
    root: PathBuf,
    root_display: String,
}

/// Path refs that name a non-filesystem concept and must not be resolved.
const NON_PATH_REF_KINDS: &[&str] = &[
    "branch", "env", "host", "url", "ref", "commit", "tag", "sha", "command",
];

impl Fence {
    /// Declares the root. It must exist, be absolute and be free of `..`.
    pub fn new(root: impl Into<String>) -> DomainResult<Self> {
        let raw = root.into();
        let path = Path::new(&raw);
        if raw.is_empty()
            || raw.contains('\0')
            || !path.is_absolute()
            || path
                .components()
                .any(|component| component == Component::ParentDir)
        {
            return Err(DomainError::invalid_value("fence root"));
        }
        let canonical =
            std::fs::canonicalize(path).map_err(|_| DomainError::invalid_value("fence root"))?;
        let root_display = canonical.to_string_lossy().into_owned();
        Ok(Self {
            root: canonical,
            root_display,
        })
    }

    /// Declared root, for audit and diagnostics.
    pub fn root(&self) -> &str {
        &self.root_display
    }

    /// Computes the verdict for one command, resolving symlinks.
    pub fn check(&self, command: &ActionCommand) -> FenceVerdict {
        let cwd = Path::new(&command.cwd);
        if command.cwd.is_empty()
            || command.cwd.contains('\0')
            || !cwd.is_absolute()
            || cwd
                .components()
                .any(|component| component == Component::ParentDir)
        {
            return FenceVerdict::Outside;
        }
        let Ok(cwd) = std::fs::canonicalize(cwd) else {
            return FenceVerdict::Outside;
        };
        if !cwd.starts_with(&self.root) {
            return FenceVerdict::Outside;
        }
        if uses_shell_indirection(&command.argv) {
            return FenceVerdict::Outside;
        }
        // The program itself is executed, not written; every other path-like
        // argument must resolve inside the write scope. Attached short-option
        // values have no trustworthy arity table here, so they are refused
        // instead of being skipped.
        for token in command.argv.iter().skip(1) {
            if has_attached_short_options(token) {
                return FenceVerdict::Outside;
            }
            let Some(candidate) = argv_path(token) else {
                continue;
            };
            let Some(resolved) = resolve_from(&cwd, candidate) else {
                return FenceVerdict::Outside;
            };
            if !resolved.starts_with(&self.root) {
                return FenceVerdict::Outside;
            }
        }
        for raw in &command.paths {
            let Some(candidate) = path_ref_value(raw) else {
                continue;
            };
            let Some(resolved) = resolve_from(&cwd, candidate) else {
                return FenceVerdict::Outside;
            };
            if !resolved.starts_with(&self.root) {
                return FenceVerdict::Outside;
            }
        }
        FenceVerdict::Inside
    }
}

/// Returns the path carried by an argv token, if any.
fn argv_path(token: &str) -> Option<&str> {
    if token.is_empty() || token == "-" || token.contains("://") {
        return None;
    }
    let candidate = if let Some((flags, value)) = token.split_once('=') {
        if flags.starts_with('-') { value } else { token }
    } else {
        token
    };
    looks_like_path(candidate).then_some(candidate)
}

/// Attached short-option values are ambiguous without a per-program arity
/// table. Refusing them is safer than treating `-o/tmp/out` as a flag.
fn has_attached_short_options(token: &str) -> bool {
    token
        .strip_prefix('-')
        .is_some_and(|flags| !flags.starts_with('-') && flags.chars().count() > 1)
}

/// Shell scripts cannot be certified from argv alone. Wrapper programs are
/// opened conservatively so `sudo -u root sh -c ...` is refused too.
fn uses_shell_indirection(argv: &[String]) -> bool {
    let Some(first) = argv.first().map(|token| program_name(token)) else {
        return false;
    };
    if SHELL_PROGRAMS.contains(&first) || first == "eval" {
        return true;
    }
    if [
        "env", "sudo", "command", "exec", "xargs", "timeout", "nohup", "nice", "stdbuf",
    ]
    .contains(&first)
    {
        return argv
            .iter()
            .skip(1)
            .any(|token| SHELL_PROGRAMS.contains(&program_name(token)));
    }
    false
}

/// Returns the path carried by an `ActionCommand::paths` entry, if any.
///
/// `branch:fix/retry` and `env:prod` are labels, not filesystem paths; only
/// filesystem-shaped refs are resolved.
fn path_ref_value(raw: &str) -> Option<&str> {
    let (kind, value) = match raw.split_once(':') {
        Some((kind, value)) => (kind, value),
        None => ("", raw),
    };
    if NON_PATH_REF_KINDS.contains(&kind) {
        return None;
    }
    looks_like_path(value).then_some(value)
}

/// Anything that is not a flag can name a file: a bare name such as `link`
/// is resolved too, because a bare symlink can point outside the root just
/// like a path with slashes. Missing names resolve lexically inside the root.
fn looks_like_path(value: &str) -> bool {
    !value.is_empty() && !value.starts_with('-')
}

/// Resolves `raw` against `base`, following every symlink component. A
/// dangling symlink is still a symlink: its target is resolved before any
/// missing suffix is appended, so `root/link/new-file` cannot hide an escape.
fn resolve_from(base: &Path, raw: &str) -> Option<PathBuf> {
    if raw.contains('\0') {
        return None;
    }
    let candidate = Path::new(raw);
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        base.join(candidate)
    };
    resolve_path(joined, 0)
}

fn path_parts(path: &Path) -> Vec<std::ffi::OsString> {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name.to_os_string()),
            Component::ParentDir => Some(std::ffi::OsString::from("..")),
            Component::RootDir => Some(std::ffi::OsString::from("/")),
            Component::Prefix(prefix) => Some(prefix.as_os_str().to_os_string()),
            Component::CurDir => None,
        })
        .collect()
}

fn push_resolved_part(resolved: &mut PathBuf, part: std::ffi::OsString) -> Option<()> {
    if part.as_os_str() == std::ffi::OsStr::new("..") {
        if !resolved.pop() {
            return None;
        }
    } else if part.as_os_str() == std::ffi::OsStr::new("/") {
        resolved.push(Path::new("/"));
    } else {
        resolved.push(part);
    }
    Some(())
}

fn resolve_path(path: PathBuf, links: usize) -> Option<PathBuf> {
    resolve_pending(path_parts(&path).into(), PathBuf::new(), links)
}

fn resolve_pending(
    mut pending: std::collections::VecDeque<std::ffi::OsString>,
    mut resolved: PathBuf,
    links: usize,
) -> Option<PathBuf> {
    if links > 40 {
        return None;
    }
    while let Some(part) = pending.pop_front() {
        push_resolved_part(&mut resolved, part)?;
        match std::fs::symlink_metadata(&resolved) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                let target = std::fs::read_link(&resolved).ok()?;
                resolved.pop();
                for component in path_parts(&target).into_iter().rev() {
                    pending.push_front(component);
                }
                return resolve_pending(pending, resolved, links + 1);
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // No later component can be a symlink below a missing
                // ancestor. A later `..` could walk back to an existing
                // symlink, so refuse that ambiguous suffix instead of
                // normalizing it lexically.
                if pending
                    .iter()
                    .any(|part| part.as_os_str() == std::ffi::OsStr::new(".."))
                {
                    return None;
                }
                for remaining in pending {
                    push_resolved_part(&mut resolved, remaining)?;
                }
                return Some(resolved);
            }
            Err(_) => return None,
        }
    }
    Some(resolved)
}

/// Flock allowlist rule, matched against canonical argv.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandRule {
    /// Covered family.
    pub family: ActionKind,
    /// Exact argv prefix.
    pub argv_prefix: Vec<String>,
}

impl CommandRule {
    /// Validates that the rule is explicit and covers only a positively known,
    /// non-executable family. Destructive and executable-bearing semantics
    /// come from the same tables used by risk derivation.
    pub fn validate(&self) -> Result<(), String> {
        const MULTI_VERB: &[&str] = &[
            "git", "cargo", "npm", "pnpm", "bun", "docker", "gh", "kubectl",
        ];
        let Some(first) = self.argv_prefix.first() else {
            return Err("allowlist rule needs argv".into());
        };
        if self.argv_prefix.iter().any(|token| token.trim().is_empty()) {
            return Err("allowlist rule has an empty token".into());
        }
        let program = program_name(first);
        let Some(semantics) = program_semantics(program) else {
            return Err(format!("allowlist program is not recognized: {program}"));
        };
        if semantics.destructive || semantics.executable {
            return Err(format!(
                "allowlist cannot cover destructive or executable program {program}"
            ));
        }
        if MULTI_VERB.contains(&program) && self.argv_prefix.len() < 2 {
            return Err(format!("allowlist needs an explicit {program} subcommand"));
        }
        if argv_has_forbidden_rule_semantics(&self.argv_prefix) {
            return Err("allowlist cannot cover destructive or executable arguments".into());
        }
        Ok(())
    }

    /// Matches only when argv starts with the exact prefix and the full argv
    /// does not add destructive or executable-bearing arguments.
    pub fn matches(&self, command: &ActionCommand) -> bool {
        command.kind == self.family
            && command.argv.len() >= self.argv_prefix.len()
            && command
                .argv
                .iter()
                .zip(&self.argv_prefix)
                .all(|(a, b)| a == b)
            && !argv_has_forbidden_rule_semantics(&command.argv)
    }
}

/// Rule set of one flock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FencePolicy {
    /// Version frozen in approvals.
    pub version: String,
    /// Allowed low-risk families.
    pub rules: Vec<CommandRule>,
}

impl FencePolicy {
    /// Validates that no rule covers a destructive or executable-bearing
    /// command. `CommandRule::validate` is the single enforcement point.
    pub fn new(version: impl Into<String>, rules: Vec<CommandRule>) -> Result<Self, String> {
        for rule in &rules {
            rule.validate()?;
        }
        Ok(Self {
            version: version.into(),
            rules,
        })
    }

    /// Minimal policy: nothing is allowlisted.
    pub fn restrictive(version: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            rules: Vec::new(),
        }
    }
}

/// Derives the action family from argv. A declared always-gated family is a
/// floor and cannot be lowered by argv.
pub fn derive_action_kind(argv: &[String], declared: ActionKind) -> ActionKind {
    if declared.is_always_gated() {
        return declared;
    }
    let program = argv
        .first()
        .map(|token| {
            std::path::Path::new(token)
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .unwrap_or(token.as_str())
                .to_owned()
        })
        .unwrap_or_default();
    let verbs: Vec<&str> = argv.iter().skip(1).map(String::as_str).collect();
    match program.as_str() {
        "git" => match verbs.first().copied() {
            Some("push") => ActionKind::Push,
            Some("rm") => ActionKind::Delete,
            _ => ActionKind::Exec,
        },
        "cargo" | "npm" | "pnpm" | "bun" => match verbs.first().copied() {
            Some("publish") => ActionKind::Publish,
            Some("deploy") => ActionKind::Deploy,
            _ => ActionKind::Exec,
        },
        "rm" | "rmdir" | "unlink" => ActionKind::Delete,
        "chmod" | "chown" | "chgrp" => ActionKind::Grant,
        "deploy" | "kubectl" | "terraform" => ActionKind::Deploy,
        "" => declared,
        _ => ActionKind::Exec,
    }
}

/// Positive program semantics. Unknown programs are never read or reusable;
/// they fall back to `Execute` and require a gate.
#[derive(Debug, Clone, Copy)]
struct ProgramSemantics {
    name: &'static str,
    read: bool,
    network: bool,
    destructive: bool,
    executable: bool,
    destructive_options: &'static [&'static str],
    executable_options: &'static [&'static str],
}

const PROGRAM_SEMANTICS: &[ProgramSemantics] = &[
    ProgramSemantics::read("cat"),
    ProgramSemantics::read("ls"),
    ProgramSemantics::read("head"),
    ProgramSemantics::read("tail"),
    ProgramSemantics::read("grep"),
    ProgramSemantics {
        name: "rg",
        read: true,
        executable_options: &["--pre", "--hostname-bin"],
        ..ProgramSemantics::read("rg")
    },
    ProgramSemantics::read("stat"),
    ProgramSemantics::read("diff"),
    ProgramSemantics::read("wc"),
    ProgramSemantics::read("pwd"),
    ProgramSemantics::read("file"),
    ProgramSemantics::read("readlink"),
    ProgramSemantics::read("realpath"),
    ProgramSemantics::network("curl"),
    ProgramSemantics::network("wget"),
    ProgramSemantics {
        name: "ssh",
        network: true,
        executable: true,
        ..ProgramSemantics::known("ssh")
    },
    ProgramSemantics {
        name: "scp",
        network: true,
        executable: true,
        ..ProgramSemantics::known("scp")
    },
    ProgramSemantics {
        name: "rsync",
        network: true,
        executable: true,
        destructive_options: &["--delete"],
        ..ProgramSemantics::known("rsync")
    },
    ProgramSemantics::destructive("rm"),
    ProgramSemantics::destructive("rmdir"),
    ProgramSemantics::destructive("unlink"),
    ProgramSemantics::destructive("mv"),
    ProgramSemantics::destructive("dd"),
    ProgramSemantics::destructive("tee"),
    ProgramSemantics::destructive("install"),
    ProgramSemantics::destructive("shred"),
    ProgramSemantics::destructive("wipefs"),
    ProgramSemantics::destructive("mkfs"),
    ProgramSemantics::destructive("fdisk"),
    ProgramSemantics::destructive("sfdisk"),
    ProgramSemantics::destructive("parted"),
    ProgramSemantics::destructive("chmod"),
    ProgramSemantics::destructive("chown"),
    ProgramSemantics::destructive("chgrp"),
    ProgramSemantics::destructive("kill"),
    ProgramSemantics::destructive("pkill"),
    ProgramSemantics::destructive("shutdown"),
    ProgramSemantics::destructive("reboot"),
    ProgramSemantics::destructive("halt"),
    ProgramSemantics::destructive("poweroff"),
    ProgramSemantics::destructive("truncate"),
    ProgramSemantics::destructive("mount"),
    ProgramSemantics::destructive("umount"),
    ProgramSemantics::executable("sh"),
    ProgramSemantics::executable("bash"),
    ProgramSemantics::executable("zsh"),
    ProgramSemantics::executable("dash"),
    ProgramSemantics::executable("ksh"),
    ProgramSemantics::executable("fish"),
    ProgramSemantics::executable("csh"),
    ProgramSemantics::executable("tcsh"),
    ProgramSemantics::executable("pwsh"),
    ProgramSemantics::executable("powershell"),
    ProgramSemantics::executable("env"),
    ProgramSemantics::executable("sudo"),
    ProgramSemantics::executable("xargs"),
    ProgramSemantics::executable("eval"),
    ProgramSemantics::executable("exec"),
    ProgramSemantics::executable("command"),
    ProgramSemantics::executable("nohup"),
    ProgramSemantics::executable("timeout"),
    ProgramSemantics::executable("nice"),
    ProgramSemantics::executable("stdbuf"),
    ProgramSemantics::executable("awk"),
    ProgramSemantics {
        name: "sed",
        executable: true,
        destructive_options: &["-i"],
        ..ProgramSemantics::executable("sed")
    },
    ProgramSemantics {
        name: "perl",
        executable: true,
        destructive_options: &["-i", "-pi"],
        executable_options: &["-e", "-E"],
        ..ProgramSemantics::executable("perl")
    },
    ProgramSemantics {
        name: "python",
        executable: true,
        executable_options: &["-c"],
        ..ProgramSemantics::executable("python")
    },
    ProgramSemantics {
        name: "python3",
        executable: true,
        executable_options: &["-c"],
        ..ProgramSemantics::executable("python3")
    },
    ProgramSemantics {
        name: "ruby",
        executable: true,
        executable_options: &["-e"],
        ..ProgramSemantics::executable("ruby")
    },
    ProgramSemantics {
        name: "node",
        executable: true,
        executable_options: &["-e", "--eval"],
        ..ProgramSemantics::executable("node")
    },
    ProgramSemantics {
        name: "php",
        executable: true,
        executable_options: &["-r"],
        ..ProgramSemantics::executable("php")
    },
    ProgramSemantics {
        name: "lua",
        executable: true,
        executable_options: &["-e"],
        ..ProgramSemantics::executable("lua")
    },
    ProgramSemantics {
        name: "find",
        executable: true,
        destructive_options: &["-delete"],
        executable_options: &["-exec", "-execdir", "-ok", "-okdir"],
        ..ProgramSemantics::executable("find")
    },
    ProgramSemantics::known("git"),
    ProgramSemantics::known("cargo"),
    ProgramSemantics::known("npm"),
    ProgramSemantics::known("pnpm"),
    ProgramSemantics::known("bun"),
    ProgramSemantics::known("docker"),
    ProgramSemantics::known("gh"),
    ProgramSemantics::known("kubectl"),
    ProgramSemantics::known("terraform"),
];

impl ProgramSemantics {
    const fn known(name: &'static str) -> Self {
        Self {
            name,
            read: false,
            network: false,
            destructive: false,
            executable: false,
            destructive_options: &[],
            executable_options: &[],
        }
    }

    const fn read(name: &'static str) -> Self {
        Self {
            read: true,
            ..Self::known(name)
        }
    }

    const fn network(name: &'static str) -> Self {
        Self {
            network: true,
            ..Self::known(name)
        }
    }

    const fn destructive(name: &'static str) -> Self {
        Self {
            destructive: true,
            ..Self::known(name)
        }
    }

    const fn executable(name: &'static str) -> Self {
        Self {
            executable: true,
            ..Self::known(name)
        }
    }
}

/// Destructive verbs and subcommands. Both risk derivation and rule
/// validation consult this table, including option values such as
/// `--delete` and `--pre=rm`.
const DESTRUCTIVE_VERBS: &[&str] = &[
    "rm", "rmdir", "unlink", "mv", "dd", "tee", "install", "shred", "wipefs", "mkfs", "delete",
    "destroy", "drop", "reset", "clean", "push", "deploy", "publish", "chmod", "chown", "chgrp",
    "sudo", "shutdown", "reboot", "halt", "poweroff", "truncate", "mount", "umount", "kill",
];
const NETWORK_TOKENS: &[&str] = &[
    "curl", "wget", "ssh", "scp", "rsync", "fetch", "clone", "install", "pull", "push",
];
const SHELL_PROGRAMS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "csh",
    "tcsh",
    "pwsh",
    "powershell",
];

/// Program name without a directory prefix.
fn program_name(token: &str) -> &str {
    Path::new(token)
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or(token)
}

fn program_semantics(program: &str) -> Option<&'static ProgramSemantics> {
    PROGRAM_SEMANTICS
        .iter()
        .find(|semantics| semantics.name == program)
        .or_else(|| {
            if program.starts_with("mkfs.") {
                PROGRAM_SEMANTICS
                    .iter()
                    .find(|semantics| semantics.name == "mkfs")
            } else {
                None
            }
        })
}

fn token_is_destructive(token: &str) -> bool {
    let bare = token.trim_start_matches('-');
    [token, bare]
        .into_iter()
        .chain(
            bare.split_once('=')
                .into_iter()
                .flat_map(|(flag, value)| [flag, value].into_iter()),
        )
        .any(|candidate| {
            let candidate = program_name(candidate);
            DESTRUCTIVE_VERBS.contains(&candidate)
                || program_semantics(candidate).is_some_and(|semantics| semantics.destructive)
        })
}

fn has_option_prefix(args: &[String], prefixes: &[&str]) -> bool {
    args.iter()
        .take_while(|argument| argument.as_str() != "--")
        .any(|argument| prefixes.iter().any(|prefix| argument.starts_with(prefix)))
}

fn option_payloads<'a>(args: &'a [String], option: &str) -> Vec<Option<&'a str>> {
    let mut payloads = Vec::new();
    for (index, argument) in args.iter().enumerate() {
        if argument == "--" {
            break;
        }
        if argument == option {
            payloads.push(args.get(index + 1).map(String::as_str));
        } else if let Some(value) = argument.strip_prefix(option) {
            if option.starts_with("--") {
                if let Some(value) = value.strip_prefix('=') {
                    payloads.push(Some(value));
                }
            } else if !value.is_empty() {
                payloads.push(Some(value));
            }
        }
    }
    payloads
}

fn argv_has_forbidden_rule_semantics(argv: &[String]) -> bool {
    let program = argv.first().map(|token| program_name(token)).unwrap_or("");
    if program_semantics(program)
        .is_some_and(|semantics| semantics.destructive || semantics.executable)
    {
        return true;
    }
    if argv.iter().any(|token| token_is_destructive(token)) {
        return true;
    }
    program_semantics(program).is_some_and(|semantics| {
        has_option_prefix(&argv[1..], semantics.destructive_options)
            || semantics
                .executable_options
                .iter()
                .any(|option| !option_payloads(&argv[1..], option).is_empty())
    })
}

/// Risk of the argv seen literally. Read is a positive classification; all
/// unknown programs and all executable-bearing options fail closed.
fn literal_risk(argv: &[String]) -> RiskClass {
    let program = argv.first().map(|token| program_name(token)).unwrap_or("");
    let semantics = program_semantics(program);
    let mut derived = match semantics {
        Some(semantics) if semantics.destructive => RiskClass::Destructive,
        Some(semantics) if semantics.executable => RiskClass::Execute,
        Some(semantics) if semantics.network => RiskClass::Network,
        Some(semantics) if semantics.read => RiskClass::Read,
        _ => RiskClass::Execute,
    };
    for token in argv {
        if token_is_destructive(token) {
            return RiskClass::Destructive;
        }
        let bare = token.trim_start_matches('-');
        if NETWORK_TOKENS.contains(&bare) && derived < RiskClass::Network {
            derived = RiskClass::Network;
        }
    }
    if let Some(semantics) = semantics {
        if has_option_prefix(&argv[1..], semantics.destructive_options) {
            return RiskClass::Destructive;
        }
        for option in semantics.executable_options {
            for payload in option_payloads(&argv[1..], option) {
                let payload_risk = payload.map_or(RiskClass::Execute, executable_payload_risk);
                derived = derived.max(RiskClass::Execute).max(payload_risk);
            }
        }
    }
    derived
}

fn executable_payload_risk(payload: &str) -> RiskClass {
    if payload
        .split_whitespace()
        .next()
        .is_some_and(token_is_destructive)
    {
        return RiskClass::Destructive;
    }
    script_risk(payload)
}

/// What the option scan could prove about an inline `-c` command.
enum ShellInvocation<'a> {
    /// These arguments start no inline command.
    None,
    /// The exact script that `-c` received.
    Inline(&'a str),
    /// A `-c` flag is present but its operand is missing or unparseable, so
    /// the command cannot be certified as anything less than always gated.
    Ambiguous,
}

/// Short shell options that take the next argument as their operand. Reading
/// them as flags would let `bash -O extglob -c ...` hide the inline script.
const SHELL_OPERAND_OPTIONS: &[char] = &['O', 'o'];
/// Long shell options that take the next argument as their operand.
const SHELL_LONG_OPERAND_OPTIONS: &[&str] = &["--rcfile", "--init-file"];

/// Finds a shell `-c` command string in the arguments that follow a program.
///
/// Option operands are consumed instead of being mistaken for a script file,
/// so `bash -O extglob -c 'rm -rf /'` is judged by `rm -rf /`. A `-c` without
/// an operand is reported as ambiguous and treated as always gated.
fn shell_command(args: &[String]) -> ShellInvocation<'_> {
    let mut index = 0;
    while index < args.len() {
        let argument = &args[index];
        if argument == "--" || argument == "-" {
            return ShellInvocation::None;
        }
        if argument.starts_with("--") {
            index += if SHELL_LONG_OPERAND_OPTIONS.contains(&argument.as_str()) {
                2
            } else {
                1
            };
            continue;
        }
        let Some(flags) = argument
            .strip_prefix('-')
            .or_else(|| argument.strip_prefix('+'))
        else {
            // First operand is a script file, not an inline command.
            return ShellInvocation::None;
        };
        for (position, flag) in flags.char_indices() {
            if flag == 'c' {
                return match args.get(index + 1) {
                    Some(script) => ShellInvocation::Inline(script),
                    None => ShellInvocation::Ambiguous,
                };
            }
            if SHELL_OPERAND_OPTIONS.contains(&flag) {
                // The operands are attached to the option (`-Oextglob`) or are
                // the next argument (`-O extglob`); either way the scan must
                // skip them and keep looking for `-c`.
                if position + flag.len_utf8() == flags.len() {
                    index += 1;
                }
                break;
            }
        }
        index += 1;
    }
    ShellInvocation::None
}

/// Risk of an inline shell script. It is split conservatively, so a quoted
/// `rm` inside `bash -c` is still seen as destructive.
fn script_risk(script: &str) -> RiskClass {
    let mut derived = RiskClass::Execute;
    for raw in script.split(|character: char| {
        character.is_whitespace()
            || matches!(character, ';' | '&' | '|' | '(' | ')' | '`' | '\n' | '\r')
    }) {
        let token = raw.trim_matches(|character: char| matches!(character, '\'' | '"' | '\\'));
        if token.is_empty() {
            continue;
        }
        if token_is_destructive(token) {
            return RiskClass::Destructive;
        }
        if NETWORK_TOKENS.contains(&token) && derived < RiskClass::Network {
            derived = RiskClass::Network;
        }
    }
    derived
}

/// Derives the risk from argv, with the declared class acting as a floor.
///
/// Shell wrappers are opened: `bash -c`, `sh -c`, `sudo bash -c` and
/// `env -i bash -c` are judged by the inline script, not by the shell name.
pub fn derive_risk(argv: &[String], declared: RiskClass) -> RiskClass {
    let mut derived = literal_risk(argv);
    for (index, token) in argv.iter().enumerate() {
        if !SHELL_PROGRAMS.contains(&program_name(token)) {
            continue;
        }
        match shell_command(&argv[index + 1..]) {
            ShellInvocation::Inline(script) => derived = derived.max(script_risk(script)),
            // A shell that asked for `-c` but whose script cannot be isolated
            // is never reusable: the payload is unknown.
            ShellInvocation::Ambiguous => derived = derived.max(RiskClass::Destructive),
            ShellInvocation::None => {}
        }
    }
    derived.max(declared)
}

/// Why policy allowed an action. The reason is part of the audit trail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllowReason {
    /// An active grant authorized this exact command.
    GrantUsed,
    /// A flock allowlist rule covered the command.
    RuleUsed,
    /// The command only reads inside the declared fence.
    ReadScope,
    /// The command writes inside the declared fence.
    WriteScope,
}

impl AllowReason {
    /// Canonical stored word used in messages and audit.
    pub const fn word(self) -> &'static str {
        match self {
            Self::GrantUsed => "grant_used",
            Self::RuleUsed => "rule_used",
            Self::ReadScope => "read_scope",
            Self::WriteScope => "write_scope",
        }
    }
}

/// Evaluation result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyOutcome {
    /// Allowed, with an auditable reason.
    Allow {
        /// Typed reason, never a free-form string.
        reason: AllowReason,
    },
    /// Needs a human decision.
    Gate {
        /// Risk that motivates the gate.
        risk: RiskClass,
    },
    /// Denied without a gate.
    Deny {
        /// `capability_missing` or `policy_denied`.
        reason: &'static str,
    },
}

/// Evaluation context; nothing here reads a terminal or the disk.
pub struct Evaluation<'a> {
    /// Adapter support computed from the manifest.
    pub adapter: AdapterSupport,
    /// Fence verdict computed from the command.
    pub fence: FenceVerdict,
    /// Active grants.
    pub grants: &'a [Grant],
}

/// Evaluates in the order of plan section 7.3.
pub fn evaluate(
    command: &ActionCommand,
    risk: RiskClass,
    context: &Evaluation<'_>,
    policy: &FencePolicy,
    now: Timestamp,
) -> PolicyOutcome {
    if context.adapter == AdapterSupport::Missing {
        return PolicyOutcome::Deny {
            reason: "capability_missing",
        };
    }
    if context.fence == FenceVerdict::Outside {
        return PolicyOutcome::Deny {
            reason: "policy_denied",
        };
    }
    if context
        .grants
        .iter()
        .any(|grant| grant.matches(command, now))
    {
        return PolicyOutcome::Allow {
            reason: AllowReason::GrantUsed,
        };
    }
    if risk == RiskClass::Destructive || command.kind.is_always_gated() {
        return PolicyOutcome::Gate { risk };
    }
    if policy.rules.iter().any(|rule| rule.matches(command)) {
        return PolicyOutcome::Allow {
            reason: AllowReason::RuleUsed,
        };
    }
    match risk {
        RiskClass::Read => PolicyOutcome::Allow {
            reason: AllowReason::ReadScope,
        },
        RiskClass::Write => PolicyOutcome::Allow {
            reason: AllowReason::WriteScope,
        },
        RiskClass::Network | RiskClass::Execute => PolicyOutcome::Gate { risk },
        RiskClass::Destructive => PolicyOutcome::Gate { risk },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::gate::{ChatApproval, DecisionScope, HumanActor};
    use crate::chat::ids::{ChatApprovalId, GrantId, SessionId, TurnId};
    use ulid::Ulid;

    fn exec(argv: &[&str]) -> ActionCommand {
        ActionCommand::new(
            ActionKind::Exec,
            argv.iter().map(|arg| (*arg).to_string()).collect(),
            "/repo",
            Vec::new(),
        )
        .unwrap()
    }

    fn grant_for(command: &ActionCommand, now: Timestamp) -> Grant {
        let mut approval = ChatApproval::request(
            ChatApprovalId::from_ulid(Ulid::new()),
            SessionId::from_ulid(Ulid::new()),
            Some(TurnId::from_ulid(Ulid::new())),
            command.clone(),
            RiskClass::Network,
            None,
            "p1",
            now,
            60_000,
        )
        .unwrap();
        let evidence =
            crate::chat::gate::CommandEvidence::shown(approval.id, approval.command.clone());
        approval
            .approve(
                GrantId::from_ulid(Ulid::new()),
                DecisionScope::Once,
                &HumanActor::new("luis"),
                &evidence,
                now,
            )
            .unwrap()
    }

    fn fence(root: &std::path::Path) -> Fence {
        Fence::new(root.display().to_string()).unwrap()
    }

    fn exec_in(cwd: &std::path::Path, argv: &[&str]) -> ActionCommand {
        ActionCommand::new(
            ActionKind::Exec,
            argv.iter().map(|arg| (*arg).to_string()).collect(),
            cwd.display().to_string(),
            Vec::new(),
        )
        .unwrap()
    }

    #[test]
    fn fence_is_component_aware() {
        let root = tempfile::tempdir().unwrap();
        let sibling = tempfile::tempdir().unwrap();
        let fence = fence(root.path());
        assert_eq!(
            fence.check(&exec_in(root.path(), &["true"])),
            FenceVerdict::Inside
        );

        let mut outside = exec_in(root.path(), &["true"]);
        outside.cwd = sibling.path().display().to_string();
        assert_eq!(fence.check(&outside), FenceVerdict::Outside);

        let mut escape = exec_in(root.path(), &["true"]);
        escape.cwd = format!("{}/../etc", root.path().display());
        assert_eq!(fence.check(&escape), FenceVerdict::Outside);

        let mut relative = exec_in(root.path(), &["true"]);
        relative.cwd = "repo".into();
        assert_eq!(fence.check(&relative), FenceVerdict::Outside);
    }

    #[test]
    fn fence_resolves_symlinks_in_cwd_argv_and_paths() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(outside.path().join("secret")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("link")).unwrap();
        let fence = fence(root.path());

        let mut via_link = exec_in(root.path(), &["true"]);
        via_link.cwd = root.path().join("link").display().to_string();
        assert_eq!(
            fence.check(&via_link),
            FenceVerdict::Outside,
            "a cwd symlink must not escape the root"
        );

        assert_eq!(
            fence.check(&exec_in(root.path(), &["cat", "link/secret"])),
            FenceVerdict::Outside,
            "an argv path through a symlink must be resolved"
        );
        assert_eq!(
            fence.check(&exec_in(root.path(), &["cat", "link"])),
            FenceVerdict::Outside,
            "a bare name must be resolved as a possible path"
        );
        assert_eq!(
            fence.check(&exec_in(root.path(), &["cat", "link/file"])),
            FenceVerdict::Outside,
            "a bare name in front of a missing suffix must still resolve"
        );
        assert_eq!(
            fence.check(&exec_in(root.path(), &["cat", "inside/file"])),
            FenceVerdict::Inside
        );
        assert_eq!(
            fence.check(&exec_in(root.path(), &["cat", "/etc/passwd"])),
            FenceVerdict::Outside
        );
        assert_eq!(
            fence.check(&exec_in(root.path(), &["cat", "../escape"])),
            FenceVerdict::Outside
        );
        assert_eq!(
            fence.check(&exec_in(root.path(), &["cat", "--out=link/secret"])),
            FenceVerdict::Outside
        );

        let mut paths = exec_in(root.path(), &["true"]);
        paths.paths = vec!["file:/etc/passwd".into()];
        assert_eq!(fence.check(&paths), FenceVerdict::Outside);
        paths.paths = vec!["link".into()];
        assert_eq!(
            fence.check(&paths),
            FenceVerdict::Outside,
            "a path ref without a slash must be resolved"
        );
        paths.paths = vec!["file:link".into()];
        assert_eq!(
            fence.check(&paths),
            FenceVerdict::Outside,
            "a typed path ref without a slash must be resolved"
        );
        paths.paths = vec!["branch:fix/retry".into(), "file:inside/x".into()];
        assert_eq!(
            fence.check(&paths),
            FenceVerdict::Inside,
            "branch labels are not filesystem paths"
        );
    }

    #[test]
    fn fence_refuses_shell_strings_and_attached_short_options() {
        let root = tempfile::tempdir().unwrap();
        let fence = fence(root.path());
        assert_eq!(
            fence.check(&exec_in(root.path(), &["sh", "-c", "cat /etc/passwd"])),
            FenceVerdict::Outside,
            "an inline shell script cannot be certified from argv"
        );
        assert_eq!(
            fence.check(&exec_in(
                root.path(),
                &["sudo", "-u", "root", "sh", "-c", "cat /etc/passwd"]
            )),
            FenceVerdict::Outside,
            "a shell behind a wrapper is still opaque"
        );
        assert_eq!(
            fence.check(&exec_in(root.path(), &["eval", "cat /etc/passwd"])),
            FenceVerdict::Outside,
            "eval is shell indirection too"
        );
        assert_eq!(
            fence.check(&exec_in(root.path(), &["cc", "-o/tmp/out", "main.c"])),
            FenceVerdict::Outside,
            "an attached output path must not be skipped"
        );
        assert_eq!(
            fence.check(&exec_in(root.path(), &["cc", "-I/etc", "main.c"])),
            FenceVerdict::Outside,
            "an attached include path must not be skipped"
        );
        assert_eq!(
            fence.check(&exec_in(root.path(), &["cc", "-o", "output", "main.c"])),
            FenceVerdict::Inside,
            "separate path operands remain parseable"
        );
    }

    #[test]
    fn fence_resolves_dangling_symlinks_before_appending_suffixes() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let missing_target = outside.path().join("not-created-yet");
        std::os::unix::fs::symlink(&missing_target, root.path().join("link")).unwrap();
        let fence = fence(root.path());

        assert_eq!(
            fence.check(&exec_in(root.path(), &["cat", "link/new-file"])),
            FenceVerdict::Outside,
            "a dangling link must not be treated as a normal directory"
        );
        assert_eq!(
            fence.check(&exec_in(root.path(), &["cat", "new-file"])),
            FenceVerdict::Inside,
            "a genuinely new file inside the root is still allowed"
        );
    }

    #[test]
    fn policy_order_matters() {
        let policy = FencePolicy::restrictive("p1");
        let command = exec(&["cargo", "test"]);
        let now = Timestamp::from_millis(10);
        let grants: Vec<Grant> = Vec::new();
        let deny = Evaluation {
            adapter: AdapterSupport::Missing,
            fence: FenceVerdict::Inside,
            grants: &grants,
        };
        assert_eq!(
            evaluate(&command, RiskClass::Execute, &deny, &policy, now),
            PolicyOutcome::Deny {
                reason: "capability_missing"
            }
        );
        let outside = Evaluation {
            adapter: AdapterSupport::Declared,
            fence: FenceVerdict::Outside,
            grants: &grants,
        };
        assert_eq!(
            evaluate(&command, RiskClass::Execute, &outside, &policy, now),
            PolicyOutcome::Deny {
                reason: "policy_denied"
            }
        );
        let inside = Evaluation {
            adapter: AdapterSupport::Declared,
            fence: FenceVerdict::Inside,
            grants: &grants,
        };
        assert_eq!(
            evaluate(&command, RiskClass::Read, &inside, &policy, now),
            PolicyOutcome::Allow {
                reason: AllowReason::ReadScope
            }
        );
        assert_eq!(
            evaluate(&command, RiskClass::Execute, &inside, &policy, now),
            PolicyOutcome::Gate {
                risk: RiskClass::Execute
            }
        );
    }

    #[test]
    fn grant_wins_before_rule() {
        let command = exec(&["cargo", "publish"]);
        let grants = vec![grant_for(&command, Timestamp::from_millis(10))];
        let context = Evaluation {
            adapter: AdapterSupport::Declared,
            fence: FenceVerdict::Inside,
            grants: &grants,
        };
        let policy = FencePolicy::new(
            "p1",
            vec![CommandRule {
                family: ActionKind::Exec,
                argv_prefix: vec!["cargo".into(), "test".into()],
            }],
        )
        .unwrap();
        assert_eq!(
            evaluate(
                &command,
                RiskClass::Network,
                &context,
                &policy,
                Timestamp::from_millis(20)
            ),
            PolicyOutcome::Allow {
                reason: AllowReason::GrantUsed
            }
        );
    }

    #[test]
    fn destructive_rule_is_rejected_on_load() {
        for prefix in [
            vec!["rm".to_string()],
            vec!["git".to_string(), "push".to_string()],
            vec!["cargo".to_string(), "publish".to_string()],
        ] {
            assert!(
                FencePolicy::new(
                    "p1",
                    vec![CommandRule {
                        family: ActionKind::Exec,
                        argv_prefix: prefix,
                    }]
                )
                .is_err()
            );
        }
    }

    fn argv(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    #[test]
    fn risk_is_derived_from_argv_with_declared_floor() {
        assert_eq!(
            derive_risk(&argv(&["cat", "README.md"]), RiskClass::Read),
            RiskClass::Read
        );
        assert_eq!(
            derive_risk(&argv(&["cargo", "test"]), RiskClass::Read),
            RiskClass::Execute
        );
        assert_eq!(
            derive_risk(&argv(&["git", "push"]), RiskClass::Read),
            RiskClass::Destructive
        );
        assert_eq!(
            derive_risk(&argv(&["curl", "https://example.com"]), RiskClass::Read),
            RiskClass::Network
        );
        assert_eq!(
            derive_risk(&argv(&["cat"]), RiskClass::Destructive),
            RiskClass::Destructive,
            "declared is a floor"
        );
    }

    #[test]
    fn read_programs_are_positive_and_executable_options_escalate() {
        for program in [
            "cat", "ls", "head", "tail", "grep", "rg", "stat", "diff", "wc", "pwd", "file",
            "readlink", "realpath",
        ] {
            assert_eq!(
                derive_risk(&argv(&[program, "input"]), RiskClass::Read),
                RiskClass::Read,
                "{program}"
            );
        }
        for command in [
            argv(&["rg", "--pre", "rm -rf x"]),
            argv(&["rg", "--pre=rm -rf x"]),
            argv(&["rg", "--hostname-bin", "/tmp/hostname-helper"]),
            argv(&["rg", "--hostname-bin=/tmp/hostname-helper"]),
        ] {
            let risk = derive_risk(&command, RiskClass::Read);
            assert!(risk >= RiskClass::Execute, "{command:?}: {risk:?}");
            let action =
                ActionCommand::new(ActionKind::Exec, command, "/repo", Vec::new()).unwrap();
            let grants: Vec<Grant> = Vec::new();
            let context = Evaluation {
                adapter: AdapterSupport::Declared,
                fence: FenceVerdict::Inside,
                grants: &grants,
            };
            assert_eq!(
                evaluate(
                    &action,
                    risk,
                    &context,
                    &FencePolicy::restrictive("p1"),
                    Timestamp::from_millis(10)
                ),
                PolicyOutcome::Gate { risk },
                "executable-bearing read options must gate"
            );
        }
        assert_eq!(
            derive_risk(&argv(&["rg", "--pre", "rm -rf x"]), RiskClass::Read),
            RiskClass::Destructive
        );
        assert_eq!(
            derive_risk(&argv(&["rg", "pattern", "file"]), RiskClass::Read),
            RiskClass::Read
        );
    }

    #[test]
    fn destructive_and_executable_examples_fail_closed() {
        let examples = [
            argv(&["mv", "a", "b"]),
            argv(&["dd", "if=/dev/zero", "of=out"]),
            argv(&["tee", "out"]),
            argv(&["install", "src", "dst"]),
            argv(&["shred", "secret"]),
            argv(&["wipefs", "/dev/sda"]),
            argv(&["find", ".", "-delete"]),
            argv(&["sed", "-i", "s/a/b/", "file"]),
            argv(&["perl", "-pi", "-e", "s/a/b/", "file"]),
            argv(&["python", "-c", "print(1)"]),
            argv(&["git", "clean", "-fdx"]),
            argv(&["rsync", "--delete", "src/", "dst/"]),
            argv(&["docker", "rm", "container"]),
            argv(&["kubectl", "delete", "pod", "name"]),
            argv(&["xargs", "echo"]),
        ];
        for command in examples {
            assert!(
                derive_risk(&command, RiskClass::Read) >= RiskClass::Execute,
                "{command:?}"
            );
            assert!(
                FencePolicy::new(
                    "p1",
                    vec![CommandRule {
                        family: ActionKind::Exec,
                        argv_prefix: command.clone(),
                    }]
                )
                .is_err(),
                "{command:?}"
            );
        }
        assert_eq!(
            derive_risk(&argv(&["unknown-program"]), RiskClass::Read),
            RiskClass::Execute
        );
        assert!(
            FencePolicy::new(
                "p1",
                vec![CommandRule {
                    family: ActionKind::Exec,
                    argv_prefix: vec!["unknown-program".into()],
                }]
            )
            .is_err()
        );
    }

    #[test]
    fn command_tables_cannot_drift_between_rules_and_risk() {
        for semantics in PROGRAM_SEMANTICS {
            if semantics.destructive || semantics.executable {
                let prefix = vec![semantics.name.to_string()];
                assert!(
                    FencePolicy::new(
                        "p1",
                        vec![CommandRule {
                            family: ActionKind::Exec,
                            argv_prefix: prefix.clone(),
                        }]
                    )
                    .is_err(),
                    "{}",
                    semantics.name
                );
                assert!(
                    derive_risk(&prefix, RiskClass::Read) >= RiskClass::Execute,
                    "{}",
                    semantics.name
                );
            }
            for option in semantics.executable_options {
                let command = vec![semantics.name.to_string(), (*option).into(), "echo".into()];
                assert!(
                    FencePolicy::new(
                        "p1",
                        vec![CommandRule {
                            family: ActionKind::Exec,
                            argv_prefix: command.clone(),
                        }]
                    )
                    .is_err(),
                    "{} {option}",
                    semantics.name
                );
                assert!(
                    derive_risk(&command, RiskClass::Read) >= RiskClass::Execute,
                    "{} {option}",
                    semantics.name
                );
            }
            for option in semantics.destructive_options {
                let command = vec![semantics.name.to_string(), (*option).into()];
                assert_eq!(
                    derive_risk(&command, RiskClass::Read),
                    RiskClass::Destructive,
                    "{} {option}",
                    semantics.name
                );
            }
        }
        for verb in DESTRUCTIVE_VERBS {
            let command = vec!["git".to_string(), (*verb).to_string()];
            assert_eq!(
                derive_risk(&command, RiskClass::Read),
                RiskClass::Destructive,
                "{verb}"
            );
            assert!(
                FencePolicy::new(
                    "p1",
                    vec![CommandRule {
                        family: ActionKind::Exec,
                        argv_prefix: command,
                    }]
                )
                .is_err(),
                "{verb}"
            );
        }
    }

    #[test]
    fn a_safe_rule_cannot_cover_dangerous_trailing_arguments() {
        let rule = CommandRule {
            family: ActionKind::Exec,
            argv_prefix: vec!["rg".into(), "pattern".into()],
        };
        assert!(rule.validate().is_ok());
        let dangerous = ActionCommand::new(
            ActionKind::Exec,
            vec!["rg".into(), "pattern".into(), "--pre".into(), "echo".into()],
            "/repo",
            Vec::new(),
        )
        .unwrap();
        assert!(!rule.matches(&dangerous));
    }

    #[test]
    fn shell_wrappers_cannot_hide_a_destructive_command() {
        for argv in [
            argv(&["bash", "-c", "rm -rf /tmp/pasture"]),
            argv(&["sh", "-c", "git push origin main"]),
            argv(&["sudo", "bash", "-c", "rm -rf /tmp/pasture"]),
            argv(&["env", "-i", "PATH=/bin", "bash", "-c", "rm -rf /"]),
            argv(&["bash", "-lc", "chmod 777 /etc/shadow"]),
            // Option operands must not hide the inline script.
            argv(&["bash", "-O", "extglob", "-c", "rm -rf /tmp/pasture"]),
            argv(&["bash", "+O", "extglob", "-c", "rm -rf /tmp/pasture"]),
            argv(&["zsh", "-o", "extendedglob", "-c", "git push origin main"]),
            argv(&["bash", "--norc", "-c", "chmod 777 /etc/shadow"]),
            // A `-c` without its operand cannot be certified.
            argv(&["bash", "-c"]),
        ] {
            assert_eq!(
                derive_risk(&argv, RiskClass::Read),
                RiskClass::Destructive,
                "{argv:?}"
            );
        }
        assert_eq!(
            derive_risk(&argv(&["bash", "-c", "cargo test"]), RiskClass::Read),
            RiskClass::Execute
        );
        assert_eq!(
            derive_risk(
                &argv(&["bash", "-O", "extglob", "-c", "cargo test"]),
                RiskClass::Read
            ),
            RiskClass::Execute
        );
        assert_eq!(
            derive_risk(&argv(&["bash", "script.sh"]), RiskClass::Read),
            RiskClass::Execute
        );
    }

    #[test]
    fn action_kind_is_derived_from_argv() {
        assert_eq!(
            derive_action_kind(&argv(&["git", "push"]), ActionKind::Exec),
            ActionKind::Push
        );
        assert_eq!(
            derive_action_kind(&argv(&["rm", "build"]), ActionKind::Other),
            ActionKind::Delete
        );
        assert_eq!(
            derive_action_kind(&argv(&["rm", "build"]), ActionKind::Deploy),
            ActionKind::Deploy,
            "declared always-gated kind is a floor"
        );
    }

    #[test]
    fn grant_authorizes_an_always_gated_action() {
        let command = ActionCommand::new(
            ActionKind::Push,
            vec!["git".into(), "push".into(), "origin".into(), "fix".into()],
            "/repo",
            Vec::new(),
        )
        .unwrap();
        let grants = vec![grant_for(&command, Timestamp::from_millis(10))];
        let context = Evaluation {
            adapter: AdapterSupport::Declared,
            fence: FenceVerdict::Inside,
            grants: &grants,
        };
        assert_eq!(
            evaluate(
                &command,
                RiskClass::Network,
                &context,
                &FencePolicy::restrictive("p1"),
                Timestamp::from_millis(20)
            ),
            PolicyOutcome::Allow {
                reason: AllowReason::GrantUsed
            }
        );
    }

    #[test]
    fn allowlist_rules_must_be_explicit() {
        for prefix in [
            Vec::new(),
            vec!["cargo".to_string()],
            vec!["sh".to_string(), "-c".to_string()],
            vec!["cargo".to_string(), "".to_string()],
        ] {
            assert!(
                FencePolicy::new(
                    "p1",
                    vec![CommandRule {
                        family: ActionKind::Exec,
                        argv_prefix: prefix,
                    }]
                )
                .is_err()
            );
        }
        assert!(
            FencePolicy::new(
                "p1",
                vec![CommandRule {
                    family: ActionKind::Exec,
                    argv_prefix: vec!["cargo".into(), "test".into()],
                }]
            )
            .is_ok()
        );
    }
}
