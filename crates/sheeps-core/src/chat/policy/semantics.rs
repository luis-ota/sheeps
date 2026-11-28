//! Trusted executable resolution and compartmentalized command semantics.

use std::path::{Component, Path, PathBuf};

use crate::chat::gate::{ActionKind, RiskClass};
use crate::error::{DomainError, DomainResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OptionArity {
    Flag,
    Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OptionSpec {
    pub name: &'static str,
    pub arity: OptionArity,
}

impl OptionSpec {
    const fn flag(name: &'static str) -> Self {
        Self {
            name,
            arity: OptionArity::Flag,
        }
    }

    const fn value(name: &'static str) -> Self {
        Self {
            name,
            arity: OptionArity::Value,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProgramSemantics {
    pub name: &'static str,
    pub trusted_paths: &'static [&'static str],
    pub read: bool,
    pub network: bool,
    pub destructive: bool,
    pub executable: bool,
    pub executable_subcommands: &'static [&'static str],
    pub destructive_options: &'static [&'static str],
    pub executable_options: &'static [&'static str],
    pub options: &'static [OptionSpec],
    pub max_positionals: u8,
}

impl ProgramSemantics {
    const fn known(name: &'static str, trusted_paths: &'static [&'static str]) -> Self {
        Self {
            name,
            trusted_paths,
            read: false,
            network: false,
            destructive: false,
            executable: false,
            executable_subcommands: &[],
            destructive_options: &[],
            executable_options: &[],
            options: &[],
            max_positionals: 0,
        }
    }

    const fn read(
        name: &'static str,
        trusted_paths: &'static [&'static str],
        options: &'static [OptionSpec],
        max_positionals: u8,
    ) -> Self {
        Self {
            read: true,
            options,
            max_positionals,
            ..Self::known(name, trusted_paths)
        }
    }

    const fn network(name: &'static str, trusted_paths: &'static [&'static str]) -> Self {
        Self {
            network: true,
            ..Self::known(name, trusted_paths)
        }
    }

    const fn destructive(name: &'static str, trusted_paths: &'static [&'static str]) -> Self {
        Self {
            destructive: true,
            ..Self::known(name, trusted_paths)
        }
    }

    const fn executable(name: &'static str, trusted_paths: &'static [&'static str]) -> Self {
        Self {
            executable: true,
            ..Self::known(name, trusted_paths)
        }
    }
}

const CAT_PATHS: &[&str] = &["/usr/bin/cat", "/usr/local/bin/cat"];
const LS_PATHS: &[&str] = &["/usr/bin/ls", "/usr/local/bin/ls"];
const HEAD_PATHS: &[&str] = &["/usr/bin/head", "/usr/local/bin/head"];
const TAIL_PATHS: &[&str] = &["/usr/bin/tail", "/usr/local/bin/tail"];
const GREP_PATHS: &[&str] = &["/usr/bin/grep", "/usr/local/bin/grep"];
const RG_PATHS: &[&str] = &["/usr/bin/rg", "/usr/local/bin/rg"];
const STAT_PATHS: &[&str] = &["/usr/bin/stat", "/usr/local/bin/stat"];
const DIFF_PATHS: &[&str] = &["/usr/bin/diff", "/usr/local/bin/diff"];
const WC_PATHS: &[&str] = &["/usr/bin/wc", "/usr/local/bin/wc"];
const PWD_PATHS: &[&str] = &["/usr/bin/pwd", "/usr/local/bin/pwd"];
const FILE_PATHS: &[&str] = &["/usr/bin/file", "/usr/local/bin/file"];
const READLINK_PATHS: &[&str] = &["/usr/bin/readlink", "/usr/local/bin/readlink"];
const REALPATH_PATHS: &[&str] = &["/usr/bin/realpath", "/usr/local/bin/realpath"];
const GIT_PATHS: &[&str] = &["/usr/bin/git", "/usr/local/bin/git"];
const CARGO_PATHS: &[&str] = &["/usr/bin/cargo", "/usr/local/bin/cargo"];
const NPM_PATHS: &[&str] = &["/usr/bin/npm", "/usr/local/bin/npm"];
const PNPM_PATHS: &[&str] = &["/usr/bin/pnpm", "/usr/local/bin/pnpm"];
const BUN_PATHS: &[&str] = &["/usr/bin/bun", "/usr/local/bin/bun"];
const DOCKER_PATHS: &[&str] = &["/usr/bin/docker", "/usr/local/bin/docker"];
const GH_PATHS: &[&str] = &["/usr/bin/gh", "/usr/local/bin/gh"];
const KUBECTL_PATHS: &[&str] = &["/usr/bin/kubectl", "/usr/local/bin/kubectl"];
const TERRAFORM_PATHS: &[&str] = &["/usr/bin/terraform", "/usr/local/bin/terraform"];
const SH_PATHS: &[&str] = &["/usr/bin/sh", "/usr/local/bin/sh"];
const BASH_PATHS: &[&str] = &["/usr/bin/bash", "/usr/local/bin/bash"];
const ZSH_PATHS: &[&str] = &["/usr/bin/zsh", "/usr/local/bin/zsh"];
const DASH_PATHS: &[&str] = &["/usr/bin/dash", "/usr/local/bin/dash"];
const KSH_PATHS: &[&str] = &["/usr/bin/ksh", "/usr/local/bin/ksh"];
const FISH_PATHS: &[&str] = &["/usr/bin/fish", "/usr/local/bin/fish"];
const CSH_PATHS: &[&str] = &["/usr/bin/csh", "/usr/local/bin/csh"];
const TCSH_PATHS: &[&str] = &["/usr/bin/tcsh", "/usr/local/bin/tcsh"];

const PROGRAM_SEMANTICS: &[ProgramSemantics] = &[
    ProgramSemantics::read(
        "cat",
        CAT_PATHS,
        &[
            OptionSpec::flag("-n"),
            OptionSpec::flag("--number"),
            OptionSpec::flag("-b"),
            OptionSpec::flag("--number-nonblank"),
            OptionSpec::flag("-s"),
            OptionSpec::flag("--squeeze-blank"),
            OptionSpec::flag("-v"),
            OptionSpec::flag("--show-nonprinting"),
            OptionSpec::flag("-E"),
            OptionSpec::flag("--show-ends"),
            OptionSpec::flag("-T"),
            OptionSpec::flag("--show-tabs"),
        ],
        u8::MAX,
    ),
    ProgramSemantics::read(
        "ls",
        LS_PATHS,
        &[
            OptionSpec::flag("-a"),
            OptionSpec::flag("--all"),
            OptionSpec::flag("-A"),
            OptionSpec::flag("--almost-all"),
            OptionSpec::flag("-d"),
            OptionSpec::flag("--directory"),
            OptionSpec::flag("-h"),
            OptionSpec::flag("--human-readable"),
            OptionSpec::flag("-l"),
            OptionSpec::flag("-R"),
            OptionSpec::flag("--recursive"),
            OptionSpec::flag("-1"),
        ],
        u8::MAX,
    ),
    ProgramSemantics::read(
        "head",
        HEAD_PATHS,
        &[
            OptionSpec::value("-n"),
            OptionSpec::value("--lines"),
            OptionSpec::value("-c"),
            OptionSpec::value("--bytes"),
            OptionSpec::flag("-q"),
            OptionSpec::flag("-v"),
        ],
        u8::MAX,
    ),
    ProgramSemantics::read(
        "tail",
        TAIL_PATHS,
        &[
            OptionSpec::value("-n"),
            OptionSpec::value("--lines"),
            OptionSpec::value("-c"),
            OptionSpec::value("--bytes"),
            OptionSpec::flag("-q"),
            OptionSpec::flag("-v"),
        ],
        u8::MAX,
    ),
    ProgramSemantics::read(
        "grep",
        GREP_PATHS,
        &[
            OptionSpec::flag("-i"),
            OptionSpec::flag("--ignore-case"),
            OptionSpec::flag("-n"),
            OptionSpec::flag("--line-number"),
            OptionSpec::flag("-v"),
            OptionSpec::flag("--invert-match"),
            OptionSpec::flag("-c"),
            OptionSpec::flag("--count"),
            OptionSpec::flag("-l"),
            OptionSpec::flag("--files-with-matches"),
            OptionSpec::flag("-w"),
            OptionSpec::flag("--word-regexp"),
            OptionSpec::flag("-x"),
            OptionSpec::flag("--line-regexp"),
            OptionSpec::flag("-E"),
            OptionSpec::flag("--extended-regexp"),
            OptionSpec::flag("-F"),
            OptionSpec::flag("--fixed-strings"),
            OptionSpec::value("-e"),
            OptionSpec::value("--regexp"),
        ],
        u8::MAX,
    ),
    ProgramSemantics {
        read: true,
        executable_options: &["--pre", "--hostname-bin"],
        options: &[
            OptionSpec::flag("-i"),
            OptionSpec::flag("--ignore-case"),
            OptionSpec::flag("-n"),
            OptionSpec::flag("--line-number"),
            OptionSpec::flag("-l"),
            OptionSpec::flag("--files-with-matches"),
            OptionSpec::flag("-w"),
            OptionSpec::flag("--word-regexp"),
            OptionSpec::flag("-x"),
            OptionSpec::flag("--line-regexp"),
            OptionSpec::flag("-F"),
            OptionSpec::flag("--fixed-strings"),
            OptionSpec::flag("-c"),
            OptionSpec::flag("--count"),
            OptionSpec::value("-g"),
            OptionSpec::value("--glob"),
            OptionSpec::value("-t"),
            OptionSpec::value("--type"),
        ],
        max_positionals: u8::MAX,
        ..ProgramSemantics::read("rg", RG_PATHS, &[], u8::MAX)
    },
    ProgramSemantics::read(
        "stat",
        STAT_PATHS,
        &[
            OptionSpec::value("-c"),
            OptionSpec::value("--format"),
            OptionSpec::flag("-L"),
            OptionSpec::flag("--dereference"),
        ],
        u8::MAX,
    ),
    ProgramSemantics::read(
        "diff",
        DIFF_PATHS,
        &[
            OptionSpec::flag("-q"),
            OptionSpec::flag("--brief"),
            OptionSpec::flag("-r"),
            OptionSpec::flag("--recursive"),
            OptionSpec::flag("-u"),
            OptionSpec::value("-U"),
            OptionSpec::value("--unified"),
        ],
        u8::MAX,
    ),
    ProgramSemantics::read(
        "wc",
        WC_PATHS,
        &[
            OptionSpec::flag("-l"),
            OptionSpec::flag("-w"),
            OptionSpec::flag("-c"),
            OptionSpec::flag("-m"),
        ],
        u8::MAX,
    ),
    ProgramSemantics::read(
        "pwd",
        PWD_PATHS,
        &[OptionSpec::flag("-L"), OptionSpec::flag("-P")],
        0,
    ),
    ProgramSemantics::read(
        "file",
        FILE_PATHS,
        &[
            OptionSpec::flag("-b"),
            OptionSpec::flag("--brief"),
            OptionSpec::flag("-i"),
            OptionSpec::flag("--mime"),
            OptionSpec::flag("-L"),
            OptionSpec::flag("--dereference"),
        ],
        u8::MAX,
    ),
    ProgramSemantics::read(
        "readlink",
        READLINK_PATHS,
        &[OptionSpec::flag("-f"), OptionSpec::flag("--canonicalize")],
        u8::MAX,
    ),
    ProgramSemantics::read(
        "realpath",
        REALPATH_PATHS,
        &[
            OptionSpec::flag("-e"),
            OptionSpec::flag("--canonicalize-existing"),
            OptionSpec::flag("-m"),
            OptionSpec::flag("--canonicalize-missing"),
        ],
        u8::MAX,
    ),
    ProgramSemantics::network("curl", &["/usr/bin/curl", "/usr/local/bin/curl"]),
    ProgramSemantics::network("wget", &["/usr/bin/wget", "/usr/local/bin/wget"]),
    ProgramSemantics {
        network: true,
        executable: true,
        ..ProgramSemantics::known("ssh", &["/usr/bin/ssh", "/usr/local/bin/ssh"])
    },
    ProgramSemantics {
        network: true,
        executable: true,
        ..ProgramSemantics::known("scp", &["/usr/bin/scp", "/usr/local/bin/scp"])
    },
    ProgramSemantics {
        network: true,
        executable: true,
        destructive_options: &["--delete"],
        ..ProgramSemantics::known("rsync", &["/usr/bin/rsync", "/usr/local/bin/rsync"])
    },
    ProgramSemantics::destructive("rm", &["/usr/bin/rm", "/usr/local/bin/rm"]),
    ProgramSemantics::destructive("rmdir", &["/usr/bin/rmdir", "/usr/local/bin/rmdir"]),
    ProgramSemantics::destructive("unlink", &["/usr/bin/unlink", "/usr/local/bin/unlink"]),
    ProgramSemantics::destructive("mv", &["/usr/bin/mv", "/usr/local/bin/mv"]),
    ProgramSemantics::destructive("dd", &["/usr/bin/dd", "/usr/local/bin/dd"]),
    ProgramSemantics::destructive("tee", &["/usr/bin/tee", "/usr/local/bin/tee"]),
    ProgramSemantics::destructive("install", &["/usr/bin/install", "/usr/local/bin/install"]),
    ProgramSemantics::destructive("shred", &["/usr/bin/shred", "/usr/local/bin/shred"]),
    ProgramSemantics::destructive("wipefs", &["/usr/bin/wipefs", "/usr/local/bin/wipefs"]),
    ProgramSemantics::destructive("mkfs", &["/usr/bin/mkfs", "/usr/local/bin/mkfs"]),
    ProgramSemantics::destructive("fdisk", &["/usr/bin/fdisk", "/usr/local/bin/fdisk"]),
    ProgramSemantics::destructive("sfdisk", &["/usr/bin/sfdisk", "/usr/local/bin/sfdisk"]),
    ProgramSemantics::destructive("parted", &["/usr/bin/parted", "/usr/local/bin/parted"]),
    ProgramSemantics::destructive("chmod", &["/usr/bin/chmod", "/usr/local/bin/chmod"]),
    ProgramSemantics::destructive("chown", &["/usr/bin/chown", "/usr/local/bin/chown"]),
    ProgramSemantics::destructive("chgrp", &["/usr/bin/chgrp", "/usr/local/bin/chgrp"]),
    ProgramSemantics::destructive("kill", &["/usr/bin/kill", "/usr/local/bin/kill"]),
    ProgramSemantics::destructive("pkill", &["/usr/bin/pkill", "/usr/local/bin/pkill"]),
    ProgramSemantics::destructive(
        "shutdown",
        &["/usr/bin/shutdown", "/usr/local/bin/shutdown"],
    ),
    ProgramSemantics::destructive("reboot", &["/usr/bin/reboot", "/usr/local/bin/reboot"]),
    ProgramSemantics::destructive("halt", &["/usr/bin/halt", "/usr/local/bin/halt"]),
    ProgramSemantics::destructive(
        "poweroff",
        &["/usr/bin/poweroff", "/usr/local/bin/poweroff"],
    ),
    ProgramSemantics::destructive(
        "truncate",
        &["/usr/bin/truncate", "/usr/local/bin/truncate"],
    ),
    ProgramSemantics::destructive("mount", &["/usr/bin/mount", "/usr/local/bin/mount"]),
    ProgramSemantics::destructive("umount", &["/usr/bin/umount", "/usr/local/bin/umount"]),
    ProgramSemantics {
        executable_subcommands: &["sh", "ash", "bash", "zsh", "dash", "ksh", "fish"],
        ..ProgramSemantics::executable("busybox", &["/usr/bin/busybox", "/usr/local/bin/busybox"])
    },
    ProgramSemantics {
        executable: true,
        ..ProgramSemantics::known("env", &["/usr/bin/env", "/usr/local/bin/env"])
    },
    ProgramSemantics {
        executable_subcommands: &["test", "run", "bench", "exec"],
        ..ProgramSemantics::known("cargo", CARGO_PATHS)
    },
    ProgramSemantics {
        executable_options: &["--extcmd", "--ext-cmd", "--open-files-in-pager"],
        executable_subcommands: &["difftool", "mergetool"],
        ..ProgramSemantics::known("git", GIT_PATHS)
    },
    ProgramSemantics {
        executable_subcommands: &["test", "run", "start", "exec"],
        ..ProgramSemantics::known("npm", NPM_PATHS)
    },
    ProgramSemantics {
        executable_subcommands: &["test", "run", "start", "exec"],
        ..ProgramSemantics::known("pnpm", PNPM_PATHS)
    },
    ProgramSemantics {
        executable_subcommands: &["test", "run", "start", "exec"],
        ..ProgramSemantics::known("bun", BUN_PATHS)
    },
    ProgramSemantics::executable("sh", SH_PATHS),
    ProgramSemantics::executable("bash", BASH_PATHS),
    ProgramSemantics::executable("zsh", ZSH_PATHS),
    ProgramSemantics::executable("dash", DASH_PATHS),
    ProgramSemantics::executable("ksh", KSH_PATHS),
    ProgramSemantics::executable("fish", FISH_PATHS),
    ProgramSemantics::executable("csh", CSH_PATHS),
    ProgramSemantics::executable("tcsh", TCSH_PATHS),
    ProgramSemantics::executable("pwsh", &["/usr/bin/pwsh", "/usr/local/bin/pwsh"]),
    ProgramSemantics::executable(
        "powershell",
        &["/usr/bin/powershell", "/usr/local/bin/powershell"],
    ),
    ProgramSemantics::executable("sudo", &["/usr/bin/sudo", "/usr/local/bin/sudo"]),
    ProgramSemantics::executable("xargs", &["/usr/bin/xargs", "/usr/local/bin/xargs"]),
    ProgramSemantics::executable("eval", &["/usr/bin/eval", "/usr/local/bin/eval"]),
    ProgramSemantics::executable("exec", &["/usr/bin/exec", "/usr/local/bin/exec"]),
    ProgramSemantics::executable("command", &["/usr/bin/command", "/usr/local/bin/command"]),
    ProgramSemantics::executable("nohup", &["/usr/bin/nohup", "/usr/local/bin/nohup"]),
    ProgramSemantics::executable("timeout", &["/usr/bin/timeout", "/usr/local/bin/timeout"]),
    ProgramSemantics::executable("nice", &["/usr/bin/nice", "/usr/local/bin/nice"]),
    ProgramSemantics::executable("stdbuf", &["/usr/bin/stdbuf", "/usr/local/bin/stdbuf"]),
    ProgramSemantics::executable("awk", &["/usr/bin/awk", "/usr/local/bin/awk"]),
    ProgramSemantics {
        executable: true,
        destructive_options: &["-i"],
        ..ProgramSemantics::executable("sed", &["/usr/bin/sed", "/usr/local/bin/sed"])
    },
    ProgramSemantics {
        executable: true,
        destructive_options: &["-i", "-pi"],
        executable_options: &["-e", "-E"],
        ..ProgramSemantics::executable("perl", &["/usr/bin/perl", "/usr/local/bin/perl"])
    },
    ProgramSemantics {
        executable: true,
        executable_options: &["-c"],
        ..ProgramSemantics::executable("python", &["/usr/bin/python", "/usr/local/bin/python"])
    },
    ProgramSemantics {
        executable: true,
        executable_options: &["-c"],
        ..ProgramSemantics::executable("python3", &["/usr/bin/python3", "/usr/local/bin/python3"])
    },
    ProgramSemantics {
        executable: true,
        executable_options: &["-e"],
        ..ProgramSemantics::executable("ruby", &["/usr/bin/ruby", "/usr/local/bin/ruby"])
    },
    ProgramSemantics {
        executable: true,
        executable_options: &["-e", "--eval"],
        ..ProgramSemantics::executable("node", &["/usr/bin/node", "/usr/local/bin/node"])
    },
    ProgramSemantics {
        executable: true,
        executable_options: &["-r"],
        ..ProgramSemantics::executable("php", &["/usr/bin/php", "/usr/local/bin/php"])
    },
    ProgramSemantics {
        executable: true,
        executable_options: &["-e"],
        ..ProgramSemantics::executable("lua", &["/usr/bin/lua", "/usr/local/bin/lua"])
    },
    ProgramSemantics {
        executable: true,
        destructive_options: &["-delete"],
        executable_options: &["-exec", "-execdir", "-ok", "-okdir"],
        ..ProgramSemantics::executable("find", &["/usr/bin/find", "/usr/local/bin/find"])
    },
    ProgramSemantics::known("docker", DOCKER_PATHS),
    ProgramSemantics::known("gh", GH_PATHS),
    ProgramSemantics::known("kubectl", KUBECTL_PATHS),
    ProgramSemantics::known("terraform", TERRAFORM_PATHS),
];

const DESTRUCTIVE_VERBS: &[&str] = &[
    "rm", "rmdir", "unlink", "mv", "dd", "tee", "install", "shred", "wipefs", "mkfs", "delete",
    "destroy", "drop", "reset", "clean", "push", "deploy", "publish", "chmod", "chown", "chgrp",
    "sudo", "shutdown", "reboot", "halt", "poweroff", "truncate", "mount", "umount", "kill",
];
const NETWORK_TOKENS: &[&str] = &[
    "curl", "wget", "ssh", "scp", "rsync", "fetch", "clone", "install", "pull", "push",
];
const SHELL_NAMES: &[&str] = &[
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

/// An executable authenticated by canonical path, never by basename.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedProgram {
    path: PathBuf,
    pub(crate) semantics: &'static ProgramSemantics,
}

impl ResolvedProgram {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn name(&self) -> &'static str {
        self.semantics.name
    }
}

/// Canonical executable roots trusted by the coordinator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedExecutables {
    roots: Vec<PathBuf>,
    #[cfg(test)]
    test_programs: Vec<(PathBuf, &'static ProgramSemantics)>,
}

impl TrustedExecutables {
    /// Trusts only standard system-owned locations. User-writable directories
    /// such as `/tmp`, the working tree and `$HOME` are never implicit roots.
    pub fn system() -> DomainResult<Self> {
        let roots = ["/usr/bin", "/usr/local/bin", "/usr/sbin", "/usr/local/sbin"]
            .into_iter()
            .filter(|root| Path::new(root).is_dir())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        Self::new(roots)
    }

    pub fn new<I, S>(roots: I) -> DomainResult<Self>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut canonical_roots = Vec::new();
        for raw in roots {
            let raw = raw.into();
            let path = Path::new(&raw);
            if raw.is_empty()
                || raw.contains('\0')
                || !path.is_absolute()
                || path.components().any(|part| part == Component::ParentDir)
            {
                return Err(DomainError::invalid_value("trusted executable root"));
            }
            let canonical = std::fs::canonicalize(path)
                .map_err(|_| DomainError::invalid_value("trusted executable root"))?;
            if !canonical.is_dir() {
                return Err(DomainError::invalid_value("trusted executable root"));
            }
            if !canonical_roots.contains(&canonical) {
                canonical_roots.push(canonical);
            }
        }
        Ok(Self {
            roots: canonical_roots,
            #[cfg(test)]
            test_programs: Vec::new(),
        })
    }

    #[cfg(test)]
    pub(crate) fn for_tests(programs: &[&str]) -> DomainResult<(Self, tempfile::TempDir)> {
        let directory = tempfile::tempdir().map_err(|_| DomainError::invalid_value("test root"))?;
        for name in programs {
            let path = directory.path().join(name);
            std::fs::write(&path, b"#!/bin/sh\nexit 0\n")
                .map_err(|_| DomainError::invalid_value("test program"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                    .map_err(|_| DomainError::invalid_value("test program"))?;
            }
        }
        let mut trust = Self::new([directory.path().display().to_string()])?;
        for name in programs {
            let semantics = semantics_by_name(name)
                .or_else(|| match *name {
                    "true" => semantics_by_name("cat"),
                    "cc" => semantics_by_name("cargo"),
                    _ => None,
                })
                .ok_or_else(|| DomainError::invalid_value("test program semantics"))?;
            trust
                .test_programs
                .push((directory.path().join(name), semantics));
        }
        Ok((trust, directory))
    }

    pub fn roots(&self) -> impl Iterator<Item = &Path> {
        self.roots.iter().map(PathBuf::as_path)
    }

    /// Resolves and authenticates `argv[0]`. Relative paths, parent traversal,
    /// symlinks in any component, non-files and non-executables fail closed.
    pub fn resolve(&self, raw: &str) -> Option<ResolvedProgram> {
        let path = Path::new(raw);
        if raw.is_empty()
            || raw.contains('\0')
            || !path.is_absolute()
            || path.components().any(|part| part == Component::ParentDir)
            || path_contains_symlink(path)?
        {
            return None;
        }
        let metadata = std::fs::metadata(path).ok()?;
        if !metadata.is_file() || !is_executable(&metadata) {
            return None;
        }
        let canonical = std::fs::canonicalize(path).ok()?;
        if !self.roots.iter().any(|root| canonical.starts_with(root)) {
            return None;
        }
        let semantics = PROGRAM_SEMANTICS
            .iter()
            .find(|semantics| {
                semantics
                    .trusted_paths
                    .iter()
                    .any(|trusted| Path::new(trusted) == canonical)
            })
            .or({
                #[cfg(test)]
                {
                    self.test_programs
                        .iter()
                        .find(|(path, _)| path == &canonical)
                        .map(|(_, semantics)| *semantics)
                }
                #[cfg(not(test))]
                {
                    None
                }
            })?;
        Some(ResolvedProgram {
            path: canonical,
            semantics,
        })
    }
}

fn path_contains_symlink(path: &Path) -> Option<bool> {
    let mut current = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => current.push(prefix.as_os_str()),
            Component::RootDir => current.push(Path::new("/")),
            Component::CurDir => {}
            Component::ParentDir => return Some(true),
            Component::Normal(name) => {
                current.push(name);
                let metadata = std::fs::symlink_metadata(&current).ok()?;
                if metadata.file_type().is_symlink() {
                    return Some(true);
                }
            }
        }
    }
    Some(false)
}

#[cfg(unix)]
fn is_executable(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_metadata: &std::fs::Metadata) -> bool {
    false
}

#[cfg(test)]
pub(crate) fn semantics_by_name(name: &str) -> Option<&'static ProgramSemantics> {
    PROGRAM_SEMANTICS
        .iter()
        .find(|semantics| semantics.name == name)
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
        .any(|candidate| DESTRUCTIVE_VERBS.contains(&candidate))
}

pub(crate) fn has_option_prefix(args: &[String], prefixes: &[&str]) -> bool {
    args.iter()
        .take_while(|argument| argument.as_str() != "--")
        .any(|argument| prefixes.iter().any(|prefix| argument.starts_with(prefix)))
}

pub(crate) fn option_payloads<'a>(args: &'a [String], option: &str) -> Vec<Option<&'a str>> {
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

fn arguments_are_recognized(args: &[String], semantics: &ProgramSemantics) -> bool {
    let mut options = true;
    let mut positionals = 0_u8;
    let mut index = 0;
    while index < args.len() {
        let argument = &args[index];
        if options && argument == "--" {
            options = false;
            index += 1;
            continue;
        }
        if options && argument.starts_with('-') {
            let (name, attached) = argument
                .split_once('=')
                .map_or((argument.as_str(), None), |(name, value)| {
                    (name, Some(value))
                });
            let Some(spec) = semantics.options.iter().find(|spec| spec.name == name) else {
                return false;
            };
            match spec.arity {
                OptionArity::Flag if attached.is_none() => {}
                OptionArity::Value if attached.is_some() => {}
                OptionArity::Value => {
                    index += 1;
                    if index >= args.len() {
                        return false;
                    }
                }
                OptionArity::Flag => return false,
            }
        } else {
            // A bare `key=value` operand (e.g. `dd of=/outside`) is not a plain
            // positional path: the value can hide a target the option table
            // does not describe. Treat it as unrecognized so the caller fails
            // closed instead of positively classifying the command.
            if argument
                .split_once('=')
                .is_some_and(|(key, _)| !key.starts_with('-') && !key.is_empty())
            {
                return false;
            }
            positionals = positionals.saturating_add(1);
            if positionals > semantics.max_positionals {
                return false;
            }
        }
        index += 1;
    }
    true
}

pub(crate) fn argv_has_forbidden_rule_semantics(
    argv: &[String],
    trust: &TrustedExecutables,
) -> bool {
    let Some(program) = argv.first().and_then(|argv0| trust.resolve(argv0)) else {
        return true;
    };
    let semantics = program.semantics;
    if !semantics.read || semantics.destructive || semantics.executable {
        return true;
    }
    let args = &argv[1..];
    semantics
        .executable_subcommands
        .iter()
        .any(|subcommand| args.iter().any(|arg| arg.as_str() == *subcommand))
        || argv.iter().any(|token| token_is_destructive(token))
        || has_option_prefix(args, semantics.destructive_options)
        || semantics
            .executable_options
            .iter()
            .any(|option| !option_payloads(args, option).is_empty())
        || !arguments_are_recognized(args, semantics)
}

/// Derives the action family from an authenticated executable and argv.
pub fn derive_action_kind(
    argv: &[String],
    declared: ActionKind,
    trust: &TrustedExecutables,
) -> ActionKind {
    if declared.is_always_gated() {
        return declared;
    }
    let Some(program) = argv.first().and_then(|argv0| trust.resolve(argv0)) else {
        return ActionKind::Exec;
    };
    let verbs = argv.iter().skip(1).map(String::as_str).collect::<Vec<_>>();
    match program.semantics.name {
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
        _ => ActionKind::Exec,
    }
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

#[derive(Debug)]
enum ShellInvocation<'a> {
    None,
    Inline(&'a str),
    Ambiguous,
}

const SHELL_OPERAND_OPTIONS: &[char] = &['O', 'o'];
const SHELL_LONG_OPERAND_OPTIONS: &[&str] = &["--rcfile", "--init-file"];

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

/// Derives risk from an authenticated argv, with the declared class as a floor.
pub fn derive_risk(argv: &[String], declared: RiskClass, trust: &TrustedExecutables) -> RiskClass {
    let Some(program) = argv.first().and_then(|argv0| trust.resolve(argv0)) else {
        return declared.max(RiskClass::Execute);
    };
    let semantics = program.semantics;
    let mut derived = if semantics.destructive {
        RiskClass::Destructive
    } else if semantics.executable {
        RiskClass::Execute
    } else if semantics.network {
        RiskClass::Network
    } else if semantics.read {
        RiskClass::Read
    } else {
        RiskClass::Execute
    };

    for token in argv.iter().skip(1) {
        if token_is_destructive(token) {
            return declared.max(RiskClass::Destructive);
        }
        let bare = token.trim_start_matches('-');
        if NETWORK_TOKENS.contains(&bare) && derived < RiskClass::Network {
            derived = RiskClass::Network;
        }
    }
    let args = &argv[1..];
    if semantics
        .executable_subcommands
        .iter()
        .any(|subcommand| args.iter().any(|arg| arg.as_str() == *subcommand))
    {
        derived = derived.max(RiskClass::Execute);
    }
    if has_option_prefix(args, semantics.destructive_options) {
        return declared.max(RiskClass::Destructive);
    }
    for option in semantics.executable_options {
        for payload in option_payloads(args, option) {
            let payload_risk = payload.map_or(RiskClass::Execute, executable_payload_risk);
            derived = derived.max(RiskClass::Execute).max(payload_risk);
        }
    }
    if semantics.read && !arguments_are_recognized(args, semantics) {
        derived = derived.max(RiskClass::Execute);
    }

    let shell_args = if SHELL_NAMES.contains(&semantics.name) {
        Some(args)
    } else if semantics.name == "busybox"
        && args.first().is_some_and(|subcommand| {
            semantics
                .executable_subcommands
                .contains(&subcommand.as_str())
        })
    {
        Some(&args[1..])
    } else {
        None
    };
    if let Some(shell_args) = shell_args {
        match shell_command(shell_args) {
            ShellInvocation::Inline(script) => derived = derived.max(script_risk(script)),
            ShellInvocation::Ambiguous => derived = derived.max(RiskClass::Destructive),
            ShellInvocation::None => {}
        }
    }
    for (index, token) in argv.iter().enumerate().skip(1) {
        if Path::new(token).is_absolute()
            && trust
                .resolve(token)
                .is_some_and(|program| SHELL_NAMES.contains(&program.semantics.name))
        {
            match shell_command(&argv[index + 1..]) {
                ShellInvocation::Inline(script) => derived = derived.max(script_risk(script)),
                ShellInvocation::Ambiguous => derived = derived.max(RiskClass::Destructive),
                ShellInvocation::None => {}
            }
        }
    }
    derived.max(declared)
}

#[cfg(test)]
mod tests;
