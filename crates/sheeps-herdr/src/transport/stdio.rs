//! Subprocesso `hc connect` com JSONL em stdin/stdout.
//!
//! `stderr` é drenado em uma tarefa separada e apenas contado; nunca é
//! misturado ao protocolo nem registrado como conteúdo.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use crate::error::HerdrError;
use crate::transport::Transport;

/// Transporte plain JSONL sobre `hc connect`.
#[derive(Debug)]
pub struct StdioTransport {
    child: StdMutex<Option<Child>>,
    stdin: Mutex<Option<tokio::process::ChildStdin>>,
    stdout: Mutex<Option<tokio::process::ChildStdout>>,
    read_buffer: Mutex<Vec<u8>>,
    max_line_bytes: usize,
    stderr_bytes: Arc<AtomicU64>,
}

impl StdioTransport {
    /// Inicia `hc connect`. O ambiente do processo é herdado e depois
    /// sobrescrito pelas opções explícitas.
    pub fn spawn(
        program: &Path,
        args: &[OsString],
        environment: &BTreeMap<String, String>,
        max_line_bytes: usize,
    ) -> Result<Self, HerdrError> {
        let mut command = Command::new(program);
        command
            .args(args)
            .envs(environment)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|err| HerdrError::Unavailable(format!("não foi possível iniciar hc: {err}")))?;
        let stdin = child.stdin.take().ok_or_else(|| {
            HerdrError::Internal("hc connect não expôs stdin".into())
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            HerdrError::Internal("hc connect não expôs stdout".into())
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            HerdrError::Internal("hc connect não expôs stderr".into())
        })?;
        let stderr_bytes = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&stderr_bytes);
        tokio::spawn(async move {
            let mut stderr = stderr;
            let mut buffer = [0_u8; 8192];
            loop {
                match stderr.read(&mut buffer).await {
                    Ok(0) => break,
                    Ok(read) => {
                        counter.fetch_add(read as u64, Ordering::Relaxed);
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            child: StdMutex::new(Some(child)),
            stdin: Mutex::new(Some(stdin)),
            stdout: Mutex::new(Some(stdout)),
            read_buffer: Mutex::new(Vec::new()),
            max_line_bytes,
            stderr_bytes,
        })
    }

    /// Quantidade de bytes de stderr drenados, sem revelar conteúdo.
    pub fn stderr_bytes(&self) -> u64 {
        self.stderr_bytes.load(Ordering::Relaxed)
    }
}

impl Drop for StdioTransport {
    fn drop(&mut self) {
        if let Some(mut child) = self
            .child
            .lock()
            .expect("child lock envenenado")
            .take()
        {
            let _ = child.start_kill();
        }
    }
}

#[async_trait]
impl Transport for StdioTransport {
    async fn send(&self, message: Value) -> Result<(), HerdrError> {
        let mut stdin = self.stdin.lock().await;
        let stdin = stdin
            .as_mut()
            .ok_or_else(|| HerdrError::Transport("stdin de hc connect fechado".into()))?;
        let mut bytes = serde_json::to_vec(&message)
            .map_err(|err| HerdrError::Internal(format!("serializar JSON-RPC: {err}")))?;
        bytes.push(b'\n');
        stdin
            .write_all(&bytes)
            .await
            .map_err(|err| HerdrError::Transport(format!("escrita em hc connect: {err}")))?;
        stdin
            .flush()
            .await
            .map_err(|err| HerdrError::Transport(format!("flush em hc connect: {err}")))?;
        Ok(())
    }

    async fn recv(&self) -> Result<Value, HerdrError> {
        let mut stdout = self.stdout.lock().await;
        let stdout = stdout
            .as_mut()
            .ok_or_else(|| HerdrError::Transport("stdout de hc connect fechado".into()))?;
        let mut read_buffer = self.read_buffer.lock().await;
        loop {
            if let Some(newline) = read_buffer.iter().position(|byte| *byte == b'\n') {
                if newline > self.max_line_bytes {
                    return Err(HerdrError::Transport(format!(
                        "linha JSON-RPC excede {} bytes",
                        self.max_line_bytes
                    )));
                }
                let mut line: Vec<u8> = read_buffer.drain(..=newline).collect();
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                return serde_json::from_slice(&line)
                    .map_err(|err| HerdrError::Transport(format!("JSON-RPC inválido: {err}")));
            }
            if read_buffer.len() > self.max_line_bytes {
                return Err(HerdrError::Transport(format!(
                    "linha JSON-RPC excede {} bytes",
                    self.max_line_bytes
                )));
            }
            let mut chunk = [0_u8; 8192];
            let read = stdout
                .read(&mut chunk)
                .await
                .map_err(|err| HerdrError::Transport(format!("leitura de hc connect: {err}")))?;
            if read == 0 {
                return Err(HerdrError::Transport(if read_buffer.is_empty() {
                    "hc connect encerrou (EOF)".into()
                } else {
                    "hc connect encerrou com linha JSON-RPC truncada".into()
                }));
            }
            read_buffer.extend_from_slice(&chunk[..read]);
        }
    }

    async fn close(&self) -> Result<(), HerdrError> {
        *self.stdin.lock().await = None;
        let child = self
            .child
            .lock()
            .expect("child lock envenenado")
            .take();
        if let Some(mut child) = child {
            let _ = child.start_kill();
            if tokio::time::timeout(Duration::from_secs(2), child.wait())
                .await
                .is_err()
            {
                let _ = child.kill().await;
                let _ = child.wait().await;
            }
        }
        *self.stdout.lock().await = None;
        Ok(())
    }
}
