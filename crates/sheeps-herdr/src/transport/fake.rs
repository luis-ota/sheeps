//! Transporte determinístico para testes.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::{Mutex, mpsc};

use crate::error::HerdrError;
use crate::transport::Transport;

/// Transporte em memória com filas limitadas e registro dos requests.
#[derive(Debug, Clone)]
pub struct FakeTransport {
    inbound: Arc<Mutex<mpsc::Receiver<Value>>>,
    inbound_tx: mpsc::Sender<Value>,
    outbound_tx: mpsc::UnboundedSender<Value>,
    #[allow(dead_code)]
    outbound_rx: Arc<Mutex<mpsc::UnboundedReceiver<Value>>>,
    sent: Arc<Mutex<Vec<Value>>>,
    closed: Arc<AtomicBool>,
}

impl FakeTransport {
    /// Cria um transporte e seu controlador.
    pub fn new() -> Self {
        Self::with_capacity(64)
    }

    /// Cria um transporte com capacidade explícita.
    pub fn with_capacity(capacity: usize) -> Self {
        let (inbound_tx, inbound) = mpsc::channel(capacity.max(1));
        let (outbound_tx, outbound_rx) = mpsc::unbounded_channel();
        Self {
            inbound: Arc::new(Mutex::new(inbound)),
            inbound_tx,
            outbound_tx,
            outbound_rx: Arc::new(Mutex::new(outbound_rx)),
            sent: Arc::new(Mutex::new(Vec::new())),
            closed: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Injeta uma mensagem do Core.
    pub fn push_inbound(&self, message: Value) {
        self.inbound_tx
            .try_send(message)
            .expect("fila inbound do FakeTransport cheia");
    }

    /// Simula EOF/falha de transporte.
    pub fn fail(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    /// Requests enviados, na ordem.
    pub async fn sent(&self) -> Vec<Value> {
        self.sent.lock().await.clone()
    }
}

impl Default for FakeTransport {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Transport for FakeTransport {
    async fn send(&self, message: Value) -> Result<(), HerdrError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(HerdrError::Transport("transporte fechado".into()));
        }
        self.sent.lock().await.push(message.clone());
        self.outbound_tx
            .send(message)
            .map_err(|_| HerdrError::Transport("saída do FakeTransport fechada".into()))
    }

    async fn recv(&self) -> Result<Value, HerdrError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(HerdrError::Transport("EOF do FakeTransport".into()));
        }
        self.inbound
            .lock()
            .await
            .recv()
            .await
            .ok_or_else(|| HerdrError::Transport("EOF do FakeTransport".into()))
    }

    async fn close(&self) -> Result<(), HerdrError> {
        self.closed.store(true, Ordering::SeqCst);
        Ok(())
    }
}
