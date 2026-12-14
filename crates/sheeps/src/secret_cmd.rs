//! Secrets management CLI (`sheeps secret`) and `SecretStore` implementation.
//!
//! Plaintext secret bytes are never written to `config.toml`, `state.sqlite3`,
//! or logs. Only `secret://<NAME>` metadata references are stored in SQLite.

use std::collections::BTreeSet;
use std::fs::{DirBuilder, OpenOptions};
use std::io::{IsTerminal, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use clap::{Args, Subcommand};
use serde_json::json;
use sheeps_core::secret::{SecretError, SecretRef, SecretStore, SecretValue};
use sheeps_store::{NewSecretRef, SecretRefRecord};

use crate::service::AppContext;

const SERVICE_NAME: &str = "sheeps";
const ENV_OPT_IN: &str = "SHEEPS_ALLOW_ENV_SECRETS";
const ENV_SECRET_DIR: &str = "SHEEPS_SECRET_DIR";

#[derive(Debug, Args)]
#[command(about = "manage secret references without storing plaintext in config or sqlite")]
pub struct SecretCommand {
    #[command(subcommand)]
    pub action: SecretAction,
}

#[derive(Debug, Subcommand)]
pub enum SecretAction {
    /// store or update a secret value for a reference
    Set {
        /// secret name or secret://<NAME> reference
        reference: String,
        /// secret value (prefer --stdin in scripts so it does not appear in process args)
        #[arg(long)]
        value: Option<String>,
        /// read the secret value from stdin
        #[arg(long)]
        stdin: bool,
        /// logical scope recorded in metadata (e.g. global, project, bot)
        #[arg(long, default_value = "global")]
        scope: String,
        /// provider label recorded in metadata (e.g. openai, exa, firecrawl, webhook)
        #[arg(long, default_value = "custom")]
        provider: String,
        /// emit json output (never includes secret values)
        #[arg(long)]
        json: bool,
    },
    /// list registered secret metadata references
    List {
        /// filter by scope
        #[arg(long)]
        scope: Option<String>,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// delete a secret value from the secret backend
    Delete {
        /// secret name or secret://<NAME> reference
        reference: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
}

/// Zero-unsafe secret store bridging `secret-tool` (when a keyring session is
/// available) and an explicit opt-in headless backend (`SHEEPS_ALLOW_ENV_SECRETS=1`).
///
/// Fails closed on headless hosts unless `SHEEPS_ALLOW_ENV_SECRETS` is enabled.
#[derive(Debug, Clone)]
pub struct LocalSecretStore {
    fallback_dir: PathBuf,
}

impl LocalSecretStore {
    pub fn from_context(ctx: &AppContext) -> Self {
        let fallback_dir = std::env::var_os(ENV_SECRET_DIR)
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                ctx.state_path
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join("secrets")
            });
        Self { fallback_dir }
    }

    pub fn env_opt_in_enabled() -> bool {
        matches!(
            std::env::var(ENV_OPT_IN).ok().as_deref(),
            Some("1" | "true" | "TRUE" | "yes" | "YES")
        )
    }

    pub fn keyring_available() -> bool {
        if !has_secret_tool() {
            return false;
        }
        #[cfg(unix)]
        {
            std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    fn secret_file_path(&self, reference: &SecretRef) -> PathBuf {
        self.fallback_dir
            .join(format!("{}.secret", reference.name()))
    }

    fn ensure_fallback_dir(&self) -> Result<(), SecretError> {
        let mut builder = DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        builder.mode(0o700);
        builder
            .create(&self.fallback_dir)
            .map_err(|_| SecretError::Backend {
                operation: "set",
                code: "dir_create_failed".to_owned(),
            })?;
        #[cfg(unix)]
        {
            let _ = std::fs::set_permissions(
                &self.fallback_dir,
                std::fs::Permissions::from_mode(0o700),
            );
        }
        Ok(())
    }

    fn env_var_get(reference: &SecretRef) -> Option<SecretValue> {
        let prefixed = format!("SHEEPS_SECRET_{}", reference.name());
        std::env::var(&prefixed)
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| {
                std::env::var(reference.name())
                    .ok()
                    .filter(|v| !v.is_empty())
            })
            .map(SecretValue::new)
    }
}

impl SecretStore for LocalSecretStore {
    fn get(&self, reference: &SecretRef) -> Result<SecretValue, SecretError> {
        if Self::keyring_available()
            && let Some(val) = secret_tool_lookup(reference.name())?
        {
            return Ok(val);
        }
        if !Self::env_opt_in_enabled() {
            return Err(SecretError::Unavailable {
                reason: "OS keyring unavailable; set SHEEPS_ALLOW_ENV_SECRETS=1 to opt in",
            });
        }
        if let Some(val) = Self::env_var_get(reference) {
            return Ok(val);
        }
        let path = self.secret_file_path(reference);
        match std::fs::read_to_string(&path) {
            Ok(content) => {
                let trimmed = content.trim_end_matches(['\r', '\n']);
                Ok(SecretValue::new(trimmed))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Err(SecretError::NotFound {
                reference: reference.to_string(),
            }),
            Err(_) => Err(SecretError::Backend {
                operation: "get",
                code: "read_failed".to_owned(),
            }),
        }
    }

    fn set(&self, reference: &SecretRef, value: &SecretValue) -> Result<(), SecretError> {
        if Self::keyring_available() {
            return secret_tool_store(reference.name(), value);
        }
        if !Self::env_opt_in_enabled() {
            return Err(SecretError::Unavailable {
                reason: "OS keyring unavailable; set SHEEPS_ALLOW_ENV_SECRETS=1 to opt in",
            });
        }
        self.ensure_fallback_dir()?;
        let path = self.secret_file_path(reference);
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        opts.mode(0o600);
        let mut file = opts.open(&path).map_err(|_| SecretError::Backend {
            operation: "set",
            code: "open_failed".to_owned(),
        })?;
        file.write_all(value.expose().as_bytes())
            .map_err(|_| SecretError::Backend {
                operation: "set",
                code: "write_failed".to_owned(),
            })?;
        file.sync_all().map_err(|_| SecretError::Backend {
            operation: "set",
            code: "sync_failed".to_owned(),
        })?;
        Ok(())
    }

    fn delete(&self, reference: &SecretRef) -> Result<(), SecretError> {
        if Self::keyring_available() {
            return secret_tool_clear(reference.name());
        }
        if !Self::env_opt_in_enabled() {
            return Err(SecretError::Unavailable {
                reason: "OS keyring unavailable; set SHEEPS_ALLOW_ENV_SECRETS=1 to opt in",
            });
        }
        let path = self.secret_file_path(reference);
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Err(SecretError::NotFound {
                reference: reference.to_string(),
            }),
            Err(_) => Err(SecretError::Backend {
                operation: "delete",
                code: "delete_failed".to_owned(),
            }),
        }
    }

    fn list_refs(&self) -> Result<Vec<SecretRef>, SecretError> {
        let mut refs = BTreeSet::new();
        if Self::env_opt_in_enabled() {
            if let Ok(entries) = std::fs::read_dir(&self.fallback_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|e| e.to_str()) == Some("secret")
                        && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                        && let Ok(r) = SecretRef::from_name(stem)
                    {
                        refs.insert(r);
                    }
                }
            }
        }
        Ok(refs.into_iter().collect())
    }
}

fn has_secret_tool() -> bool {
    Command::new("secret-tool")
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
}

fn secret_tool_lookup(name: &str) -> Result<Option<SecretValue>, SecretError> {
    let output = Command::new("secret-tool")
        .args(["lookup", "service", SERVICE_NAME, "reference", name])
        .stdin(Stdio::null())
        .output()
        .map_err(|_| SecretError::Backend {
            operation: "get",
            code: "secret_tool_spawn_failed".to_owned(),
        })?;
    if !output.status.success() {
        return Ok(None);
    }
    let text = String::from_utf8(output.stdout).map_err(|_| SecretError::Backend {
        operation: "get",
        code: "invalid_utf8".to_owned(),
    })?;
    let trimmed = text.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(SecretValue::new(trimmed)))
    }
}

fn secret_tool_store(name: &str, value: &SecretValue) -> Result<(), SecretError> {
    let label = format!("sheeps:{name}");
    let mut child = Command::new("secret-tool")
        .args([
            "store",
            "--label",
            &label,
            "service",
            SERVICE_NAME,
            "reference",
            name,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| SecretError::Backend {
            operation: "set",
            code: "secret_tool_spawn_failed".to_owned(),
        })?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(value.expose().as_bytes())
            .map_err(|_| SecretError::Backend {
                operation: "set",
                code: "secret_tool_stdin_failed".to_owned(),
            })?;
    }
    let status = child.wait().map_err(|_| SecretError::Backend {
        operation: "set",
        code: "secret_tool_wait_failed".to_owned(),
    })?;
    if !status.success() {
        return Err(SecretError::Backend {
            operation: "set",
            code: "secret_tool_failed".to_owned(),
        });
    }
    Ok(())
}

fn secret_tool_clear(name: &str) -> Result<(), SecretError> {
    let status = Command::new("secret-tool")
        .args(["clear", "service", SERVICE_NAME, "reference", name])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| SecretError::Backend {
            operation: "delete",
            code: "secret_tool_spawn_failed".to_owned(),
        })?;
    if !status.success() {
        return Err(SecretError::Backend {
            operation: "delete",
            code: "secret_tool_failed".to_owned(),
        });
    }
    Ok(())
}

fn parse_secret_ref(raw: &str) -> Result<SecretRef, String> {
    if raw.starts_with(sheeps_core::secret::SECRET_REF_PREFIX) {
        SecretRef::parse(raw).map_err(|e| e.to_string())
    } else {
        SecretRef::from_name(raw).map_err(|e| e.to_string())
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

pub fn run(command: SecretCommand) -> Result<(), String> {
    let ctx = AppContext::default();
    let secret_store = LocalSecretStore::from_context(&ctx);
    match command.action {
        SecretAction::Set {
            reference,
            value,
            stdin,
            scope,
            provider,
            json,
        } => {
            let secret_ref = parse_secret_ref(&reference)?;
            let raw_value = if stdin {
                let mut buf = String::new();
                std::io::stdin()
                    .read_to_string(&mut buf)
                    .map_err(|e| format!("failed to read stdin: {e}"))?;
                buf.trim_end_matches(['\r', '\n']).to_owned()
            } else if let Some(val) = value {
                val
            } else {
                return Err("provide --value <SECRET> or --stdin".to_owned());
            };
            if raw_value.is_empty() {
                return Err("secret value must not be empty".to_owned());
            }
            let secret_val = SecretValue::new(raw_value);
            secret_store
                .set(&secret_ref, &secret_val)
                .map_err(|e| e.to_string())?;

            let mut store = ctx.open_store().map_err(|e| e.to_string())?;
            let record = store
                .upsert_secret_ref(NewSecretRef {
                    reference: secret_ref.clone(),
                    scope,
                    provider,
                    keyring_key: format!("{SERVICE_NAME}:{}", secret_ref.name()),
                    created_at_ms: now_ms(),
                })
                .map_err(|e| e.to_string())?;

            emit_record(json, "set", &record)?;
            Ok(())
        }
        SecretAction::List { scope, json } => {
            let records = if ctx.state_path.exists() {
                let store = ctx.open_store().map_err(|e| e.to_string())?;
                store
                    .list_secret_refs(scope.as_deref())
                    .map_err(|e| e.to_string())?
            } else {
                Vec::new()
            };
            if json || !std::io::stdout().is_terminal() {
                let items: Vec<_> = records
                    .iter()
                    .map(|r| {
                        json!({
                            "reference": r.reference.as_str(),
                            "scope": r.scope,
                            "provider": r.provider,
                            "keyring_key": r.keyring_key,
                            "updated_at_ms": r.updated_at_ms,
                        })
                    })
                    .collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "secrets": items }))
                        .map_err(|e| e.to_string())?
                );
            } else if records.is_empty() {
                println!("no secret references registered.");
            } else {
                for r in records {
                    println!(
                        "{}  scope={}  provider={}  key={}",
                        r.reference, r.scope, r.provider, r.keyring_key
                    );
                }
            }
            Ok(())
        }
        SecretAction::Delete { reference, json } => {
            let secret_ref = parse_secret_ref(&reference)?;
            secret_store
                .delete(&secret_ref)
                .map_err(|e| e.to_string())?;
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "deleted": true,
                        "reference": secret_ref.as_str(),
                    }))
                    .map_err(|e| e.to_string())?
                );
            } else {
                println!("deleted {}", secret_ref);
            }
            Ok(())
        }
    }
}

fn emit_record(json: bool, action: &str, record: &SecretRefRecord) -> Result<(), String> {
    if json || !std::io::stdout().is_terminal() {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "action": action,
                "reference": record.reference.as_str(),
                "scope": record.scope,
                "provider": record.provider,
                "keyring_key": record.keyring_key,
                "updated_at_ms": record.updated_at_ms,
            }))
            .map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "{} {} (scope={}, provider={})",
            action, record.reference, record.scope, record.provider
        );
    }
    Ok(())
}
