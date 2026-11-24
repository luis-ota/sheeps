//! Processos: doctor read-only, `up`, `attach` e delegação ao `hc`.

use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tokio::process::Command;

use crate::{
    coordinator_client::CoordinatorClient,
    error::{AppError, ErrorCode},
    model::RunStatus,
    protocol::RequestCommand,
    state::{FileStateStore, StateStore},
    util::now_ms,
};

use super::context::AppContext;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthStatus {
    Ok,
    Degraded,
    Failed,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DoctorReport {
    pub binary: String,
    pub version: String,
    pub schema_version: u32,
    pub config: HealthStatus,
    pub config_path: String,
    pub state: HealthStatus,
    pub state_path: String,
    pub sqlite_version: String,
    pub herdr: HealthStatus,
    pub herdr_version: String,
    pub coordinator: HealthStatus,
    pub isolation: String,
    pub checks_no_effects: bool,
}

pub async fn doctor(ctx: &AppContext) -> Result<DoctorReport, AppError> {
    let state_store = FileStateStore::new(ctx.paths.bridge_state_path());
    let state = state_store.load();

    let config_status = if ctx.paths.config_path.exists()
        || ctx.paths.project_config_path.is_some()
    {
        HealthStatus::Ok
    } else {
        HealthStatus::Missing
    };
    let state_status = if state.is_ok() {
        HealthStatus::Ok
    } else if matches!(
        state.as_ref().unwrap_err().code,
        ErrorCode::NotInitialized
    ) {
        HealthStatus::Missing
    } else {
        HealthStatus::Failed
    };

    let herdr = hc_version().await;
    let coordinator = health(ctx).await;

    Ok(DoctorReport {
        binary: "sheep".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        schema_version: ctx.config.schema_version,
        config: config_status,
        config_path: ctx.paths.config_path.display().to_string(),
        state: state_status,
        state_path: ctx.paths.state_path().display().to_string(),
        sqlite_version: sheeps_store::sqlite_bundled_version().to_owned(),
        herdr: herdr
            .as_deref()
            .map(|_| HealthStatus::Ok)
            .unwrap_or(HealthStatus::Missing),
        herdr_version: herdr.unwrap_or_else(|| "não detectado".to_owned()),
        coordinator: if coordinator.is_ok() {
            HealthStatus::Ok
        } else {
            HealthStatus::Missing
        },
        isolation: "sessão local confiável; cerca não é sandbox".to_owned(),
        checks_no_effects: true,
    })
}

async fn hc_version() -> Option<String> {
    let child = Command::new("hc").arg("--version").output();
    let output = tokio::time::timeout(Duration::from_secs(2), child)
        .await
        .ok()?
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if output.status.success() && !text.is_empty() {
        Some(text.lines().next().unwrap_or("").to_owned())
    } else {
        None
    }
}

pub async fn health(ctx: &AppContext) -> Result<serde_json::Value, AppError> {
    let client = CoordinatorClient::new(
        ctx.paths.socket_path(),
        Duration::from_millis(ctx.config.coordinator.request_timeout_ms.min(2_000)),
    );
    client.request(RequestCommand::Health, None).await
}

pub async fn up(ctx: &AppContext, foreground: bool) -> Result<serde_json::Value, AppError> {
    if foreground {
        return crate::service::serve(
            Arc::new(FileStateStore::new(ctx.paths.bridge_state_path())) as Arc<dyn StateStore>,
            ctx.runtime.clone(),
            ctx.config.clone(),
            ctx.paths.clone(),
        )
        .await
        .map(|_| serde_json::json!({"served": true}));
    }

    if health(ctx).await.is_ok() {
        return Ok(serde_json::json!({"started": false, "ready": true}));
    }
    let state_store = FileStateStore::new(ctx.paths.bridge_state_path());
    if state_store.load().is_err() {
        return Err(AppError::new(
            ErrorCode::NotInitialized,
            "rebanho não inicializado",
        )
        .with_hint("execute `sheep init`"));
    }

    let exe = std::env::current_exe()
        .map_err(|_| AppError::new(ErrorCode::Internal, "binário atual não identificado"))?;
    std::fs::create_dir_all(&ctx.paths.log_dir)?;
    crate::state::set_private_dir(&ctx.paths.log_dir)?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(ctx.paths.log_path())?;
    crate::state::set_private_file(&ctx.paths.log_path())?;

    let mut command = Command::new(exe);
    command
        .arg("serve")
        .arg("--foreground")
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone().map_err(AppError::from)?)
        .stderr(log)
        .kill_on_drop(false);
    if ctx.paths.explicit_config {
        command.arg("--config").arg(&ctx.paths.config_path);
    }
    command.arg("--herd").arg(&ctx.config.herd);
    let mut child = command.spawn().map_err(|_| {
        AppError::new(
            ErrorCode::DependencyUnavailable,
            "não foi possível iniciar o coordenador",
        )
    })?;

    let deadline = tokio::time::Instant::now()
        + Duration::from_millis(ctx.config.coordinator.startup_timeout_ms);
    while tokio::time::Instant::now() < deadline {
        if let Some(status) = child.try_wait()? {
            return Err(AppError::new(
                ErrorCode::DependencyUnavailable,
                format!("coordenador terminou imediatamente com {status}"),
            )
            .with_hint("veja o log do coordenador"));
        }
        if health(ctx).await.is_ok() {
            return Ok(serde_json::json!({"started": true, "ready": true}));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(AppError::new(
        ErrorCode::Timeout,
        "coordenador não ficou pronto a tempo",
    )
    .retryable(true))
}

pub async fn attach(ctx: &AppContext, sheep: &str, run: Option<String>, observe: bool) -> Result<i32, AppError> {
    let state = state_store(ctx)?.load()?;
    let bot = state
        .bot(sheep)
        .cloned()
        .ok_or_else(|| AppError::not_found("ovelha"))?;
    let run = match run {
        Some(id) => state
            .run(&id)
            .cloned()
            .ok_or_else(|| AppError::not_found("run"))?,
        None => state
            .latest_run_for_bot(&bot.id)
            .cloned()
            .ok_or_else(|| AppError::not_found("run"))?,
    };
    let Some(terminal) = &run.terminal else {
        return Err(AppError::not_found("terminal").with_hint("aguarde o provisionamento"));
    };
    if run.observed == RunStatus::Unknown && !observe {
        // attach é a escape hatch de inspeção humana; não inferimos estado.
        tracing::warn!(run_id=%run.id, "attach em run unknown");
    }

    let mut command = Command::new("hc");
    command.arg("attach");
    if observe {
        command.arg("--observe");
    }
    command.arg(&terminal.terminal_id);
    let status = command.status().await.map_err(|_| {
        AppError::new(
            ErrorCode::DependencyUnavailable,
            "comando hc não está disponível para attach",
        )
    })?;
    Ok(status.code().unwrap_or(4))
}

pub fn fresh_timestamp() -> u64 {
    now_ms()
}
