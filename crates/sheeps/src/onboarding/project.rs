//! Read-only project inspection used by the onboarding conversation.
//!
//! Only root manifests, lockfiles, test/release configuration and file metadata
//! are read. Nothing is executed except two local `git` read commands, with a
//! clean environment, prompts disabled and no network access.

use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sheeps_core::project::{CheckCommand, GitState, ProjectFacts, ProjectKind};

const MAX_FILE_BYTES: u64 = 256 * 1024;
const MAX_SOURCE_FILES: usize = 64;

/// Collects the real project facts for one canonical directory.
pub(crate) fn scan(path: &Path) -> Result<ProjectFacts, String> {
    let entries = fs::read_dir(path)
        .map_err(|error| format!("could not inspect {}: {error}", path.display()))?
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect::<BTreeSet<_>>();
    let mut facts = ProjectFacts::plain(
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("sheeps"),
    );
    facts.git = git_state(path);

    detect_manifests(path, &entries, &mut facts);
    detect_tests(path, &entries, &mut facts);
    detect_release(path, &entries, &mut facts);
    Ok(facts)
}

fn detect_manifests(path: &Path, entries: &BTreeSet<String>, facts: &mut ProjectFacts) {
    let manifests = [
        ("Cargo.toml", ProjectKind::Rust),
        ("package.json", ProjectKind::Node),
        ("pyproject.toml", ProjectKind::Python),
        ("go.mod", ProjectKind::Go),
        ("Gemfile", ProjectKind::Ruby),
        ("composer.json", ProjectKind::Php),
        ("mix.exs", ProjectKind::Elixir),
        ("pom.xml", ProjectKind::Java),
        ("build.gradle", ProjectKind::Java),
        ("build.gradle.kts", ProjectKind::Java),
    ];
    let mut kinds = BTreeSet::new();
    for (name, kind) in manifests {
        if entries.contains(name) {
            facts.manifests.push(name.to_owned());
            kinds.insert(kind);
        }
    }
    if entries.iter().any(|name| name.ends_with(".csproj")) {
        facts.manifests.push("*.csproj".to_owned());
        kinds.insert(ProjectKind::DotNet);
    }
    facts.kind = match kinds.len() {
        0 => ProjectKind::Plain,
        1 => kinds.into_iter().next().expect("one kind"),
        _ => ProjectKind::Mixed,
    };

    match facts.kind {
        ProjectKind::Rust => facts.check = rust_check(path, entries),
        ProjectKind::Node => facts.check = node_check(path, entries),
        ProjectKind::Python => facts.check = python_check(path, entries),
        ProjectKind::Go => facts.check = Some(CheckCommand::new("go", &["test", "./..."])),
        ProjectKind::Ruby => facts.check = ruby_check(path, entries),
        ProjectKind::Php => facts.check = php_check(path, entries),
        ProjectKind::Elixir => {
            if entries.contains("test") {
                facts.check = Some(CheckCommand::new("mix", &["test"]));
            }
        }
        ProjectKind::Java => facts.check = java_check(path, entries),
        ProjectKind::DotNet => facts.check = Some(CheckCommand::new("dotnet", &["test"])),
        ProjectKind::Mixed | ProjectKind::Plain => {}
    }
}

fn rust_check(path: &Path, entries: &BTreeSet<String>) -> Option<CheckCommand> {
    if entries.contains("tests") || contains_source_marker(path, "src", "#[test]") {
        Some(CheckCommand::new("cargo", &["test"]))
    } else {
        Some(CheckCommand::new("cargo", &["check"]))
    }
}

fn node_check(path: &Path, entries: &BTreeSet<String>) -> Option<CheckCommand> {
    let package = read_json(path.join("package.json"))?;
    let scripts = package
        .get("scripts")
        .and_then(serde_json::Value::as_object)?;
    let script = ["check", "test"].into_iter().find(|name| {
        scripts
            .get(*name)
            .and_then(serde_json::Value::as_str)
            .is_some()
    })?;
    let manager = if entries.contains("bun.lock") || entries.contains("bun.lockb") {
        "bun"
    } else if entries.contains("pnpm-lock.yaml") {
        "pnpm"
    } else if entries.contains("yarn.lock") {
        "yarn"
    } else {
        "npm"
    };
    Some(CheckCommand::new(manager, &["run", script]))
}

fn python_check(path: &Path, entries: &BTreeSet<String>) -> Option<CheckCommand> {
    let pyproject = read_text(path.join("pyproject.toml"));
    let pytest = entries.contains("pytest.ini")
        || pyproject
            .as_deref()
            .is_some_and(|text| text.contains("[tool.pytest"));
    if pytest || entries.contains("tests") || entries.contains("test") {
        let program = if entries.contains("uv.lock") {
            "uv"
        } else {
            "python"
        };
        let args: &[&str] = if program == "uv" {
            &["run", "pytest"]
        } else {
            &["-m", "pytest"]
        };
        return Some(CheckCommand::new(program, args));
    }
    None
}

fn ruby_check(path: &Path, entries: &BTreeSet<String>) -> Option<CheckCommand> {
    if entries.contains("spec") {
        Some(CheckCommand::new("bundle", &["exec", "rspec"]))
    } else if entries.contains("test") {
        if entries.contains("bin") && path.join("bin/rails").is_file() {
            Some(CheckCommand::new("bundle", &["exec", "rails", "test"]))
        } else {
            Some(CheckCommand::new("bundle", &["exec", "rake", "test"]))
        }
    } else {
        None
    }
}

fn php_check(path: &Path, entries: &BTreeSet<String>) -> Option<CheckCommand> {
    if entries.contains("phpunit.xml") || entries.contains("phpunit.xml.dist") {
        Some(CheckCommand::new("vendor/bin/phpunit", &[]))
    } else {
        let composer = read_json(path.join("composer.json"))?;
        composer
            .get("scripts")
            .and_then(serde_json::Value::as_object)
            .and_then(|scripts| scripts.get("test"))
            .and_then(serde_json::Value::as_str)
            .map(|_| CheckCommand::new("composer", &["test"]))
    }
}

fn java_check(path: &Path, entries: &BTreeSet<String>) -> Option<CheckCommand> {
    if path.join("mvnw").is_file() {
        Some(CheckCommand::new("./mvnw", &["test"]))
    } else if entries.contains("pom.xml") {
        Some(CheckCommand::new("mvn", &["test"]))
    } else if path.join("gradlew").is_file() {
        Some(CheckCommand::new("./gradlew", &["test"]))
    } else if entries.contains("build.gradle") || entries.contains("build.gradle.kts") {
        Some(CheckCommand::new("gradle", &["test"]))
    } else {
        None
    }
}

fn detect_tests(_path: &Path, entries: &BTreeSet<String>, facts: &mut ProjectFacts) {
    facts.has_tests = facts.check.is_some()
        || ["tests", "test", "spec", "__tests__"]
            .iter()
            .any(|name| entries.contains(*name))
        || ["pytest.ini", "phpunit.xml", "phpunit.xml.dist"]
            .iter()
            .any(|name| entries.contains(*name));
}

fn detect_release(path: &Path, entries: &BTreeSet<String>, facts: &mut ProjectFacts) {
    facts.release_configured = entries.contains(".github")
        && fs::read_dir(path.join(".github/workflows"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .any(|name| {
                let name = name.to_lowercase();
                name == "release.yml" || name == "release.yaml"
            });
    if !facts.release_configured {
        facts.release_configured = read_json(path.join("package.json"))
            .and_then(|value| {
                value
                    .get("scripts")
                    .and_then(serde_json::Value::as_object)
                    .map(|scripts| scripts.contains_key("release"))
            })
            .unwrap_or(false);
    }
}

fn contains_source_marker(root: &Path, relative: &str, marker: &str) -> bool {
    let mut stack = vec![root.join(relative)];
    let mut seen = 0usize;
    while let Some(path) = stack.pop() {
        let Ok(entries) = fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > MAX_SOURCE_FILES {
                return false;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                stack.push(entry.path());
            } else if kind.is_file()
                && entry.path().extension().and_then(|value| value.to_str()) == Some("rs")
                && read_text(entry.path()).is_some_and(|contents| contents.contains(marker))
            {
                return true;
            }
        }
    }
    false
}

fn read_text(path: PathBuf) -> Option<String> {
    let metadata = fs::metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let mut contents = String::new();
    file.take(MAX_FILE_BYTES)
        .read_to_string(&mut contents)
        .ok()?;
    Some(contents)
}

fn read_json(path: PathBuf) -> Option<serde_json::Value> {
    serde_json::from_str(&read_text(path)?).ok()
}

/// A git command with system config, hooks and prompts disabled. Only working
/// tree status is read; no command can contact a remote.
fn git_command(path: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-c")
        .arg("core.fsmonitor=false")
        .arg("-c")
        .arg("core.pager=cat")
        .arg("-C")
        .arg(path)
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

/// Local Git state of the pasture. A missing `git` or non-repository is `None`.
pub(crate) fn git_state(path: &Path) -> Option<GitState> {
    let inside = git_command(path)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .ok()?;
    if !inside.status.success() || String::from_utf8_lossy(&inside.stdout).trim() != "true" {
        return None;
    }
    let status = git_command(path)
        .args(["status", "--porcelain"])
        .output()
        .ok()?;
    if !status.status.success() {
        return None;
    }
    Some(
        if status.stdout.iter().any(|byte| !byte.is_ascii_whitespace()) {
            GitState::Dirty
        } else {
            GitState::Clean
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "sheeps-project-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn node_project_uses_its_real_lockfile_and_script() {
        let path = root("node");
        fs::write(
            path.join("package.json"),
            r#"{"name":"demo","scripts":{"test":"vitest run"}}"#,
        )
        .unwrap();
        fs::write(path.join("bun.lock"), "").unwrap();
        let facts = scan(&path).unwrap();
        assert_eq!(facts.kind, ProjectKind::Node);
        assert_eq!(facts.check.unwrap().display, "bun run test");
        let _ = fs::remove_dir_all(path);
    }

    #[test]
    fn rust_project_prefers_real_tests_over_a_generic_check() {
        let path = root("rust");
        fs::write(path.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        fs::create_dir_all(path.join("tests")).unwrap();
        let facts = scan(&path).unwrap();
        assert_eq!(facts.check.unwrap().display, "cargo test");
        assert!(facts.has_tests);
        let _ = fs::remove_dir_all(path);
    }

    #[test]
    fn release_workflow_is_observed_without_running_it() {
        let path = root("release");
        fs::create_dir_all(path.join(".github/workflows")).unwrap();
        fs::write(
            path.join(".github/workflows/release.yml"),
            "name: release\n",
        )
        .unwrap();
        assert!(scan(&path).unwrap().release_configured);
        let _ = fs::remove_dir_all(path);
    }

    #[test]
    fn scan_does_not_write_project_files() {
        let path = root("readonly");
        fs::write(
            path.join("package.json"),
            r#"{"scripts":{"test":"echo test"}}"#,
        )
        .unwrap();
        let before = fs::read_dir(&path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        let _ = scan(&path).unwrap();
        let after = fs::read_dir(&path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        assert_eq!(before, after);
        let _ = fs::remove_dir_all(path);
    }

    #[test]
    fn plain_directory_has_no_invented_check() {
        let path = root("plain");
        let facts = scan(&path).unwrap();
        assert_eq!(facts.kind, ProjectKind::Plain);
        assert!(facts.check.is_none());
        assert!(!facts.has_tests);
        let _ = fs::remove_dir_all(path);
    }
}
