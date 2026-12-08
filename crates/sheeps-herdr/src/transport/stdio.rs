//! `hc connect` subprocess with JSONL over stdin/stdout.
//!
//! `stderr` is drained in a separate task and only counted; it is never
//! mixed into the protocol nor recorded as content.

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
use crate::rpc::JsonLinesDecoder;
use crate::transport::Transport;

/// Plain JSONL transport over `hc connect`.
#[derive(Debug)]
pub struct StdioTransport {
    child: StdMutex<Option<Child>>,
    stdin: Mutex<Option<tokio::process::ChildStdin>>,
    stdout: Mutex<Option<tokio::process::ChildStdout>>,
    decoder: Mutex<JsonLinesDecoder>,
    stderr_bytes: Arc<AtomicU64>,
}

impl StdioTransport {
    /// Starts `hc connect`. The process environment is inherited and then
    /// overridden by the explicit options.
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
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command
            .spawn()
            .map_err(|err| HerdrError::Unavailable(format!("could not start hc: {err}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| HerdrError::Internal("hc connect did not expose stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| HerdrError::Internal("hc connect did not expose stdout".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| HerdrError::Internal("hc connect did not expose stderr".into()))?;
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
            decoder: Mutex::new(JsonLinesDecoder::new(max_line_bytes)),
            stderr_bytes,
        })
    }

    /// Number of stderr bytes drained, without revealing content.
    pub fn stderr_bytes(&self) -> u64 {
        self.stderr_bytes.load(Ordering::Relaxed)
    }
}

impl Drop for StdioTransport {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.lock().expect("child lock poisoned").take() {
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
            .ok_or_else(|| HerdrError::Transport("hc connect stdin closed".into()))?;
        let mut bytes = serde_json::to_vec(&message)
            .map_err(|err| HerdrError::Internal(format!("serialize JSON-RPC: {err}")))?;
        bytes.push(b'\n');
        stdin
            .write_all(&bytes)
            .await
            .map_err(|err| HerdrError::Transport(format!("write to hc connect: {err}")))?;
        stdin
            .flush()
            .await
            .map_err(|err| HerdrError::Transport(format!("flush to hc connect: {err}")))?;
        Ok(())
    }

    async fn recv(&self) -> Result<Value, HerdrError> {
        let mut stdout = self.stdout.lock().await;
        let stdout = stdout
            .as_mut()
            .ok_or_else(|| HerdrError::Transport("hc connect stdout closed".into()))?;
        let mut decoder = self.decoder.lock().await;
        loop {
            if let Some(message) = decoder.pop() {
                return Ok(message);
            }
            let mut chunk = [0_u8; 8192];
            let read = stdout
                .read(&mut chunk)
                .await
                .map_err(|err| HerdrError::Transport(format!("hc connect read: {err}")))?;
            if read == 0 {
                decoder.finish()?;
                return Err(HerdrError::Transport("hc connect ended (EOF)".into()));
            }
            decoder.push(&chunk[..read])?;
        }
    }

    async fn close(&self) -> Result<(), HerdrError> {
        if let Ok(mut stdin) =
            tokio::time::timeout(Duration::from_millis(200), self.stdin.lock()).await
        {
            *stdin = None;
        }
        let child = self.child.lock().expect("child lock poisoned").take();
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
        if let Ok(mut stdout) =
            tokio::time::timeout(Duration::from_millis(200), self.stdout.lock()).await
        {
            *stdout = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn close_does_not_deadlock_when_recv_holds_stdout() {
        let transport = Arc::new(
            StdioTransport::spawn(
                Path::new("sh"),
                &[OsString::from("-c"), OsString::from("sleep 10")],
                &BTreeMap::new(),
                4096,
            )
            .expect("spawn sh"),
        );

        let reader = Arc::clone(&transport);
        let recv_task = tokio::spawn(async move { reader.recv().await });
        tokio::time::sleep(Duration::from_millis(50)).await;

        tokio::time::timeout(Duration::from_secs(3), transport.close())
            .await
            .expect("close must not deadlock while recv holds stdout")
            .expect("close succeeds");

        let _ = tokio::time::timeout(Duration::from_secs(2), recv_task).await;
    }
}
