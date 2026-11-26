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
        // The program itself is executed, not written; every other path-like
        // argument must resolve inside the write scope.
        for token in command.argv.iter().skip(1) {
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

/// Resolves `raw` against `base`, following symlinks in every existing
/// ancestor. A non-existent suffix is appended lexically after the deepest
/// existing ancestor was canonicalized.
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
    let mut existing = joined.as_path();
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if let Ok(mut resolved) = std::fs::canonicalize(existing) {
            for component in suffix.iter().rev() {
                match Path::new(component).components().next() {
                    Some(Component::Normal(name)) => resolved.push(name),
                    Some(Component::CurDir) => {}
                    Some(Component::ParentDir) => {
                        if !resolved.pop() {
                            return None;
                        }
                    }
                    _ => return None,
                }
            }
            return Some(resolved);
        }
        let last = existing.components().next_back()?;
        suffix.push(match last {
            Component::Normal(name) => name.to_os_string(),
            Component::ParentDir => std::ffi::OsString::from(".."),
            Component::CurDir => std::ffi::OsString::from("."),
            Component::RootDir | Component::Prefix(_) => return None,
        });
        existing = existing.parent()?;
    }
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
    /// Validates that the rule is explicit: non-empty argv, no empty token, no
    /// shell indirection and a subcommand for multi-verb programs.
    pub fn validate(&self) -> Result<(), String> {
        const SHELLS: &[&str] = &["sh", "bash", "zsh", "env", "xargs", "sudo", "eval", "exec"];
        const MULTI_VERB: &[&str] = &[
            "git", "cargo", "npm", "pnpm", "bun", "docker", "gh", "kubectl",
        ];
        let Some(first) = self.argv_prefix.first() else {
            return Err("allowlist rule needs argv".into());
        };
        if self.argv_prefix.iter().any(|token| token.trim().is_empty()) {
            return Err("allowlist rule has an empty token".into());
        }
        let program = std::path::Path::new(first)
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or(first.as_str());
        if SHELLS.contains(&program) {
            return Err(format!(
                "allowlist cannot start with shell indirection {program}"
            ));
        }
        if MULTI_VERB.contains(&program) && self.argv_prefix.len() < 2 {
            return Err(format!("allowlist needs an explicit {program} subcommand"));
        }
        Ok(())
    }

    /// Matches only when argv starts with the exact prefix.
    pub fn matches(&self, command: &ActionCommand) -> bool {
        command.kind == self.family
            && command.argv.len() >= self.argv_prefix.len()
            && command
                .argv
                .iter()
                .zip(&self.argv_prefix)
                .all(|(a, b)| a == b)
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
    /// Validates that no rule covers a destructive verb.
    pub fn new(version: impl Into<String>, rules: Vec<CommandRule>) -> Result<Self, String> {
        const DESTRUCTIVE: &[&str] = &[
            "rm", "rmdir", "drop", "reset", "push", "deploy", "publish", "chmod", "chown", "sudo",
        ];
        for rule in &rules {
            rule.validate()?;
            if let Some(verb) = rule
                .argv_prefix
                .iter()
                .find(|token| DESTRUCTIVE.contains(&token.to_ascii_lowercase().as_str()))
            {
                return Err(format!("allowlist cannot cover destructive verb {verb}"));
            }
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

/// Derives the risk from argv. The declared class is a floor: argv can raise
/// the risk but never lower it.
const DESTRUCTIVE_TOKENS: &[&str] = &[
    "rm", "rmdir", "unlink", "drop", "reset", "push", "deploy", "publish", "chmod", "chown",
    "chgrp", "sudo", "mkfs", "shutdown", "reboot", "truncate",
];
const NETWORK_TOKENS: &[&str] = &[
    "curl", "wget", "ssh", "scp", "rsync", "fetch", "clone", "install", "pull", "push",
];
const READ_TOKENS: &[&str] = &[
    "cat", "ls", "head", "tail", "grep", "rg", "stat", "diff", "status",
];
const SHELL_PROGRAMS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh", "fish"];

/// Program name without a directory prefix.
fn program_name(token: &str) -> &str {
    Path::new(token)
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or(token)
}

/// Risk of the argv seen literally.
fn literal_risk(argv: &[String]) -> RiskClass {
    let program = argv.first().map(|token| program_name(token)).unwrap_or("");
    let mut derived = if READ_TOKENS.contains(&program) {
        RiskClass::Read
    } else if NETWORK_TOKENS.contains(&program) {
        RiskClass::Network
    } else {
        RiskClass::Execute
    };
    for token in argv {
        if DESTRUCTIVE_TOKENS.contains(&token.as_str()) {
            return RiskClass::Destructive;
        }
        if NETWORK_TOKENS.contains(&token.as_str()) && derived < RiskClass::Network {
            derived = RiskClass::Network;
        }
    }
    derived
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
        if DESTRUCTIVE_TOKENS.contains(&token) {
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
    use crate::chat::ids::{ChatApprovalId, GrantId, SessionId};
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
            None,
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
