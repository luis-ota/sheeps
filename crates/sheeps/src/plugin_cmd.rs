//! Subprocess JSONL plugin host and CLI (`sheeps plugin`).

use std::io::{BufRead, BufReader, IsTerminal, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use clap::{Args, Subcommand};
use serde_json::json;
use sha2::{Digest, Sha256};
use sheeps_core::events::DomainEvent;
use sheeps_core::hash::ContentHash;
use sheeps_core::plugin::{
    DescribeResult, HandleEventResult, PLUGIN_PROTOCOL_VERSION, PluginError, PluginErrorCode,
    PluginHost, PluginManifest, PluginRequest, PluginResponse, PluginResponseResult,
};
use sheeps_store::{NewPluginInstall, PluginInstallRecord, Sha256Hash};

use crate::service::AppContext;

#[derive(Debug, Args)]
#[command(about = "install, enable, disable, list and describe subprocess plugins")]
pub struct PluginCommand {
    #[command(subcommand)]
    pub action: PluginAction,
}

#[derive(Debug, Subcommand)]
pub enum PluginAction {
    /// install a plugin from a sheeps-plugin.toml manifest
    Install {
        /// path to sheeps-plugin.toml
        manifest: PathBuf,
        /// enable the installed plugin version immediately
        #[arg(long)]
        enable: bool,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// enable an installed plugin version
    Enable {
        /// plugin name
        name: String,
        /// specific version to enable (defaults to latest installed)
        #[arg(long)]
        version: Option<String>,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// disable an installed plugin version
    Disable {
        /// plugin name
        name: String,
        /// specific version to disable (defaults to currently enabled)
        #[arg(long)]
        version: Option<String>,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// list installed plugins
    List {
        /// filter by plugin name
        #[arg(long)]
        name: Option<String>,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// invoke a plugin's describe JSONL operation
    Describe {
        /// installed plugin name or path to a sheeps-plugin.toml manifest
        target: String,
        /// specific installed version
        #[arg(long)]
        version: Option<String>,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
}

/// Bounded subprocess JSONL implementation of [`PluginHost`].
#[derive(Debug, Default, Clone, Copy)]
pub struct SubprocessPluginHost;

impl SubprocessPluginHost {
    pub fn new() -> Self {
        Self
    }

    fn execute(
        &self,
        manifest: &PluginManifest,
        request: &PluginRequest,
    ) -> Result<PluginResponse, PluginError> {
        manifest.validate()?;
        if manifest.executable.trim().is_empty() {
            return Err(PluginError::new(
                PluginErrorCode::ExecutionFailed,
                "plugin executable must not be empty",
            ));
        }

        if let Some(expected) = &manifest.digest {
            let actual = sha256_file(PathBuf::from(&manifest.executable).as_path())?;
            if actual != expected.as_str() {
                return Err(PluginError::new(
                    PluginErrorCode::DigestMismatch,
                    format!(
                        "plugin executable digest mismatch: expected {}, got {}",
                        expected.as_str(),
                        actual
                    ),
                ));
            }
        }

        let payload = format!("{}\n", request.to_jsonl()?);
        let mut child = Command::new(&manifest.executable)
            .args(&manifest.argv)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| {
                PluginError::new(
                    PluginErrorCode::ExecutionFailed,
                    format!("failed to spawn plugin '{}': {err}", manifest.name),
                )
            })?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(payload.as_bytes()).map_err(|err| {
                PluginError::new(
                    PluginErrorCode::ExecutionFailed,
                    format!("failed to write plugin stdin: {err}"),
                )
            })?;
        }

        let timeout = Duration::from_millis(manifest.timeout_ms);
        let deadline = Instant::now() + timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(PluginError::new(
                            PluginErrorCode::Timeout,
                            format!(
                                "plugin '{}' exceeded timeout of {} ms",
                                manifest.name, manifest.timeout_ms
                            ),
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(err) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(PluginError::new(
                        PluginErrorCode::ExecutionFailed,
                        format!("failed waiting for plugin '{}': {err}", manifest.name),
                    ));
                }
            }
        };

        let cap = manifest.max_output_bytes;
        let stdout_bytes = read_capped(child.stdout.take(), cap)?;
        let stderr_bytes = read_capped(child.stderr.take(), cap)?;
        if stdout_bytes.len().saturating_add(stderr_bytes.len()) > cap {
            return Err(PluginError::new(
                PluginErrorCode::OutputLimitExceeded,
                format!(
                    "plugin '{}' exceeded max_output_bytes ({cap})",
                    manifest.name
                ),
            ));
        }

        if !status.success() {
            return Err(PluginError::new(
                PluginErrorCode::NonZeroExit,
                format!("plugin '{}' exited with status {status}", manifest.name),
            ));
        }

        let reader = BufReader::new(stdout_bytes.as_slice());
        let first_line = reader
            .lines()
            .map_while(Result::ok)
            .find(|line| !line.trim().is_empty())
            .ok_or_else(|| {
                PluginError::new(
                    PluginErrorCode::InvalidJsonl,
                    "plugin produced no JSONL response line on stdout",
                )
            })?;

        let response = PluginResponse::from_jsonl(&first_line)?;
        if response.request_id != request.request_id {
            return Err(PluginError::new(
                PluginErrorCode::InvalidJsonl,
                format!(
                    "plugin response request_id mismatch: expected '{}', got '{}'",
                    request.request_id, response.request_id
                ),
            ));
        }
        if !response.ok {
            let detail = response.error.ok_or_else(|| {
                PluginError::new(
                    PluginErrorCode::InvalidJsonl,
                    "plugin returned ok=false without error detail",
                )
            })?;
            return Err(PluginError::new(detail.code, detail.message));
        }
        Ok(response)
    }
}

impl PluginHost for SubprocessPluginHost {
    fn describe(&self, manifest: &PluginManifest) -> Result<DescribeResult, PluginError> {
        let req = PluginRequest::describe(format!("req-{}", ulid::Ulid::new()));
        let resp = self.execute(manifest, &req)?;
        match resp.result {
            Some(PluginResponseResult::Describe(desc)) => Ok(desc),
            _ => Err(PluginError::new(
                PluginErrorCode::InvalidJsonl,
                "expected describe result in plugin response",
            )),
        }
    }

    fn handle_event(
        &self,
        manifest: &PluginManifest,
        event: &DomainEvent,
    ) -> Result<HandleEventResult, PluginError> {
        let req = PluginRequest::handle_event(format!("req-{}", ulid::Ulid::new()), event.clone());
        let resp = self.execute(manifest, &req)?;
        match resp.result {
            Some(PluginResponseResult::HandleEvent(handled)) => Ok(handled),
            _ => Err(PluginError::new(
                PluginErrorCode::InvalidJsonl,
                "expected handle_event result in plugin response",
            )),
        }
    }
}

fn read_capped<R: Read>(reader: Option<R>, cap: usize) -> Result<Vec<u8>, PluginError> {
    let Some(reader) = reader else {
        return Ok(Vec::new());
    };
    let mut buf = Vec::new();
    let limit = u64::try_from(cap.saturating_add(1)).unwrap_or(u64::MAX);
    reader.take(limit).read_to_end(&mut buf).map_err(|err| {
        PluginError::new(
            PluginErrorCode::ExecutionFailed,
            format!("failed to read plugin output: {err}"),
        )
    })?;
    if buf.len() > cap {
        return Err(PluginError::new(
            PluginErrorCode::OutputLimitExceeded,
            format!("plugin output exceeded cap of {cap} bytes"),
        ));
    }
    Ok(buf)
}

fn sha256_file(path: &std::path::Path) -> Result<String, PluginError> {
    let bytes = std::fs::read(path).map_err(|err| {
        PluginError::new(
            PluginErrorCode::ExecutionFailed,
            format!("failed to read plugin executable {}: {err}", path.display()),
        )
    })?;
    let digest = Sha256::digest(&bytes);
    Ok(format!("sha256:{}", hex::encode(digest)))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

pub fn run(command: PluginCommand) -> Result<(), String> {
    let ctx = AppContext::default();
    match command.action {
        PluginAction::Install {
            manifest: manifest_path,
            enable,
            json,
        } => {
            let raw = std::fs::read_to_string(&manifest_path)
                .map_err(|e| format!("failed to read {}: {e}", manifest_path.display()))?;
            let mut manifest =
                PluginManifest::parse_toml(&raw).map_err(|e| format!("invalid manifest: {e}"))?;
            manifest.validate().map_err(|e| e.to_string())?;

            let exec_path = PathBuf::from(&manifest.executable);
            let resolved_exec = if exec_path.is_relative() {
                manifest_path
                    .parent()
                    .unwrap_or_else(|| std::path::Path::new("."))
                    .join(&exec_path)
            } else {
                exec_path
            };
            let actual_hex = sha256_file(&resolved_exec).map_err(|e| e.to_string())?;
            if let Some(expected) = &manifest.digest
                && expected.as_str() != actual_hex
            {
                return Err(format!(
                    "{}: expected {}, got {}",
                    PluginErrorCode::DigestMismatch,
                    expected.as_str(),
                    actual_hex
                ));
            }
            manifest.executable = resolved_exec.display().to_string();

            let digest = Sha256Hash::parse(&actual_hex).map_err(|e| e.to_string())?;
            let version = if manifest.version.trim().is_empty() {
                "0.1.0".to_owned()
            } else {
                manifest.version.clone()
            };

            let mut store = ctx.open_store().map_err(|e| e.to_string())?;
            let record = store
                .install_plugin(NewPluginInstall {
                    name: manifest.name,
                    version,
                    protocol_version: manifest.protocol_version,
                    digest,
                    executable_path: manifest.executable,
                    enabled,
                    created_at_ms: now_ms(),
                })
                .map_err(|e| e.to_string())?;
            emit_plugin_record(json, "installed", &record)
        }
        PluginAction::Enable {
            name,
            version,
            json,
        } => {
            let mut store = ctx.open_store().map_err(|e| e.to_string())?;
            let target_version = match version {
                Some(v) => v,
                None => {
                    store
                        .list_plugins(Some(&name))
                        .map_err(|e| e.to_string())?
                        .into_iter()
                        .next()
                        .ok_or_else(|| format!("plugin '{name}' is not installed"))?
                        .version
                }
            };
            let record = store
                .set_plugin_enabled(&name, &target_version, true, now_ms())
                .map_err(|e| e.to_string())?;
            emit_plugin_record(json, "enabled", &record)
        }
        PluginAction::Disable {
            name,
            version,
            json,
        } => {
            let mut store = ctx.open_store().map_err(|e| e.to_string())?;
            let target_version = match version {
                Some(v) => v,
                None => {
                    store
                        .get_enabled_plugin(&name)
                        .map_err(|e| e.to_string())?
                        .ok_or_else(|| format!("plugin '{name}' has no enabled version"))?
                        .version
                }
            };
            let record = store
                .set_plugin_enabled(&name, &target_version, false, now_ms())
                .map_err(|e| e.to_string())?;
            emit_plugin_record(json, "disabled", &record)
        }
        PluginAction::List { name, json } => {
            let plugins = if ctx.state_path.exists() {
                let store = ctx.open_store().map_err(|e| e.to_string())?;
                store
                    .list_plugins(name.as_deref())
                    .map_err(|e| e.to_string())?
            } else {
                Vec::new()
            };
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "plugins": plugins }))
                        .map_err(|e| e.to_string())?
                );
            } else if plugins.is_empty() {
                println!("no plugins installed.");
            } else {
                for p in plugins {
                    println!(
                        "{}@{}  enabled={}  protocol=v{}  digest={}  exec={}",
                        p.name,
                        p.version,
                        p.enabled,
                        p.protocol_version,
                        p.digest.as_str(),
                        p.executable_path
                    );
                }
            }
            Ok(())
        }
        PluginAction::Describe {
            target,
            version,
            json,
        } => {
            let path = PathBuf::from(&target);
            let manifest = if path.is_file() {
                let raw = std::fs::read_to_string(&path)
                    .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
                PluginManifest::parse_toml(&raw).map_err(|e| format!("invalid manifest: {e}"))?
            } else {
                let store = ctx.open_store().map_err(|e| e.to_string())?;
                let record = match version {
                    Some(v) => store.get_plugin(&target, &v).map_err(|e| e.to_string())?,
                    None => store
                        .get_enabled_plugin(&target)
                        .map_err(|e| e.to_string())?
                        .ok_or_else(|| format!("plugin '{target}' is not enabled"))?,
                };
                let digest = ContentHash::parse(record.digest.as_str())
                    .map_err(|e| format!("invalid stored digest: {e}"))?;
                PluginManifest {
                    name: record.name,
                    version: record.version,
                    protocol_version: record.protocol_version.max(PLUGIN_PROTOCOL_VERSION),
                    executable: record.executable_path,
                    argv: Vec::new(),
                    digest: Some(digest),
                    capabilities: Vec::new(),
                    timeout_ms: sheeps_core::plugin::DEFAULT_PLUGIN_TIMEOUT_MS,
                    max_output_bytes: sheeps_core::plugin::DEFAULT_PLUGIN_MAX_OUTPUT_BYTES,
                    subscribed_events: Vec::new(),
                }
            };
            let host = SubprocessPluginHost::new();
            let result = host.describe(&manifest).map_err(|e| e.to_string())?;
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "{}@{} (protocol v{})  capabilities={:?}  events={:?}",
                    result.name,
                    result.version,
                    result.protocol_version,
                    result.capabilities,
                    result.subscribed_events
                );
            }
            Ok(())
        }
    }
}

fn emit_plugin_record(json: bool, action: &str, p: &PluginInstallRecord) -> Result<(), String> {
    if json || !std::io::stdout().is_terminal() {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "action": action,
                "plugin": p,
            }))
            .map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "{action} {}@{} (enabled={}, digest={})",
            p.name,
            p.version,
            p.enabled,
            p.digest.as_str()
        );
    }
    Ok(())
}
