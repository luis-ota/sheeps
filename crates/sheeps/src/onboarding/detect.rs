//! Local, read-only engine detection.
//!
//! The scan never opens a network connection. It only looks at executable
//! bits on `PATH`, credential files that belong to the engine, file mtimes
//! under engine state directories and, when explicitly enabled, command
//! names in the shell history. Prompt text and arguments are never stored.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sheeps_core::Timestamp;
use sheeps_core::onboarding::{
    DetectionReport, EngineEvidence, LoginCheck, SUPPORTED_ENGINES, assess,
};

const MAX_WALK_ENTRIES: usize = 5_000;
const MAX_HISTORY_LINES: usize = 20_000;
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_millis(400);

/// Local process environment, injectable in tests.
#[derive(Debug, Clone)]
pub(crate) struct LocalEnvironment {
    pub home: Option<PathBuf>,
    pub cwd: PathBuf,
    pub path_dirs: Vec<PathBuf>,
    pub variables: BTreeMap<String, String>,
    /// Credential variable names only; values are never retained.
    pub credentials: BTreeSet<String>,
    pub hostname: String,
}

impl LocalEnvironment {
    /// Reads only the allowlisted process variables onboarding needs. Credential
    /// variables are reduced to a presence boolean by detection and never
    /// copied into evidence, drafts or output.
    pub fn current() -> Self {
        let mut variables = BTreeMap::new();
        let mut credentials = BTreeSet::new();
        for key in [
            "PATH",
            "HOME",
            "USERPROFILE",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "SHEEPS_CONFIG_DIR",
            "SHEEPS_ENGINE",
            "SHEEPS_ENGINE_DEFAULT",
            "HOSTNAME",
            "COMPUTERNAME",
            "OPENCODE_CONFIG",
            "OPENCODE_API_KEY",
            "CODEX_HOME",
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "ANTHROPIC_API_KEY",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CONFIG_DIR",
            "ANTHROPIC_MODEL",
            "ANTHROPIC_DEFAULT_MODEL",
            "GEMINI_API_KEY",
            "GOOGLE_API_KEY",
            "GEMINI_CLI_HOME",
            "GEMINI_MODEL",
            "AIDER_MODEL",
        ] {
            let Ok(value) = std::env::var(key) else {
                continue;
            };
            if value.trim().is_empty() {
                continue;
            }
            if matches!(
                key,
                "OPENCODE_API_KEY"
                    | "OPENAI_API_KEY"
                    | "CODEX_API_KEY"
                    | "ANTHROPIC_API_KEY"
                    | "CLAUDE_CODE_OAUTH_TOKEN"
                    | "GEMINI_API_KEY"
                    | "GOOGLE_API_KEY"
            ) {
                credentials.insert(key.to_owned());
            } else {
                variables.insert(key.to_owned(), value);
            }
        }
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let path_dirs = variables
            .get("PATH")
            .map(|value| std::env::split_paths(value).collect())
            .unwrap_or_default();
        let home = variables
            .get("HOME")
            .or_else(|| variables.get("USERPROFILE"))
            .map(PathBuf::from);
        let hostname = variables
            .get("HOSTNAME")
            .or_else(|| variables.get("COMPUTERNAME"))
            .cloned()
            .unwrap_or_else(|| "unknown".to_owned());
        Self {
            home,
            cwd,
            path_dirs,
            variables,
            credentials,
            hostname,
        }
    }

    /// Environment variable, when present and non-empty.
    pub fn var(&self, key: &str) -> Option<&str> {
        self.variables
            .get(key)
            .map(String::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }

    /// `$XDG_DATA_HOME` or `~/.local/share` on Unix.
    pub fn data_root(&self) -> Option<PathBuf> {
        self.var("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| self.home.as_ref().map(|home| home.join(".local/share")))
    }

    /// Directory that holds `config.toml`.
    pub fn config_dir(&self) -> Option<PathBuf> {
        self.var("SHEEPS_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(crate::paths::config_dir)
    }
}

/// Runs the full local scan and scores the result.
pub(crate) fn detect(env: &LocalEnvironment, scan_history: bool) -> DetectionReport {
    let started = Instant::now();
    let now_system = SystemTime::now();
    let now = timestamp(now_system);
    let declared = env
        .var("SHEEPS_ENGINE_DEFAULT")
        .map(|value| value.to_lowercase());

    let mut evidence = Vec::with_capacity(SUPPORTED_ENGINES.len());
    for spec in SUPPORTED_ENGINES {
        let binary = find_binary(env, spec.binary);
        let installed = binary.is_some();
        let authenticated = installed && is_authenticated(spec.id, env);
        // Manual-login engines are listed as installed with an unchecked login.
        // They are never executed here: no version probe and no login probe.
        let login_unchecked = installed && spec.login_check == LoginCheck::Manual;
        // An unauthenticated binary is listed but never executed.
        let version = if authenticated {
            binary.as_deref().and_then(probe_version)
        } else {
            None
        };
        let sessions = if installed {
            session_stats(spec.id, env, now)
        } else {
            SessionStats::default()
        };
        evidence.push(EngineEvidence {
            id: spec.id.to_owned(),
            installed,
            version,
            authenticated,
            login_unchecked,
            sessions_7d: sessions.sessions_7d,
            sessions_30d: sessions.sessions_30d,
            last_session: sessions.last.map(timestamp),
            declared_default: declared.as_deref().is_some_and(|value| value == spec.id),
            shell_mentions_30d: if scan_history {
                Some(history_mentions(env, spec.binary))
            } else {
                None
            },
        });
    }

    let elapsed_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    assess(&evidence, now, elapsed_ms)
}

fn timestamp(value: SystemTime) -> Timestamp {
    let millis = value
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
        .min(u128::from(u64::MAX)) as u64;
    Timestamp::from_millis(millis)
}

pub(crate) fn find_binary(env: &LocalEnvironment, binary: &str) -> Option<PathBuf> {
    for dir in &env.path_dirs {
        if !is_trusted_dir(dir) {
            continue;
        }
        let candidate = dir.join(binary);
        if is_trusted_executable(&candidate) {
            return Some(candidate);
        }
        #[cfg(windows)]
        for extension in ["exe", "cmd", "bat"] {
            let candidate = dir.join(format!("{binary}.{extension}"));
            if is_trusted_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// `PATH` entries must be absolute, resolve to a real directory, not be
/// writable by group or others and be owned by this user or root. A relative or
/// empty entry is ignored. A symlinked entry is checked after resolution.
fn is_trusted_dir(dir: &Path) -> bool {
    if !dir.is_absolute() {
        return false;
    }
    let Ok(resolved) = fs::canonicalize(dir) else {
        return false;
    };
    let Ok(metadata) = fs::metadata(&resolved) else {
        return false;
    };
    if !metadata.is_dir() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.mode() & 0o022 != 0 {
            return false;
        }
        if !owned_by_this_user(metadata.uid()) {
            return false;
        }
    }
    true
}

/// A candidate binary must resolve (a package-manager symlink is normal) to an
/// absolute regular file that is executable, not writable by group or others
/// and owned by this user or root. The `PATH` directory itself was already
/// checked, so only this user or root can place the link.
fn is_trusted_executable(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    let Ok(resolved) = fs::canonicalize(path) else {
        return false;
    };
    let Ok(metadata) = fs::metadata(&resolved) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let mode = metadata.mode();
        if mode & 0o111 == 0 || mode & 0o022 != 0 {
            return false;
        }
        if !owned_by_this_user(metadata.uid()) {
            return false;
        }
    }
    true
}

#[cfg(target_os = "linux")]
fn owned_by_this_user(uid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;

    uid == 0
        || fs::metadata("/proc/self")
            .map(|metadata| metadata.uid() == uid)
            .unwrap_or(false)
}

#[cfg(all(unix, not(target_os = "linux")))]
fn owned_by_this_user(_uid: u32) -> bool {
    true
}

/// Runs `--version` with a hard deadline. The probe never reads prompts.
fn probe_version(binary: &Path) -> Option<String> {
    let mut child = Command::new(binary)
        .arg("--version")
        .env_clear()
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + VERSION_PROBE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let line = stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let line = line.chars().take(80).collect::<String>();
    Some(line)
}

fn is_authenticated(id: &str, env: &LocalEnvironment) -> bool {
    match id {
        "opencode" => {
            env.credentials.contains("OPENCODE_API_KEY")
                || env.data_root().is_some_and(|root| {
                    json_credential(&root.join("opencode/auth.json"), |value| {
                        value.as_object().is_some_and(|object| !object.is_empty())
                    })
                })
        }
        "codex" => {
            env.credentials.contains("OPENAI_API_KEY")
                || env.credentials.contains("CODEX_API_KEY")
                || env.home.as_ref().is_some_and(|home| {
                    json_credential(&home.join(".codex/auth.json"), codex_has_credential)
                })
        }
        "claude" => {
            env.credentials.contains("ANTHROPIC_API_KEY")
                || env.credentials.contains("CLAUDE_CODE_OAUTH_TOKEN")
                || env.home.as_ref().is_some_and(|home| {
                    json_credential(
                        &home.join(".claude/.credentials.json"),
                        claude_has_credential,
                    )
                })
        }
        "gemini" => {
            env.credentials.contains("GEMINI_API_KEY")
                || env.credentials.contains("GOOGLE_API_KEY")
                || env.home.as_ref().is_some_and(|home| {
                    json_credential(&home.join(".gemini/oauth_creds.json"), |value| {
                        has_nonempty_string(value, "access_token")
                            || has_nonempty_string(value, "refresh_token")
                    })
                })
        }
        "aider" => {
            env.credentials.contains("OPENAI_API_KEY")
                || env.credentials.contains("ANTHROPIC_API_KEY")
                || env.credentials.contains("GEMINI_API_KEY")
                || env
                    .home
                    .as_ref()
                    .is_some_and(|home| aider_config_has_key(&home.join(".aider.conf.yml")))
        }
        // No safe local credential probe is known for agy, so its login stays
        // unchecked (`LoginCheck::Manual`) and it is not reported as signed out.
        "agy" => false,
        _ => false,
    }
}

fn json_credential(path: &Path, predicate: impl Fn(&serde_json::Value) -> bool) -> bool {
    let Ok(data) = read_limited(path, 64 * 1024) else {
        return false;
    };
    if data.is_empty() {
        return false;
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&data) else {
        return false;
    };
    predicate(&value)
}

fn read_limited(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "credential file is too large",
        ));
    }
    let mut data = Vec::new();
    fs::File::open(path)?.take(limit).read_to_end(&mut data)?;
    Ok(data)
}

fn codex_has_credential(value: &serde_json::Value) -> bool {
    if value
        .get("OPENAI_API_KEY")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|key| !key.trim().is_empty())
    {
        return true;
    }
    value
        .get("tokens")
        .and_then(serde_json::Value::as_object)
        .is_some_and(|tokens| {
            tokens
                .values()
                .any(|token| token.as_str().is_some_and(|text| !text.trim().is_empty()))
        })
}

fn claude_has_credential(value: &serde_json::Value) -> bool {
    has_nonempty_string(value, "accessToken")
        || value
            .get("claudeAiOauth")
            .is_some_and(|oauth| has_nonempty_string(oauth, "accessToken"))
}

fn has_nonempty_string(value: &serde_json::Value, key: &str) -> bool {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .is_some_and(|text| !text.trim().is_empty())
}

fn aider_config_has_key(path: &Path) -> bool {
    let Ok(data) = read_limited(path, 64 * 1024) else {
        return false;
    };
    let Ok(contents) = String::from_utf8(data) else {
        return false;
    };
    contents.lines().any(|line| {
        let line = line.trim();
        let Some((name, value)) = line.split_once(':') else {
            return false;
        };
        let name = name.trim().to_lowercase();
        (name.contains("api-key") || name == "api_key") && !value.trim().is_empty()
    })
}

#[derive(Debug, Default)]
struct SessionStats {
    sessions_7d: u32,
    sessions_30d: u32,
    last: Option<SystemTime>,
}

fn session_stats(id: &str, env: &LocalEnvironment, now: Timestamp) -> SessionStats {
    let Some(now_system) = now_to_system(now) else {
        return SessionStats::default();
    };
    match id {
        "opencode" => env.data_root().map_or_else(SessionStats::default, |root| {
            walk_sessions(
                &root.join("opencode"),
                Some("json"),
                Some("session"),
                now_system,
            )
        }),
        "codex" => env
            .home
            .as_ref()
            .map_or_else(SessionStats::default, |home| {
                walk_sessions(
                    &home.join(".codex/sessions"),
                    Some("jsonl"),
                    None,
                    now_system,
                )
            }),
        "claude" => env
            .home
            .as_ref()
            .map_or_else(SessionStats::default, |home| {
                walk_sessions(
                    &home.join(".claude/projects"),
                    Some("jsonl"),
                    None,
                    now_system,
                )
            }),
        "gemini" => env
            .home
            .as_ref()
            .map_or_else(SessionStats::default, |home| {
                walk_sessions(&home.join(".gemini/tmp"), Some("json"), None, now_system)
            }),
        "aider" => env
            .home
            .as_ref()
            .map_or_else(SessionStats::default, |home| {
                file_session(&home.join(".aider.chat.history.md"), now_system)
            }),
        _ => SessionStats::default(),
    }
}

fn now_to_system(now: Timestamp) -> Option<SystemTime> {
    Some(UNIX_EPOCH + Duration::from_millis(now.as_millis()))
}

fn file_session(path: &Path, now: SystemTime) -> SessionStats {
    let Ok(metadata) = fs::metadata(path) else {
        return SessionStats::default();
    };
    if !metadata.is_file() {
        return SessionStats::default();
    }
    let modified = metadata.modified().unwrap_or(now);
    let mut stats = SessionStats {
        last: Some(modified),
        ..SessionStats::default()
    };
    if within_days(modified, now, 30) {
        stats.sessions_30d = 1;
    }
    if within_days(modified, now, 7) {
        stats.sessions_7d = 1;
    }
    stats
}

fn walk_sessions(
    root: &Path,
    extension: Option<&str>,
    path_contains: Option<&str>,
    now: SystemTime,
) -> SessionStats {
    let mut stats = SessionStats::default();
    let mut stack = vec![root.to_path_buf()];
    let mut visited = 0usize;

    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > MAX_WALK_ENTRIES {
                return stats;
            }
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                stack.push(path);
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            if let Some(extension) = extension {
                if path.extension().and_then(|value| value.to_str()) != Some(extension) {
                    continue;
                }
            }
            if let Some(needle) = path_contains {
                let shown = path.to_string_lossy();
                if !shown.contains(needle) {
                    continue;
                }
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let modified = metadata.modified().unwrap_or(now);
            if stats.last.is_none_or(|last| modified > last) {
                stats.last = Some(modified);
            }
            if within_days(modified, now, 7) {
                stats.sessions_7d = stats.sessions_7d.saturating_add(1);
            }
            if within_days(modified, now, 30) {
                stats.sessions_30d = stats.sessions_30d.saturating_add(1);
            }
        }
    }
    stats
}

fn within_days(value: SystemTime, now: SystemTime, days: u64) -> bool {
    let Ok(age) = now.duration_since(value) else {
        return true;
    };
    age <= Duration::from_secs(days * 24 * 60 * 60)
}

fn history_mentions(env: &LocalEnvironment, binary: &str) -> u32 {
    let Some(home) = env.home.as_ref() else {
        return 0;
    };
    let mut count = 0u32;
    for name in [".zsh_history", ".bash_history"] {
        let Ok(file) = fs::File::open(home.join(name)) else {
            continue;
        };
        let mut contents = String::new();
        let mut limited = file.take(512 * 1024);
        if limited.read_to_string(&mut contents).is_err() {
            continue;
        }
        for line in contents.lines().take(MAX_HISTORY_LINES) {
            let command = line
                .split_once(';')
                .map_or(line, |(_, command)| command)
                .trim();
            let first = command.split_whitespace().next().unwrap_or_default();
            if first == binary {
                count = count.saturating_add(1);
            }
        }
    }
    count
}

/// Version probe used by unit tests.
#[cfg(test)]
fn probe_is_available(env: &LocalEnvironment, id: &str) -> bool {
    use sheeps_core::onboarding::engine_spec;
    engine_spec(id).is_some_and(|spec| {
        find_binary(env, spec.binary)
            .as_deref()
            .and_then(probe_version)
            .is_some()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_executable(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        fs::write(path, body).unwrap();
        let mut permissions = fs::metadata(path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions).unwrap();
    }

    fn test_env(root: &Path) -> LocalEnvironment {
        let home = root.join("home");
        let data = root.join("data");
        let bin = root.join("bin");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&bin).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut variables = BTreeMap::new();
        variables.insert("HOME".to_owned(), home.display().to_string());
        variables.insert("XDG_DATA_HOME".to_owned(), data.display().to_string());
        variables.insert("HOSTNAME".to_owned(), "laptop".to_owned());
        LocalEnvironment {
            home: Some(home),
            cwd: root.join("workspace"),
            path_dirs: vec![bin],
            variables,
            credentials: BTreeSet::new(),
            hostname: "laptop".to_owned(),
        }
    }

    #[test]
    fn finds_binary_and_probes_version() {
        let root = std::env::temp_dir().join(format!("sheeps-detect-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let env = test_env(&root);
        let bin = env.path_dirs[0].join("opencode");
        write_executable(&bin, "#!/bin/sh\necho 'opencode 1.2.3'\n");
        assert!(probe_is_available(&env, "opencode"));
        assert_eq!(probe_version(&bin).as_deref(), Some("opencode 1.2.3"));
        let _ = fs::remove_dir_all(&root);
    }

    /// A fake `agy` that records any execution in `marker` and prints a version.
    fn write_marked_agy(path: &Path, marker: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        let body = format!("#!/bin/sh\n: > '{}'\necho 'agy 9.9.9'\n", marker.display());
        fs::write(path, body).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn agy_is_installed_with_an_unchecked_login_and_is_never_executed() {
        let root = std::env::temp_dir().join(format!("sheeps-agy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let env = test_env(&root);
        let marker = root.join("agy-ran");
        write_marked_agy(&env.path_dirs[0].join("agy"), &marker, 0o755);

        let report = detect(&env, false);
        let agy = report.engine("agy").expect("agy is scored");
        assert!(agy.evidence.installed);
        assert!(agy.evidence.login_unchecked);
        assert!(!agy.evidence.authenticated);
        assert_eq!(agy.evidence.version, None, "no version probe for agy");
        assert!(!agy.candidate);
        assert!(!marker.exists(), "detection must never execute agy");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn untrusted_agy_binary_is_not_detected_and_not_executed() {
        let root =
            std::env::temp_dir().join(format!("sheeps-agy-untrusted-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let env = test_env(&root);
        let marker = root.join("agy-ran");
        // World-writable: the trust check must refuse it before any execution.
        write_marked_agy(&env.path_dirs[0].join("agy"), &marker, 0o777);

        let report = detect(&env, false);
        let agy = report.engine("agy").expect("agy is scored");
        assert!(!agy.evidence.installed);
        assert!(!agy.evidence.login_unchecked);
        assert!(!marker.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn detects_credential_files_without_reading_prompt_text() {
        let root = std::env::temp_dir().join(format!("sheeps-auth-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let env = test_env(&root);
        let auth_dir = env.home.as_ref().unwrap().join(".codex");
        fs::create_dir_all(&auth_dir).unwrap();
        fs::write(
            auth_dir.join("auth.json"),
            r#"{"tokens":{"access_token":"opaque"},"note":"do not store me"}"#,
        )
        .unwrap();
        assert!(is_authenticated("codex", &env));
        assert!(!is_authenticated("claude", &env));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn counts_session_metadata_only() {
        let root = std::env::temp_dir().join(format!("sheeps-sessions-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let env = test_env(&root);
        let sessions = env
            .data_root()
            .unwrap()
            .join("opencode/project/demo/storage/session");
        fs::create_dir_all(&sessions).unwrap();
        let file = sessions.join("session.json");
        fs::write(&file, r#"{"prompt":"never print this"}"#).unwrap();
        let stats = session_stats("opencode", &env, timestamp(SystemTime::now()));
        assert!(stats.sessions_7d >= 1);
        assert!(stats.sessions_30d >= 1);
        assert!(stats.last.is_some());

        let report = detect(&env, false);
        let line = report
            .engine("opencode")
            .expect("engine is always listed")
            .summary_line(timestamp(SystemTime::now()));
        assert!(!line.contains("never print this"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_binary_is_not_probed() {
        let root = std::env::temp_dir().join(format!("sheeps-missing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let env = test_env(&root);
        assert!(!probe_is_available(&env, "opencode"));
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn relative_and_empty_path_entries_are_ignored() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!("sheeps-relative-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut env = test_env(&root);
        let relative = root.join("bin/opencode");
        write_executable(&relative, "#!/bin/sh\necho relative\n");
        fs::set_permissions(root.join("bin"), fs::Permissions::from_mode(0o755)).unwrap();

        env.path_dirs = vec![PathBuf::from(""), PathBuf::from("bin")];
        assert_eq!(find_binary(&env, "opencode"), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn world_writable_path_directory_is_ignored() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!("sheeps-world-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let env = test_env(&root);
        let bin = env.path_dirs[0].join("opencode");
        write_executable(&bin, "#!/bin/sh\necho opencode 1.0.0\n");
        fs::set_permissions(&env.path_dirs[0], fs::Permissions::from_mode(0o777)).unwrap();

        assert!(find_binary(&env, "opencode").is_none());
        assert!(!probe_is_available(&env, "opencode"));
        fs::set_permissions(&env.path_dirs[0], fs::Permissions::from_mode(0o755)).unwrap();
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_path_directory_is_checked_after_resolution() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!("sheeps-link-dir-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut env = test_env(&root);
        let real = root.join("real-bin");
        fs::create_dir_all(&real).unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o755)).unwrap();
        write_executable(&real.join("opencode"), "#!/bin/sh\necho opencode 1.0.0\n");
        let link = root.join("linked-bin");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        env.path_dirs = vec![link];

        assert!(find_binary(&env, "opencode").is_some());
        fs::set_permissions(&real, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(find_binary(&env, "opencode").is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_binary_resolves_only_to_a_trusted_target() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!("sheeps-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let env = test_env(&root);
        let real = env.path_dirs[0].join("real-opencode");
        write_executable(&real, "#!/bin/sh\necho opencode 1.0.0\n");
        std::os::unix::fs::symlink(&real, env.path_dirs[0].join("opencode")).unwrap();
        assert!(find_binary(&env, "opencode").is_some());

        // A link to a binary anyone can rewrite is refused.
        let open = root.join("open-bin");
        fs::create_dir_all(&open).unwrap();
        let target = open.join("opencode");
        write_executable(&target, "#!/bin/sh\necho opencode 1.0.0\n");
        fs::set_permissions(&target, fs::Permissions::from_mode(0o777)).unwrap();
        fs::remove_file(env.path_dirs[0].join("opencode")).unwrap();
        std::os::unix::fs::symlink(&target, env.path_dirs[0].join("opencode")).unwrap();
        assert!(find_binary(&env, "opencode").is_none());

        let _ = fs::remove_dir_all(&root);
    }
}
