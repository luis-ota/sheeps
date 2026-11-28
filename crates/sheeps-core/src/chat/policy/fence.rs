//! Filesystem fence and path resolution.

use std::path::{Component, Path, PathBuf};

use crate::chat::gate::ActionCommand;
use crate::error::{DomainError, DomainResult};

use super::semantics::TrustedExecutables;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceVerdict {
    Inside,
    Outside,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fence {
    root: PathBuf,
    root_display: String,
    executables: TrustedExecutables,
}

const NON_PATH_REF_KINDS: &[&str] = &[
    "branch", "env", "host", "url", "ref", "commit", "tag", "sha", "command",
];

impl Fence {
    pub fn new(root: impl Into<String>, executables: TrustedExecutables) -> DomainResult<Self> {
        let raw = root.into();
        let path = Path::new(&raw);
        if raw.is_empty()
            || raw.contains('\0')
            || !path.is_absolute()
            || path.components().any(|part| part == Component::ParentDir)
        {
            return Err(DomainError::invalid_value("fence root"));
        }
        let canonical =
            std::fs::canonicalize(path).map_err(|_| DomainError::invalid_value("fence root"))?;
        let root_display = canonical.to_string_lossy().into_owned();
        Ok(Self {
            root: canonical,
            root_display,
            executables,
        })
    }

    pub fn root(&self) -> &str {
        &self.root_display
    }

    pub fn check(&self, command: &ActionCommand) -> FenceVerdict {
        let cwd = Path::new(&command.cwd);
        if command.cwd.is_empty()
            || command.cwd.contains('\0')
            || !cwd.is_absolute()
            || cwd.components().any(|part| part == Component::ParentDir)
        {
            return FenceVerdict::Outside;
        }
        let Ok(cwd) = std::fs::canonicalize(cwd) else {
            return FenceVerdict::Outside;
        };
        if !cwd.starts_with(&self.root) {
            return FenceVerdict::Outside;
        }
        let Some(program) = command
            .argv
            .first()
            .and_then(|argv0| self.executables.resolve(argv0))
        else {
            return FenceVerdict::Outside;
        };
        // Opaque executable programs can hide effects that argv cannot prove.
        // This includes shells, busybox applets, find -exec, interpreters and
        // wrappers such as env/sudo/xargs.
        if program.semantics.executable {
            return FenceVerdict::Outside;
        }
        // Git configuration can define aliases (including shell aliases) and
        // change executable behavior. Do not attempt to interpret its config
        // grammar: reject every per-invocation config option before matching
        // path operands.
        if program.name() == "git"
            && command.argv.iter().skip(1).any(|argument| {
                argument == "-c"
                    || argument.starts_with("-c") && !argument.starts_with("--")
                    || argument == "--config"
                    || argument.starts_with("--config=")
            })
        {
            return FenceVerdict::Outside;
        }
        if program
            .semantics
            .executable_subcommands
            .iter()
            .any(|subcommand| {
                command
                    .argv
                    .iter()
                    .skip(1)
                    .any(|argument| argument == subcommand)
            })
        {
            return FenceVerdict::Outside;
        }
        // Options that spawn an arbitrary program or pager are executable
        // payloads hidden behind a read command (e.g. `rg --pre`, `git
        // --open-files-in-pager`). They must never be certified as inside,
        // in both `--opt value` and `--opt=value` forms.
        if has_executable_option(&command.argv[1..], program.semantics.executable_options) {
            return FenceVerdict::Outside;
        }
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

fn argv_path(token: &str) -> Option<&str> {
    if token.is_empty() || token == "-" || token.contains("://") {
        return None;
    }
    // Key=value operands (`of=/outside`, `--output=/outside`) carry the path in the
    // value. Inspecting the literal token would treat `of=/outside` as a harmless
    // file name inside the fence; inspecting the value catches the real write.
    let candidate = token.split_once('=').map_or(token, |(_, value)| value);
    looks_like_path(candidate).then_some(candidate)
}

/// An executable-bearing option of a read program (for example `rg --pre`,
/// `git --open-files-in-pager`) hides an effect argv cannot prove. Match the
/// exact option and the `--option=value` form; both must make the fence refuse.
fn has_executable_option(args: &[String], options: &[&str]) -> bool {
    args.iter()
        .take_while(|argument| argument.as_str() != "--")
        .any(|argument| {
            options.iter().any(|option| {
                argument == option
                    || argument
                        .strip_prefix(option)
                        .is_some_and(|rest| rest.starts_with('='))
            })
        })
}

fn has_attached_short_options(token: &str) -> bool {
    token
        .strip_prefix('-')
        .is_some_and(|flags| !flags.starts_with('-') && flags.chars().count() > 1)
}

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

fn looks_like_path(value: &str) -> bool {
    !value.is_empty() && !value.starts_with('-')
}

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

#[cfg(test)]
mod tests;
