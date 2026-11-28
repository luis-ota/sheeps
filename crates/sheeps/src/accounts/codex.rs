//! Real Codex app-server client used by account enrollment and quota checks.
//!
//! Production always spawns the installed `codex` binary. Tests may point PATH
//! at a protocol fixture; no simulated adapter is selected by application code.

use std::collections::HashSet;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;
use ulid::Ulid;

use crate::accounts::identity;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
/// Stable wire profile qualified by this adapter: JSON-RPC 2.0 over stdio JSONL.
pub const SUPPORTED_PROTOCOL_VERSION: &str = "stdio-jsonrpc-v2";
/// CLI version observed when this profile was last qualified (2026-11-26).
pub const QUALIFIED_CODEX_CLI_VERSION: &str = "codex-cli 0.169.1";

#[derive(Debug, Error)]
pub enum CodexError {
    #[error("codex binary was not found on PATH")]
    BinaryNotFound,
    #[error("codex version probe failed")]
    VersionProbeFailed,
    #[error("codex app-server could not start")]
    SpawnFailed,
    #[error("codex app-server closed the transport")]
    TransportClosed,
    #[error("codex app-server request timed out")]
    Timeout,
    #[error("codex app-server returned invalid protocol data from {method}")]
    InvalidProtocol { method: String },
    #[error("codex app-server protocol version is not supported")]
    UnsupportedProtocol,
    #[error("codex app-server does not support the required method")]
    CapabilityMissing,
    #[error("codex authentication is required")]
    AuthenticationRequired,
    #[error("codex account is not a chatgpt enrollment")]
    UnsupportedAccountType,
    #[error("codex login did not complete")]
    LoginIncomplete,
    #[error("codex login was cancelled or denied")]
    LoginRejected,
    #[error("codex account runtime failed")]
    RuntimeFailed,
    #[error("could not create the private codex account home")]
    EngineHomeFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginType {
    Browser,
    DeviceCode,
}

/// Transient sensitive prompt data. It is displayed but never persisted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginPrompt {
    pub auth_url: Option<String>,
    pub verification_url: Option<String>,
    pub user_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountMetadata {
    pub email: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexProbe {
    pub cli_version: String,
    pub protocol_version: String,
    pub runtime_generation: String,
    pub account: Option<AccountMetadata>,
    pub quota: Option<Value>,
    pub quota_issue_codes: Vec<String>,
    pub models: Vec<String>,
}

fn invalid_protocol(method: &str) -> CodexError {
    CodexError::InvalidProtocol {
        method: method.to_owned(),
    }
}

#[derive(Debug)]
enum WireMessage {
    Line(Value),
    Closed,
}

struct ChildGuard {
    child: Child,
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One account-bound app-server process and stdio transport.
pub struct CodexRuntime {
    _child: ChildGuard,
    stdin: std::process::ChildStdin,
    receiver: Receiver<WireMessage>,
    notifications: Vec<Value>,
    next_id: u64,
    runtime_generation: String,
    cli_version: String,
}

impl CodexRuntime {
    pub fn start(binary: &PinnedExecutable, engine_home: &Path) -> Result<Self, CodexError> {
        prepare_engine_home(engine_home)?;
        let cli_version = probe_version(binary)?;
        let path = env::var_os("PATH").unwrap_or_default();
        let mut child = binary
            .command()
            .args(["app-server", "--listen", "stdio://"])
            .env_clear()
            .env("PATH", path)
            .env("HOME", env::var_os("HOME").unwrap_or_default())
            .env("CODEX_HOME", engine_home)
            .env("NO_COLOR", "1")
            .env("TERM", "dumb")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| CodexError::SpawnFailed)?;
        let stdin = child.stdin.take().ok_or(CodexError::SpawnFailed)?;
        let stdout = child.stdout.take().ok_or(CodexError::SpawnFailed)?;
        let stderr = child.stderr.take().ok_or(CodexError::SpawnFailed)?;
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || read_wire(stdout, sender));
        std::thread::spawn(move || {
            // Stderr may contain provider text. Drain it without logging or
            // exposing it through errors.
            let _ = stderr
                .take(MAX_LINE_BYTES as u64)
                .read_to_end(&mut Vec::new());
        });
        let mut runtime = Self {
            _child: ChildGuard { child },
            stdin,
            receiver,
            notifications: Vec::new(),
            next_id: 1,
            runtime_generation: format!("runtime_{}", Ulid::new()),
            cli_version,
        };
        runtime.initialize()?;
        Ok(runtime)
    }

    fn initialize(&mut self) -> Result<(), CodexError> {
        let result = self.request(
            "initialize",
            json!({
                "clientInfo": {
                    "name": "sheeps",
                    "title": "Sheeps",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
        )?;
        if !result.is_object() {
            return Err(invalid_protocol("initialize"));
        }
        if let Some(protocol_version) = result
            .get("protocolVersion")
            .or_else(|| result.get("protocol_version"))
            .and_then(Value::as_str)
        {
            if protocol_version != SUPPORTED_PROTOCOL_VERSION {
                return Err(CodexError::UnsupportedProtocol);
            }
        }
        self.send(json!({"method": "initialized", "params": {}}))?;
        Ok(())
    }

    pub fn login(
        &mut self,
        login_type: LoginType,
        timeout: Duration,
        mut on_prompt: impl FnMut(LoginPrompt),
    ) -> Result<AccountMetadata, CodexError> {
        let params = match login_type {
            LoginType::Browser => json!({
                "type": "chatgpt",
                "useHostedLoginSuccessPage": true
            }),
            LoginType::DeviceCode => json!({"type": "chatgptDeviceCode"}),
        };
        let result = self.request("account/login/start", params)?;
        let login_id = result
            .get("loginId")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| invalid_protocol("account/login/start"))?
            .to_owned();
        let prompt = LoginPrompt {
            auth_url: result
                .get("authUrl")
                .and_then(Value::as_str)
                .map(str::to_owned),
            verification_url: result
                .get("verificationUrl")
                .and_then(Value::as_str)
                .map(str::to_owned),
            user_code: result
                .get("userCode")
                .and_then(Value::as_str)
                .map(str::to_owned),
        };
        on_prompt(prompt);
        let completed =
            self.wait_for_notification("account/login/completed", Some(&login_id), timeout)?;
        let completion = completed.get("params").unwrap_or(&completed);
        let success = completion
            .get("success")
            .and_then(Value::as_bool)
            .ok_or_else(|| invalid_protocol("account/login/completed"))?;
        if !success {
            let error = completion
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if error.to_ascii_lowercase().contains("cancel") {
                return Err(CodexError::LoginRejected);
            }
            return Err(CodexError::LoginIncomplete);
        }
        self.read_account()?.ok_or(CodexError::LoginIncomplete)
    }

    pub fn read_account(&mut self) -> Result<Option<AccountMetadata>, CodexError> {
        let result = self.request("account/read", json!({"refreshToken": false}))?;
        let account = result.get("account").unwrap_or(&Value::Null);
        if account.is_null() {
            return Ok(None);
        }
        let auth_mode = account
            .get("type")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| invalid_protocol("account/read"))?
            .to_owned();
        if auth_mode != "chatgpt" {
            return Err(CodexError::UnsupportedAccountType);
        }
        Ok(Some(AccountMetadata {
            email: account
                .get("email")
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .map(str::to_owned),
        }))
    }

    pub fn read_quota(&mut self) -> Result<(Option<Value>, Vec<String>), CodexError> {
        match self.request("account/rateLimits/read", json!({})) {
            Ok(result) => Ok((Some(result), Vec::new())),
            Err(CodexError::CapabilityMissing) => {
                Ok((None, vec!["quota_method_unsupported".to_owned()]))
            }
            Err(error) => Err(error),
        }
    }

    pub fn list_models(&mut self) -> Result<Vec<String>, CodexError> {
        let result = self.request("model/list", json!({"limit": 100, "includeHidden": false}))?;
        let data = result
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid_protocol("model/list"))?;
        let mut models = HashSet::new();
        for model in data {
            if let Some(id) = model
                .get("id")
                .or_else(|| model.get("model"))
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
            {
                models.insert(id.to_owned());
            }
        }
        let mut models: Vec<_> = models.into_iter().collect();
        models.sort();
        if models.is_empty() {
            return Err(invalid_protocol("model/list"));
        }
        Ok(models)
    }

    pub fn probe(&mut self) -> Result<CodexProbe, CodexError> {
        let account = self.read_account()?;
        let (quota, quota_issue_codes) = if account.is_some() {
            self.read_quota()?
        } else {
            (None, vec!["authentication_required".to_owned()])
        };
        let models = if account.is_some() {
            self.list_models()?
        } else {
            Vec::new()
        };
        Ok(CodexProbe {
            cli_version: self.cli_version.clone(),
            protocol_version: SUPPORTED_PROTOCOL_VERSION.to_owned(),
            runtime_generation: self.runtime_generation.clone(),
            account,
            quota,
            quota_issue_codes,
            models,
        })
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, CodexError> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.send(json!({"method": method, "id": id, "params": params}))?;
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(CodexError::Timeout);
            }
            match self.receiver.recv_timeout(remaining) {
                Ok(WireMessage::Closed) => return Err(CodexError::TransportClosed),
                Ok(WireMessage::Line(message)) => {
                    if message.get("id").and_then(Value::as_u64) == Some(id) {
                        if let Some(error) = message.get("error") {
                            let code = error
                                .get("code")
                                .and_then(Value::as_i64)
                                .unwrap_or_default();
                            return Err(match code {
                                -32601 => CodexError::CapabilityMissing,
                                401 => CodexError::AuthenticationRequired,
                                _ => CodexError::RuntimeFailed,
                            });
                        }
                        return message
                            .get("result")
                            .cloned()
                            .ok_or_else(|| invalid_protocol(method));
                    }
                    if message.get("id").is_some() {
                        // Server-initiated requests are outside the auth/account
                        // surface. Fail closed instead of guessing a response.
                        let _ = self.send(json!({
                            "id": message.get("id").cloned().unwrap_or(Value::Null),
                            "error": {"code": -32601, "message": "method not supported"}
                        }));
                    } else {
                        self.notifications.push(message);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => return Err(CodexError::Timeout),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(CodexError::TransportClosed);
                }
            }
        }
    }

    fn wait_for_notification(
        &mut self,
        method: &str,
        login_id: Option<&str>,
        timeout: Duration,
    ) -> Result<Value, CodexError> {
        if let Some(index) = self.notifications.iter().position(|notification| {
            notification.get("method").and_then(Value::as_str) == Some(method)
                && login_id.is_none_or(|expected| {
                    notification
                        .get("params")
                        .and_then(|params| params.get("loginId"))
                        .and_then(Value::as_str)
                        == Some(expected)
                })
        }) {
            return Ok(self.notifications.remove(index));
        }
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(CodexError::Timeout);
            }
            match self.receiver.recv_timeout(remaining) {
                Ok(WireMessage::Closed) => return Err(CodexError::TransportClosed),
                Ok(WireMessage::Line(message)) => {
                    if message.get("id").is_some() {
                        continue;
                    }
                    if message.get("method").and_then(Value::as_str) == Some(method)
                        && login_id.is_none_or(|expected| {
                            message
                                .get("params")
                                .and_then(|params| params.get("loginId"))
                                .and_then(Value::as_str)
                                == Some(expected)
                        })
                    {
                        return Ok(message);
                    }
                    self.notifications.push(message);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => return Err(CodexError::Timeout),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(CodexError::TransportClosed);
                }
            }
        }
    }

    fn send(&mut self, message: Value) -> Result<(), CodexError> {
        serde_json::to_writer(&mut self.stdin, &message)
            .map_err(|_| invalid_protocol("transport"))?;
        self.stdin
            .write_all(b"\n")
            .map_err(|_| CodexError::TransportClosed)?;
        self.stdin.flush().map_err(|_| CodexError::TransportClosed)
    }
}

fn read_wire(mut stdout: std::process::ChildStdout, sender: Sender<WireMessage>) {
    let mut buffered = Vec::new();
    let mut chunk = [0_u8; 8192];
    loop {
        match stdout.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => {
                buffered.extend_from_slice(&chunk[..count]);
                while let Some(index) = buffered.iter().position(|byte| *byte == b'\n') {
                    let line: Vec<u8> = buffered.drain(..=index).collect();
                    if line.len() > MAX_LINE_BYTES {
                        let _ = sender.send(WireMessage::Closed);
                        return;
                    }
                    match serde_json::from_slice::<Value>(&line) {
                        Ok(message) => {
                            if sender.send(WireMessage::Line(message)).is_err() {
                                return;
                            }
                        }
                        Err(_) => {
                            let _ = sender.send(WireMessage::Closed);
                            return;
                        }
                    }
                }
                if buffered.len() > MAX_LINE_BYTES {
                    let _ = sender.send(WireMessage::Closed);
                    return;
                }
            }
            Err(_) => break,
        }
    }
    let _ = sender.send(WireMessage::Closed);
}

fn probe_version(binary: &PinnedExecutable) -> Result<String, CodexError> {
    let mut child = binary
        .command()
        .arg("--version")
        .env_clear()
        .env("PATH", env::var_os("PATH").unwrap_or_default())
        .env("HOME", env::var_os("HOME").unwrap_or_default())
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| CodexError::VersionProbeFailed)?;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return Err(CodexError::VersionProbeFailed);
                }
                let output = child
                    .wait_with_output()
                    .map_err(|_| CodexError::VersionProbeFailed)?;
                let text = String::from_utf8_lossy(&output.stdout);
                let version = text
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .ok_or(CodexError::VersionProbeFailed)?;
                let version = crate::sanitize::text(version)
                    .chars()
                    .take(128)
                    .collect::<String>();
                tracing::debug!(
                    installed = %version,
                    qualified = QUALIFIED_CODEX_CLI_VERSION,
                    protocol = SUPPORTED_PROTOCOL_VERSION,
                    "codex runtime version observed"
                );
                return Ok(version);
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CodexError::VersionProbeFailed);
            }
        }
    }
}

/// An executable resolved once and held by descriptor.
///
/// Every later use runs through `/proc/self/fd/<n>`, so the inode that was
/// validated is the inode that executes, even if the path is replaced after
/// validation. Pinning requires Linux; elsewhere the adapter fails closed.
#[cfg(target_os = "linux")]
pub struct PinnedExecutable {
    fd: std::os::fd::OwnedFd,
}

#[cfg(target_os = "linux")]
impl PinnedExecutable {
    pub fn command(&self) -> Command {
        use std::os::fd::AsRawFd;
        Command::new(format!("/proc/self/fd/{}", self.fd.as_raw_fd()))
    }
}

#[cfg(not(target_os = "linux"))]
pub struct PinnedExecutable(std::convert::Infallible);

#[cfg(not(target_os = "linux"))]
impl PinnedExecutable {
    pub fn command(&self) -> Command {
        match self.0 {}
    }
}

pub fn find_codex_binary() -> Result<PinnedExecutable, CodexError> {
    let path = env::var_os("PATH").ok_or(CodexError::BinaryNotFound)?;
    for directory in env::split_paths(&path) {
        if !directory.is_absolute() {
            continue;
        }
        if let Ok(pinned) = pin_executable(&directory.join("codex")) {
            return Ok(pinned);
        }
    }
    Err(CodexError::BinaryNotFound)
}

/// Resolves `path` once and validates every ancestor and the file by handle.
///
/// The canonical path is walked with `openat` from a validated parent handle and
/// `O_NOFOLLOW`, so each component is checked as the same object that is opened
/// next. A component that is not owned by the current user or root, is writable
/// by group or others, or is a symlink is refused.
#[cfg(target_os = "linux")]
pub fn pin_executable(path: &Path) -> Result<PinnedExecutable, CodexError> {
    pin_executable_resolved(path).map(|(pinned, _)| pinned)
}

/// Like [`pin_executable`], and also returns the canonical path that the walk
/// validated component by component. A caller that hands this path to another
/// program (sudo, for instance) hands over the path that was checked, not a
/// second resolution of the same name.
#[cfg(target_os = "linux")]
pub fn pin_executable_resolved(path: &Path) -> Result<(PinnedExecutable, PathBuf), CodexError> {
    use rustix::fs::{Mode, OFlags, openat};
    use rustix::process::geteuid;

    let resolved = fs::canonicalize(path).map_err(|_| CodexError::BinaryNotFound)?;
    let mut names = Vec::new();
    for component in resolved.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => {
                names.push(name.to_str().ok_or(CodexError::BinaryNotFound)?);
            }
            _ => return Err(CodexError::BinaryNotFound),
        }
    }
    let (file_name, directories) = names.split_last().ok_or(CodexError::BinaryNotFound)?;
    let euid = geteuid().as_raw();
    let directory_flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut directory = rustix::fs::open("/", directory_flags, Mode::empty())
        .map_err(|_| CodexError::BinaryNotFound)?;
    trusted_handle(&directory, true, euid)?;
    for name in directories {
        let next = openat(&directory, *name, directory_flags, Mode::empty())
            .map_err(|_| CodexError::BinaryNotFound)?;
        trusted_handle(&next, true, euid)?;
        directory = next;
    }
    // The file is opened read-only so /proc/self/fd/<n> can be exec'd exactly
    // like fexecve. NOFOLLOW pins the validated inode. CLOEXEC is deliberately
    // omitted: the child resolves /proc/self/fd/<n> at exec time, so the fd
    // must survive spawn. No path name is used to execute it.
    let file = openat(
        &directory,
        *file_name,
        OFlags::RDONLY | OFlags::NOFOLLOW,
        Mode::empty(),
    )
    .map_err(|_| CodexError::BinaryNotFound)?;
    trusted_handle(&file, false, euid)?;
    Ok((PinnedExecutable { fd: file }, resolved))
}

#[cfg(not(target_os = "linux"))]
pub fn pin_executable(_path: &Path) -> Result<PinnedExecutable, CodexError> {
    Err(CodexError::BinaryNotFound)
}

#[cfg(not(target_os = "linux"))]
pub fn pin_executable_resolved(_path: &Path) -> Result<(PinnedExecutable, PathBuf), CodexError> {
    Err(CodexError::BinaryNotFound)
}

/// Checks a validated handle: right kind, owned by the current user or root,
/// not writable by group or others, and executable when it is a file.
#[cfg(target_os = "linux")]
fn trusted_handle(
    handle: &std::os::fd::OwnedFd,
    directory: bool,
    euid: u32,
) -> Result<(), CodexError> {
    use rustix::fs::{FileType, fstat};

    let stat = fstat(handle).map_err(|_| CodexError::BinaryNotFound)?;
    let kind = FileType::from_raw_mode(stat.st_mode);
    let kind_ok = if directory {
        matches!(kind, FileType::Directory)
    } else {
        matches!(kind, FileType::RegularFile) && stat.st_mode & 0o111 != 0
    };
    let owner_ok = stat.st_uid == 0 || stat.st_uid == euid;
    let writable_by_others = stat.st_mode & 0o022 != 0;
    if kind_ok && owner_ok && !writable_by_others {
        Ok(())
    } else {
        Err(CodexError::BinaryNotFound)
    }
}

pub fn prepare_engine_home(path: &Path) -> Result<(), CodexError> {
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(CodexError::EngineHomeFailed);
        }
    }
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(path)
        .map_err(|_| CodexError::EngineHomeFailed)?;
    let config = path.join("config.toml");
    if let Ok(metadata) = fs::symlink_metadata(&config) {
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(CodexError::EngineHomeFailed);
        }
    }
    let contents = "# Managed by Sheeps. Credentials are owned by Codex, never Sheeps.\n\
        cli_auth_credentials_store = \"file\"\n";
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options
        .open(&config)
        .map_err(|_| CodexError::EngineHomeFailed)?;
    file.write_all(contents.as_bytes())
        .map_err(|_| CodexError::EngineHomeFailed)?;
    file.sync_all().map_err(|_| CodexError::EngineHomeFailed)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&config, fs::Permissions::from_mode(0o600))
            .map_err(|_| CodexError::EngineHomeFailed)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|_| CodexError::EngineHomeFailed)?;
    }
    Ok(())
}

/// Pseudonymous email fingerprint used only for a private duplicate warning.
pub fn subject_fingerprint(email: &str, key: &[u8; 32]) -> String {
    identity::email_fingerprint(email, key)
}

pub fn identity_key_path(engine_root: &Path) -> PathBuf {
    engine_root.join("identity-hmac-key")
}

pub fn load_or_create_identity_key(engine_root: &Path) -> Result<[u8; 32], CodexError> {
    fs::create_dir_all(engine_root).map_err(|_| CodexError::EngineHomeFailed)?;
    let path = identity_key_path(engine_root);
    if !path.exists() {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(mut file) => {
                let key = identity::random_key();
                file.write_all(&key)
                    .map_err(|_| CodexError::EngineHomeFailed)?;
                file.sync_all().map_err(|_| CodexError::EngineHomeFailed)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(CodexError::EngineHomeFailed),
        }
    }
    let bytes = fs::read(&path).map_err(|_| CodexError::EngineHomeFailed)?;
    bytes.try_into().map_err(|_| CodexError::EngineHomeFailed)
}

pub fn evidence_hash(value: &Value) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(all(test, target_os = "linux"))]
mod pin_tests;
