//! JSON-RPC 2.0 em JSONL: IDs, correlação e parser com limite de linha.

mod methods;
pub mod wire;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc, oneshot};
use tracing::{debug, warn};

use crate::error::HerdrError;
use crate::transport::Transport;

pub(crate) use methods::*;

/// Mensagem recebida do Core.
#[derive(Debug, Clone)]
pub(crate) enum InboundMessage {
    /// Resposta correlacionada a um request.
    Response {
        /// ID do request.
        id: u64,
        /// Resultado ou erro.
        payload: ResponsePayload,
    },
    /// Notificação sem ID.
    Notification {
        /// Método, por exemplo `event`, `heartbeat` ou `missed`.
        method: String,
        /// Parâmetros JSON.
        params: Value,
    },
}

/// Conteúdo de uma resposta.
#[derive(Debug, Clone)]
pub(crate) enum ResponsePayload {
    /// Resultado de sucesso.
    Result(Value),
    /// Erro JSON-RPC.
    Error(wire::RpcErrorObject),
}

impl InboundMessage {
    pub(crate) fn from_value(value: Value) -> Result<Self, HerdrError> {
        let object = value
            .as_object()
            .ok_or_else(|| HerdrError::Transport("mensagem JSON-RPC não é objeto".into()))?;

        if let Some(method) = object.get("method").and_then(Value::as_str) {
            if object.contains_key("id") {
                return Err(HerdrError::Transport(
                    "notificação JSON-RPC não pode ter id".into(),
                ));
            }
            return Ok(Self::Notification {
                method: method.to_owned(),
                params: object.get("params").cloned().unwrap_or_else(|| json!({})),
            });
        }

        let id = object
            .get("id")
            .and_then(Value::as_u64)
            .ok_or_else(|| HerdrError::Transport("ID JSON-RPC ausente ou inválido".into()))?;
        if let Some(result) = object.get("result") {
            return Ok(Self::Response {
                id,
                payload: ResponsePayload::Result(result.clone()),
            });
        }
        if let Some(error) = object.get("error") {
            let error = serde_json::from_value(error.clone())
                .map_err(|err| HerdrError::Transport(format!("erro JSON-RPC inválido: {err}")))?;
            return Ok(Self::Response {
                id,
                payload: ResponsePayload::Error(error),
            });
        }
        Err(HerdrError::Transport(
            "resposta JSON-RPC sem result ou error".into(),
        ))
    }
}

/// Decoder incremental de JSONL.
///
/// O buffer é limitado antes de fazer parse. Uma linha excessiva aborta a
/// conexão; o protocolo não oferece sincronização segura depois disso.
#[derive(Debug)]
pub(crate) struct JsonLinesDecoder {
    buffer: Vec<u8>,
    messages: std::collections::VecDeque<Value>,
    max_line_bytes: usize,
}

impl JsonLinesDecoder {
    /// Cria um decoder com limite de linha.
    pub(crate) fn new(max_line_bytes: usize) -> Self {
        Self {
            buffer: Vec::new(),
            messages: std::collections::VecDeque::new(),
            max_line_bytes,
        }
    }

    /// Alimenta bytes; as linhas completas ficam disponíveis em `pop`.
    pub(crate) fn push(&mut self, bytes: &[u8]) -> Result<(), HerdrError> {
        self.buffer.extend_from_slice(bytes);
        while let Some(newline) = self.buffer.iter().position(|byte| *byte == b'\n') {
            if newline > self.max_line_bytes {
                return Err(HerdrError::Transport(format!(
                    "linha JSON-RPC excede {} bytes",
                    self.max_line_bytes
                )));
            }
            let mut line: Vec<u8> = self.buffer.drain(..=newline).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let value = serde_json::from_slice(&line)
                .map_err(|err| HerdrError::Transport(format!("JSON-RPC inválido: {err}")))?;
            self.messages.push_back(value);
        }
        if self.buffer.len() > self.max_line_bytes {
            return Err(HerdrError::Transport(format!(
                "linha JSON-RPC excede {} bytes",
                self.max_line_bytes
            )));
        }
        Ok(())
    }

    /// Próxima mensagem completa, se houver.
    pub(crate) fn pop(&mut self) -> Option<Value> {
        self.messages.pop_front()
    }

    /// Finaliza o stream; uma linha sem newline é considerada truncada.
    pub(crate) fn finish(&self) -> Result<(), HerdrError> {
        if self.buffer.is_empty() {
            Ok(())
        } else {
            Err(HerdrError::Transport(
                "linha JSON-RPC truncada no EOF".into(),
            ))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConnectionState {
    Ready,
    Reconciling,
    Ambiguous,
    Lagged,
    Disconnected,
    Closed,
}

struct Pending {
    method: String,
    sender: oneshot::Sender<Result<Value, HerdrError>>,
}

struct RpcInner {
    transport: Arc<dyn Transport>,
    pending: Mutex<HashMap<u64, Pending>>,
    write_lock: Mutex<()>,
    notifications: mpsc::Sender<Value>,
    notification_rx: std::sync::Mutex<Option<mpsc::Receiver<Value>>>,
    state: Mutex<ConnectionState>,
    next_id: AtomicU64,
}

impl std::fmt::Debug for RpcInner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RpcInner")
            .field("next_id", &self.next_id)
            .finish_non_exhaustive()
    }
}

/// Conexão JSON-RPC com reader e writer independentes.
#[derive(Debug, Clone)]
pub(crate) struct RpcConnection {
    inner: Arc<RpcInner>,
}

impl RpcConnection {
    /// Cria a conexão e inicia o reader.
    pub(crate) fn new(transport: Arc<dyn Transport>, notification_capacity: usize) -> Self {
        let (notifications, notification_rx) = mpsc::channel(notification_capacity.max(1));
        let inner = Arc::new(RpcInner {
            transport,
            pending: Mutex::new(HashMap::new()),
            write_lock: Mutex::new(()),
            notifications,
            notification_rx: std::sync::Mutex::new(Some(notification_rx)),
            state: Mutex::new(ConnectionState::Ready),
            next_id: AtomicU64::new(1),
        });
        let connection = Self {
            inner: Arc::clone(&inner),
        };
        tokio::spawn(Self::reader_loop(Arc::clone(&inner)));
        connection
    }

    /// Estado atual, útil para testes e diagnóstico.
    pub(crate) async fn state(&self) -> &'static str {
        match *self.inner.state.lock().await {
            ConnectionState::Ready => "ready",
            ConnectionState::Reconciling => "reconciling",
            ConnectionState::Ambiguous => "ambiguous",
            ConnectionState::Lagged => "lagged",
            ConnectionState::Disconnected => "disconnected",
            ConnectionState::Closed => "closed",
        }
    }

    /// Permite apenas requests seguros durante a reconciliação.
    pub(crate) async fn begin_reconciliation(&self) {
        let mut state = self.inner.state.lock().await;
        if matches!(*state, ConnectionState::Ambiguous | ConnectionState::Lagged) {
            *state = ConnectionState::Reconciling;
        }
    }

    /// Marca a conexão como pronta após um snapshot/leitura autoritativa.
    pub(crate) async fn finish_reconciliation(&self) {
        let mut state = self.inner.state.lock().await;
        if *state == ConnectionState::Reconciling {
            *state = ConnectionState::Ready;
        }
    }

    /// Assume resultado incerto e impede novos requests até reconciliar.
    pub(crate) async fn mark_ambiguous(&self) {
        let mut state = self.inner.state.lock().await;
        if !matches!(
            *state,
            ConnectionState::Closed | ConnectionState::Disconnected
        ) {
            *state = ConnectionState::Ambiguous;
        }
    }

    /// Recebe o canal de notificações. Só pode ser feito uma vez.
    pub(crate) fn take_notifications(&self) -> Option<mpsc::Receiver<Value>> {
        self.inner
            .notification_rx
            .lock()
            .expect("notification receiver lock envenenado")
            .take()
    }

    /// Executa um request sem retry cego.
    pub(crate) async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, HerdrError> {
        let safe = is_safe(method);
        {
            let state = *self.inner.state.lock().await;
            match state {
                ConnectionState::Ready => {}
                ConnectionState::Reconciling if safe => {}
                ConnectionState::Reconciling => {
                    return Err(HerdrError::ReconcileRequired(
                        "conexão em reconciliação".into(),
                    ));
                }
                ConnectionState::Ambiguous | ConnectionState::Lagged => {
                    return Err(HerdrError::ReconcileRequired(
                        "resultado de operação anterior é incerto".into(),
                    ));
                }
                ConnectionState::Disconnected | ConnectionState::Closed => {
                    return Err(HerdrError::Transport("conexão fechada".into()));
                }
            }
        }

        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        self.inner.pending.lock().await.insert(
            id,
            Pending {
                method: method.to_owned(),
                sender,
            },
        );

        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });

        let result = tokio::time::timeout(timeout, async {
            let _writer = self.inner.write_lock.lock().await;
            self.inner.transport.send(request).await?;
            drop(_writer);
            receiver.await.map_err(|_| {
                HerdrError::Transport("reader JSON-RPC encerrou antes da resposta".into())
            })?
        })
        .await;

        match result {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(err)) => {
                self.inner.pending.lock().await.remove(&id);
                if matches!(err, HerdrError::Transport(_)) {
                    self.mark_ambiguous().await;
                }
                Err(err)
            }
            Err(_) => {
                self.inner.pending.lock().await.remove(&id);
                self.mark_ambiguous().await;
                Err(HerdrError::Timeout {
                    method: method.to_owned(),
                    request_id: id,
                })
            }
        }
    }

    /// Fecha somente o subprocesso/transporte, nunca o servidor Core.
    pub(crate) async fn close(&self) {
        *self.inner.state.lock().await = ConnectionState::Closed;
        let pending = std::mem::take(&mut *self.inner.pending.lock().await);
        for (id, request) in pending {
            let _ = request.sender.send(Err(HerdrError::Transport(
                "conexão JSON-RPC fechada".into(),
            )));
            debug!(request_id = id, method = %request.method, "request encerrado no close");
        }
        let _ = self.inner.transport.close().await;
    }

    async fn reader_loop(inner: Arc<RpcInner>) {
        loop {
            if *inner.state.lock().await == ConnectionState::Closed {
                break;
            }
            let value = match inner.transport.recv().await {
                Ok(value) => value,
                Err(err) => {
                    Self::handle_transport_failure(&inner, err).await;
                    break;
                }
            };
            let message = match InboundMessage::from_value(value) {
                Ok(message) => message,
                Err(err) => {
                    Self::handle_transport_failure(&inner, err).await;
                    break;
                }
            };
            match message {
                InboundMessage::Response { id, payload } => {
                    let pending = inner.pending.lock().await.remove(&id);
                    let Some(pending) = pending else {
                        debug!(request_id = id, "resposta para ID desconhecido ignorada");
                        continue;
                    };
                    let result = match payload {
                        ResponsePayload::Result(value) => Ok(value),
                        ResponsePayload::Error(error) => {
                            let data = error.data.unwrap_or(wire::ErrorData {
                                kind: None,
                                hint: None,
                            });
                            Err(HerdrError::Rpc {
                                code: error.code,
                                kind: data.kind.unwrap_or_else(|| "unknown".into()),
                                message: error.message,
                                hint: data.hint,
                                request_id: id,
                            })
                        }
                    };
                    let _ = pending.sender.send(result);
                }
                InboundMessage::Notification { method, params } => {
                    if let Err(_err) = inner.notifications.try_send(params) {
                        warn!(%method, "fila de notificações cheia; reconciliação necessária");
                        *inner.state.lock().await = ConnectionState::Lagged;
                        Self::fail_pending(
                            &inner,
                            HerdrError::ReconcileRequired(
                                "fila de notificações excedeu a capacidade".into(),
                            ),
                        )
                        .await;
                        let _ = inner.transport.close().await;
                        break;
                    }
                }
            }
        }
    }

    async fn handle_transport_failure(inner: &Arc<RpcInner>, err: HerdrError) {
        let had_pending = !inner.pending.lock().await.is_empty();
        *inner.state.lock().await = if had_pending {
            ConnectionState::Ambiguous
        } else {
            ConnectionState::Disconnected
        };
        let failure = if had_pending {
            HerdrError::AmbiguousOperation {
                method: "inflight".into(),
                request_id: 0,
            }
        } else {
            err
        };
        Self::fail_pending(inner, failure).await;
    }

    async fn fail_pending(inner: &Arc<RpcInner>, err: HerdrError) {
        let pending = std::mem::take(&mut *inner.pending.lock().await);
        for (id, request) in pending {
            let failure = match &err {
                HerdrError::ReconcileRequired(reason) => HerdrError::ReconcileRequired(format!(
                    "{reason} (request {id}, {})",
                    request.method
                )),
                HerdrError::AmbiguousOperation { .. } => HerdrError::AmbiguousOperation {
                    method: request.method.clone(),
                    request_id: id,
                },
                _ => err.clone(),
            };
            let _ = request.sender.send(Err(failure));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::fake::FakeTransport;
    use serde_json::json;

    #[test]
    fn decoder_aceita_fragmentos_multiplas_linhas_e_utf8() {
        let mut decoder = JsonLinesDecoder::new(1024);
        // "ç" (U+00E7) dividido entre dois pushes: o split é por linha, não por UTF-8.
        decoder.push(b"{\"a\":\"\xc3").unwrap();
        assert!(decoder.pop().is_none());
        decoder.push(b"\xa7\"}\n{\"b\":2}\r\n").unwrap();
        let first = decoder.pop().unwrap();
        let second = decoder.pop().unwrap();
        assert_eq!(first["a"], "ç");
        assert_eq!(second["b"], 2);
        assert!(decoder.pop().is_none());
        decoder.finish().unwrap();
    }

    #[test]
    fn decoder_rejeita_linha_oversized_json_invalido_e_eof_truncado() {
        let mut decoder = JsonLinesDecoder::new(8);
        assert!(matches!(
            decoder.push(b"123456789\n"),
            Err(HerdrError::Transport(message)) if message.contains("excede")
        ));

        let mut decoder = JsonLinesDecoder::new(32);
        assert!(matches!(
            decoder.push(b"not-json\n"),
            Err(HerdrError::Transport(_))
        ));

        let mut decoder = JsonLinesDecoder::new(32);
        decoder.push(b"{}").unwrap();
        assert!(matches!(
            decoder.finish(),
            Err(HerdrError::Transport(message)) if message.contains("truncada")
        ));
    }

    async fn wait_sent(transport: &FakeTransport, expected: usize) -> Vec<Value> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let sent = transport.sent().await;
                if sent.len() >= expected {
                    break sent;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("requests enviados a tempo")
    }

    fn request_id(sent: &[Value], method: &str) -> u64 {
        sent.iter()
            .find(|message| message["method"] == method)
            .and_then(|message| message["id"].as_u64())
            .expect("request enviado com id")
    }

    #[tokio::test]
    async fn respostas_fora_de_ordem_e_notificacoes_intercaladas() {
        let transport = FakeTransport::new();
        let transport_ref: Arc<dyn Transport> = Arc::new(transport.clone());
        let connection = RpcConnection::new(transport_ref, 8);
        let mut notifications = connection.take_notifications().unwrap();

        let first = tokio::spawn({
            let connection = connection.clone();
            async move {
                connection
                    .request("terminal.get", json!({}), Duration::from_secs(5))
                    .await
            }
        });
        let second = tokio::spawn({
            let connection = connection.clone();
            async move {
                connection
                    .request("terminal.list", json!({}), Duration::from_secs(5))
                    .await
            }
        });

        let sent = wait_sent(&transport, 2).await;
        let get_id = request_id(&sent, "terminal.get");
        let list_id = request_id(&sent, "terminal.list");

        transport.push_inbound(json!({
            "jsonrpc":"2.0","method":"event","params":{"seq":1}
        }));
        let mut responses = vec![
            (get_id, json!({"first":true})),
            (list_id, json!({"second":true})),
        ];
        responses.sort_by_key(|(id, _)| std::cmp::Reverse(*id));
        for (id, result) in responses {
            transport.push_inbound(json!({"jsonrpc":"2.0","id":id,"result":result}));
        }

        assert_eq!(first.await.unwrap().unwrap()["first"], true);
        assert_eq!(second.await.unwrap().unwrap()["second"], true);
        assert_eq!(notifications.recv().await.unwrap()["seq"], 1);
        connection.close().await;
    }

    #[tokio::test]
    async fn id_desconhecido_e_ignorado() {
        let transport = FakeTransport::new();
        let transport_ref: Arc<dyn Transport> = Arc::new(transport.clone());
        let connection = RpcConnection::new(transport_ref, 8);

        transport.push_inbound(json!({"jsonrpc":"2.0","id":99,"result":{}}));
        let request = {
            let connection = connection.clone();
            tokio::spawn(async move {
                connection
                    .request("terminal.list", json!({}), Duration::from_secs(5))
                    .await
            })
        };

        let sent = wait_sent(&transport, 1).await;
        let id = request_id(&sent, "terminal.list");
        transport.push_inbound(json!({"jsonrpc":"2.0","id":id,"result":{"ok":true}}));
        let result = request.await.unwrap().unwrap();
        assert_eq!(result["ok"], true);
        connection.close().await;
    }

    #[tokio::test]
    async fn timeout_nao_repite_request_nao_idempotente() {
        let transport = FakeTransport::new();
        let transport_ref: Arc<dyn Transport> = Arc::new(transport.clone());
        let connection = RpcConnection::new(transport_ref, 8);
        let err = connection
            .request(
                "terminal.send",
                json!({"terminal":"t1","text":"oi"}),
                Duration::from_millis(10),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, HerdrError::Timeout { .. }));
        assert_eq!(connection.state().await, "ambiguous");
        assert_eq!(transport.sent().await.len(), 1);
        assert!(matches!(
            connection
                .request("terminal.send", json!({}), Duration::from_secs(1))
                .await,
            Err(HerdrError::ReconcileRequired(_))
        ));
        connection.close().await;
    }

    #[tokio::test]
    async fn erro_preserva_kind_hint_e_request_id() {
        let transport = FakeTransport::new();
        let transport_ref: Arc<dyn Transport> = Arc::new(transport.clone());
        let connection = RpcConnection::new(transport_ref, 8);
        let request = {
            let connection = connection.clone();
            tokio::spawn(async move {
                connection
                    .request("terminal.send", json!({}), Duration::from_secs(5))
                    .await
            })
        };

        let sent = wait_sent(&transport, 1).await;
        let id = request_id(&sent, "terminal.send");
        transport.push_inbound(json!({
            "jsonrpc":"2.0","id":id,"error":{
                "code":-32000,"message":"livre","data":{"kind":"blocked","hint":"humano"}
            }
        }));

        match request.await.unwrap().unwrap_err() {
            HerdrError::Rpc {
                code,
                kind,
                hint,
                request_id,
                ..
            } => {
                assert_eq!(code, -32000);
                assert_eq!(kind, "blocked");
                assert_eq!(hint.as_deref(), Some("humano"));
                assert_eq!(request_id, id);
            }
            other => panic!("erro inesperado: {other:?}"),
        }
        connection.close().await;
    }
}
