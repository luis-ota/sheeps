//! Official install commands, per package manager.
//!
//! Each recipe is a fixed argv with no shell, no pipes and no downloaded
//! script. Anything not listed here is a manual step: sheeps shows the official
//! guide and runs nothing. Privileged commands start with `sudo`, so the owner
//! types the password in the terminal; sheeps never supplies it.

/// Package managers sheeps can recognize on PATH.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Manager {
    Pacman,
    AptGet,
    Dnf,
    Brew,
}

/// The first recognized package manager on PATH, in a fixed order.
pub fn detect_manager() -> Option<Manager> {
    [
        (Manager::Pacman, "pacman"),
        (Manager::AptGet, "apt-get"),
        (Manager::Dnf, "dnf"),
        (Manager::Brew, "brew"),
    ]
    .into_iter()
    .find(|(_, program)| on_path(program))
    .map(|(manager, _)| manager)
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

/// The official argv for `id` on `manager`, when one exists.
pub fn recipe(id: &str, manager: Manager) -> Option<&'static [&'static str]> {
    match (id, manager) {
        ("github", Manager::Pacman) => Some(&["sudo", "pacman", "-S", "--needed", "github-cli"]),
        ("github", Manager::Dnf) => Some(&["sudo", "dnf", "install", "gh"]),
        ("github", Manager::Brew) => Some(&["brew", "install", "gh"]),
        ("rclone", Manager::Pacman) => Some(&["sudo", "pacman", "-S", "--needed", "rclone"]),
        ("rclone", Manager::AptGet) => Some(&["sudo", "apt-get", "install", "rclone"]),
        ("rclone", Manager::Dnf) => Some(&["sudo", "dnf", "install", "rclone"]),
        ("rclone", Manager::Brew) => Some(&["brew", "install", "rclone"]),
        ("stripe", Manager::Brew) => Some(&["brew", "install", "stripe/stripe-cli/stripe"]),
        ("gcloud", Manager::Brew) => Some(&["brew", "install", "--cask", "gcloud-cli"]),
        _ => None,
    }
}
