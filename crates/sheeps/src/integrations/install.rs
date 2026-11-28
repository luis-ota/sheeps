//! Official install commands, per package manager.
//!
//! Each recipe is a fixed argument list, with no shell, no pipe and no
//! downloaded script. The package manager and `sudo` must both be trusted
//! executables; without them there is no command and the owner gets the
//! manual guide. Privileged commands run `sudo <manager>`, so the owner types
//! the password in the terminal; sheeps never supplies it.
//!
//! Known limit: `sudo` runs the manager by its validated absolute path. The
//! path is root-owned on every system that ships these managers, and sudo's own
//! checks still apply.

use super::process::{ExternalCommand, Trusted, find_on_path, root_owned_chain, trusted_or_none};

/// Package managers sheeps can recognize.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Pacman,
    AptGet,
    Dnf,
    Brew,
}

/// A recognized package manager and its trusted executable.
#[derive(Clone, Debug)]
pub struct Manager {
    pub kind: Kind,
    pub binary: Trusted,
}

/// What the install commands need, detected once per probe.
#[derive(Clone, Debug, Default)]
pub struct Tools {
    pub manager: Option<Manager>,
    pub sudo: Option<Trusted>,
}

impl Tools {
    /// Detects the package manager and `sudo` on the sanitized PATH.
    pub fn detect() -> Self {
        Self {
            manager: detect_manager(),
            sudo: trusted_or_none(find_on_path("sudo")),
        }
    }
}

/// The first recognized package manager, in a fixed order.
pub fn detect_manager() -> Option<Manager> {
    [
        (Kind::Pacman, "pacman"),
        (Kind::AptGet, "apt-get"),
        (Kind::Dnf, "dnf"),
        (Kind::Brew, "brew"),
    ]
    .into_iter()
    .find_map(|(kind, name)| {
        trusted_or_none(find_on_path(name)).map(|binary| Manager { kind, binary })
    })
}

/// Official recipe for `id` on `kind`: whether it needs `sudo`, and its arguments.
fn recipe(id: &str, kind: Kind) -> Option<(bool, &'static [&'static str])> {
    match (id, kind) {
        ("github", Kind::Pacman) => Some((true, &["-S", "--needed", "github-cli"])),
        ("github", Kind::Dnf) => Some((true, &["install", "gh"])),
        ("github", Kind::Brew) => Some((false, &["install", "gh"])),
        ("rclone", Kind::Pacman) => Some((true, &["-S", "--needed", "rclone"])),
        ("rclone", Kind::AptGet) => Some((true, &["install", "rclone"])),
        ("rclone", Kind::Dnf) => Some((true, &["install", "rclone"])),
        ("rclone", Kind::Brew) => Some((false, &["install", "rclone"])),
        ("stripe", Kind::Brew) => Some((false, &["install", "stripe/stripe-cli/stripe"])),
        ("gcloud", Kind::Brew) => Some((false, &["install", "--cask", "gcloud-cli"])),
        _ => None,
    }
}

/// The install command for `id`, built only from trusted executables.
/// `None` when there is no recipe, no manager, or no trusted `sudo` for a
/// privileged recipe.
pub fn install_command(id: &str, tools: &Tools) -> Option<ExternalCommand> {
    let manager = tools.manager.as_ref()?;
    let (privileged, args) = recipe(id, manager.kind)?;
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    if privileged {
        let sudo = tools.sudo.clone()?;
        // `sudo` will run the manager by its path, so that path and every
        // ancestor must be root-owned. A manager under the owner's home
        // (for example ~/.local/bin/pacman) is refused.
        if !root_owned_chain(manager.binary.path()) || !root_owned_chain(sudo.path()) {
            return None;
        }
        let mut sudo_args = vec![manager.binary.path().display().to_string()];
        sudo_args.extend(args);
        Some(ExternalCommand::new(sudo, sudo_args))
    } else {
        Some(ExternalCommand::new(manager.binary.clone(), args))
    }
}
