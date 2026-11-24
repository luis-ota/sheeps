//! Cliente IPC local: newline JSON com limite de tamanho e timeout.

use std::{path::PathBuf, time::Duration};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use crate::{
    error::{AppError, ErrorCode},
    model::RunStatus,
    protocol::{Request, RequestCommand, Response, MAX_FRAME_BYTES},
};

/// Abstração usada por comandos que não precisam conhecer o transporte.
pub trait CoordinatorApi: Send + Sync {
    fn boxed_request(
        &self,
        command: RequestCommand,
        idempotency_key: Option<String>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<serde_json::Value, AppError>> + Send>,
    >;
}

#[derive(Debug, Clone)]
pub struct CoordinatorClient {
    socket_path: PathBuf,
    timeout: Duration,
}

impl CoordinatorClient {
    pub fn new(socket_path: PathBuf, timeout: Duration) -> Self {
        Self {
            socket_path,
            timeout,
        }
    }

    pub async fn request(
        &self,
        command: RequestCommand,
        idempotency_key: Option<String>,
    ) -> Result<serde_json::Value, AppError> {
        let mut stream = tokio::time::timeout(self.timeout, UnixStream::connect(&self.socket_path))
            .await
            .map_err(|_| coordinator_timeout())?
            .map_err(|_| unavailable(&self.socket_path))?;
        let request = Request::new(command, idempotency_key);
        request.validate()?;
        self.write_frame(&mut stream, &request).await?;
        let response = self.read_frame(&mut stream).await?;
        self.finish(request, response)
    }

    pub async fn wait_status(
        &self,
        sheep: &str,
        run: Option<String>,
        state: RunStatus,
        timeout: Duration,
    ) -> Result<serde_json::Value, AppError> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let data = self
                .request(
                    RequestCommand::ReadSheep {
                        sheep: sheep.to_owned(),
                        run: run.clone(),
                    },
                    None,
                )
                .await?;
            if observed_status(&data) == state.as_str() {
                return Ok(data);
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(AppError::new(
                    ErrorCode::Timeout,
                    format!(
                        "timeout aguardando estado {} (último observado: {})",
                        state.as_str(),
                        observed_status(&data)
                    ),
                ));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn finish(&self, request: Request, response: Response) -> Result<serde_json::Value, AppError> {
        if response.v != crate::protocol::PROTOCOL_VERSION {
            return Err(AppError::new(
                ErrorCode::ProtocolIncompatible,
                "versão de resposta IPC não é suportada",
            ));
        }
        if response.request_id != request.request_id {
            return Err(AppError::new(
                ErrorCode::Internal,
                "resposta IPC não corresponde à requisição",
            ));
        }
        response.into_result()
    }

    async fn write_frame(&self, stream: &mut UnixStream, request: &Request) -> Result<(), AppError> {
        let mut bytes = serde_json::to_vec(request).map_err(|_| {
            AppError::new(ErrorCode::Internal, "requisição IPC não é serializável")
        })?;
        bytes.push(b'\n');
        if bytes.len() > MAX_FRAME_BYTES {
            return Err(AppError::new(
                ErrorCode::Usage,
                "requisição IPC excede o limite de tamanho",
            ));
        }
        tokio::time::timeout(self.timeout, stream.write_all(&bytes))
            .await
            .map_err(|_| coordinator_timeout())?
            .map_err(AppError::from)?;
        tokio::time::timeout(self.timeout, stream.flush())
            .await
            .map_err(|_| coordinator_timeout())?
            .map_err(AppError::from)?;
        Ok(())
    }

    async fn read_frame(&self, stream: &mut UnixStream) -> Result<Response, AppError> {
        let deadline = tokio::time::Instant::now() + self.timeout;
        let mut buffer = [0_u8; 4096];
        let mut frame: Vec<u8> = Vec::new();
        loop {
            if frame.len() > MAX_FRAME_BYTES {
                return Err(AppError::new(
                    ErrorCode::Internal,
                    "resposta IPC excede o limite de tamanho",
                ));
            }
            let remaining = deadline
                .checked_duration_since(tokio::time::Instant::now())
                .unwrap_or_default();
            if remaining.is_zero() {
                return Err(coordinator_timeout());
            }
            let read = tokio::time::timeout(remaining, stream.read(&mut buffer))
                .await
                .map_err(|_| coordinator_timeout())?
                .map_err(AppError::from)?;
            if read == 0 {
                return Err(AppError::new(
                    ErrorCode::CoordinatorUnavailable,
                    "coordenador fechou a conexão sem responder",
                ));
            }
            frame.extend_from_slice(&buffer[..read]);
            if let Some(newline) = frame.iter().position(|byte| *byte == b'\n') {
                if newline > MAX_FRAME_BYTES {
                    return Err(AppError::new(
                        ErrorCode::Internal,
                        "resposta IPC excede o limite de tamanho",
                    ));
                }
                frame.truncate(newline);
                return serde_json::from_slice(&frame).map_err(|_| {
                    AppError::new(ErrorCode::Internal, "resposta IPC inválida")
                });
            }
        }
    }
}

impl CoordinatorApi for CoordinatorClient {
    fn boxed_request(
        &self,
        command: RequestCommand,
        idempotency_key: Option<String>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<serde_json::Value, AppError>> + Send>,
    > {
        let this = self.clone();
        Box::pin(this.request(command, idempotency_key))
    }
}

fn observed_status(value: &serde_json::Value) -> String {
    value
        .get("run")
        .and_then(|run| run.get("observed"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown")
        .to_owned()
}

fn unavailable(_socket_path: &std::path::Path) -> AppError {
    AppError::new(
        ErrorCode::CoordinatorUnavailable,
        "coordenador não está acessível neste rebanho",
    )
    .with_hint("execute `sheep up`")
}

fn coordinator_timeout() -> AppError {
    AppError::new(ErrorCode::Timeout, "coordenador não respondeu a tempo").retryable(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_observado_usa_run_observed() {
        let value = serde_json::json!({"run": {"observed": "running"}});
        assert_eq!(observed_status(&value), "running");
        assert_eq!(observed_status(&serde_json::json!({})), "unknown");
    }

    #[test]
    fn indisponibilidade_nao_vaza_detalhe_do_socket() {
        let error = unavailable(std::path::Path::new("/tmp/secret-socket"));
        assert!(!error.message.contains("/tmp/secret"));
    }
}
