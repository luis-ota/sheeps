//! JSON-RPC 2.0 over JSONL: IDs, correlation and a parser with a line limit.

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

/// Message received from the Core.
#[derive(Debug, Clone)]
pub(crate) enum InboundMessage {
    /// Response correlated to a request.
    Response {
        /// Request ID.
        id: u64,
        /// Result or error.
        payload: ResponsePayload,
    },
    /// Notification without ID.
    Notification {
        /// Method, for example `event`, `heartbeat` or `missed`.
        method: String,
        /// JSON parameters.
        params: Value,
    },
}

/// Content of a response.
#[derive(Debug, Clone)]
pub(crate) enum ResponsePayload {
    /// Success result.
    Result(Value),
    /// JSON-RPC error.
    Error(wire::RpcErrorObject),
}

impl InboundMessage {
    pub(crate) fn from_value(value: Value) -> Result<Self, HerdrError> {
        let object = value
            .as_object()
            .ok_or_else(|| HerdrError::Transport("JSON-RPC message is not an object".into()))?;

        if let Some(method) = object.get("method").and_then(Value::as_str) {
            if object.contains_key("id") {
                return Err(HerdrError::Transport(
                    "JSON-RPC notification cannot have an id".into(),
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
            .ok_or_else(|| HerdrError::Transport("JSON-RPC ID missing or invalid".into()))?;
        if let Some(result) = object.get("result") {
            return Ok(Self::Response {
                id,
                payload: ResponsePayload::Result(result.clone()),
            });
        }
        if let Some(error) = object.get("error") {
            let error = serde_json::from_value(error.clone())
                .map_err(|err| HerdrError::Transport(format!("invalid JSON-RPC error: {err}")))?;
            return Ok(Self::Response {
                id,
                payload: ResponsePayload::Error(error),
            });
        }
        Err(HerdrError::Transport(
            "JSON-RPC response without result or error".into(),
        ))
    }
}

/// Incremental JSONL decoder.
///
/// The buffer is bounded before parsing. An oversized line aborts the
/// connection; the protocol offers no safe resynchronization after that.
#[derive(Debug)]
pub(crate) struct JsonLinesDecoder {
    buffer: Vec<u8>,
    messages: std::collections::VecDeque<Value>,
    max_line_bytes: usize,
}

impl JsonLinesDecoder {
    /// Creates a decoder with a line limit.
    pub(crate) fn new(max_line_bytes: usize) -> Self {
        Self {
            buffer: Vec::new(),
            messages: std::collections::VecDeque::new(),
            max_line_bytes,
        }
    }

    /// Feeds bytes; complete lines become available in `pop`.
    pub(crate) fn push(&mut self, bytes: &[u8]) -> Result<(), HerdrError> {
        self.buffer.extend_from_slice(bytes);
        while let Some(newline) = self.buffer.iter().position(|byte| *byte == b'\n') {
            if newline > self.max_line_bytes {
                return Err(HerdrError::Transport(format!(
                    "JSON-RPC line exceeds {} bytes",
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
                .map_err(|err| HerdrError::Transport(format!("invalid JSON-RPC: {err}")))?;
            self.messages.push_back(value);
        }
        if self.buffer.len() > self.max_line_bytes {
            return Err(HerdrError::Transport(format!(
                "JSON-RPC line exceeds {} bytes",
                self.max_line_bytes
            )));
        }
        Ok(())
    }

    /// Next complete message, if any.
    pub(crate) fn pop(&mut self) -> Option<Value> {
        self.messages.pop_front()
    }

    /// Ends the stream; a line without a newline is considered truncated.
    pub(crate) fn finish(&self) -> Result<(), HerdrError> {
        if self.buffer.is_empty() {
            Ok(())
        } else {
            Err(HerdrError::Transport(
                "JSON-RPC line truncated at EOF".into(),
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

/// Notification forwarded from the RPC reader to the event subscriber.
#[derive(Debug, Clone)]
pub(crate) struct RpcNotification {
    /// JSON-RPC notification method (`event`, `heartbeat`, `missed`, ...).
    pub(crate) method: String,
    /// JSON-RPC notification parameters.
    pub(crate) params: Value,
}

struct RpcInner {
    transport: Arc<dyn Transport>,
    pending: Mutex<HashMap<u64, Pending>>,
    write_lock: Mutex<()>,
    notifications: mpsc::Sender<RpcNotification>,
    notification_rx: std::sync::Mutex<Option<mpsc::Receiver<RpcNotification>>>,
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

/// JSON-RPC connection with independent reader and writer.
#[derive(Debug, Clone)]
pub(crate) struct RpcConnection {
    inner: Arc<RpcInner>,
}

impl RpcConnection {
    /// Creates the connection and starts the reader.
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

    /// Current state, useful for tests and diagnostics.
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

    /// Allows only safe requests during reconciliation.
    pub(crate) async fn begin_reconciliation(&self) {
        let mut state = self.inner.state.lock().await;
        if matches!(*state, ConnectionState::Ambiguous | ConnectionState::Lagged) {
            *state = ConnectionState::Reconciling;
        }
    }

    /// Marks the connection ready after a snapshot/authoritative read.
    pub(crate) async fn finish_reconciliation(&self) {
        let mut state = self.inner.state.lock().await;
        if *state == ConnectionState::Reconciling {
            *state = ConnectionState::Ready;
        }
    }

    /// Assumes an uncertain result and blocks new requests until reconciled.
    pub(crate) async fn mark_ambiguous(&self) {
        let mut state = self.inner.state.lock().await;
        if !matches!(
            *state,
            ConnectionState::Closed | ConnectionState::Disconnected
        ) {
            *state = ConnectionState::Ambiguous;
        }
    }

    /// Takes the notifications channel. Can only be done once.
    pub(crate) fn take_notifications(&self) -> Option<mpsc::Receiver<RpcNotification>> {
        self.inner
            .notification_rx
            .lock()
            .expect("notification receiver lock poisoned")
            .take()
    }

    /// Executes a request without blind retry.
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
                        "connection under reconciliation".into(),
                    ));
                }
                ConnectionState::Ambiguous | ConnectionState::Lagged => {
                    return Err(HerdrError::ReconcileRequired(
                        "result of a previous operation is uncertain".into(),
                    ));
                }
                ConnectionState::Disconnected | ConnectionState::Closed => {
                    return Err(HerdrError::Transport("connection closed".into()));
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
                HerdrError::Transport("JSON-RPC reader ended before the response".into())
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

    /// Closes only the subprocess/transport, never the Core server.
    pub(crate) async fn close(&self) {
        *self.inner.state.lock().await = ConnectionState::Closed;
        let pending = std::mem::take(&mut *self.inner.pending.lock().await);
        for (id, request) in pending {
            let _ = request.sender.send(Err(HerdrError::Transport(
                "JSON-RPC connection closed".into(),
            )));
            debug!(request_id = id, method = %request.method, "request ended on close");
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
                        debug!(request_id = id, "response for unknown ID ignored");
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
                    match inner
                        .notifications
                        .try_send(RpcNotification { method, params })
                    {
                        Ok(()) => {}
                        Err(mpsc::error::TrySendError::Closed(_)) => {
                            debug!("notification dropped; no active subscriber");
                        }
                        Err(mpsc::error::TrySendError::Full(notification)) => {
                            warn!(
                                method = %notification.method,
                                "notification queue full; reconciliation required"
                            );
                            *inner.state.lock().await = ConnectionState::Lagged;
                            Self::fail_pending(
                                &inner,
                                HerdrError::ReconcileRequired(
                                    "notification queue exceeded its capacity".into(),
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
    }

    async fn handle_transport_failure(inner: &Arc<RpcInner>, err: HerdrError) {
        let mut state = inner.state.lock().await;
        if *state == ConnectionState::Closed {
            return;
        }
        let had_pending = !inner.pending.lock().await.is_empty();
        *state = if had_pending {
            ConnectionState::Ambiguous
        } else {
            ConnectionState::Disconnected
        };
        drop(state);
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
    fn decoder_accepts_fragments_multiple_lines_and_utf8() {
        let mut decoder = JsonLinesDecoder::new(1024);
        // "ç" (U+00E7) split between two pushes: the split is per line, not per UTF-8.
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
    fn decoder_rejects_oversized_line_invalid_json_and_truncated_eof() {
        let mut decoder = JsonLinesDecoder::new(8);
        assert!(matches!(
            decoder.push(b"123456789\n"),
            Err(HerdrError::Transport(message)) if message.contains("exceeds")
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
            Err(HerdrError::Transport(message)) if message.contains("truncated")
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
        .expect("requests sent in time")
    }

    fn request_id(sent: &[Value], method: &str) -> u64 {
        sent.iter()
            .find(|message| message["method"] == method)
            .and_then(|message| message["id"].as_u64())
            .expect("request sent with id")
    }

    #[tokio::test]
    async fn out_of_order_responses_and_interleaved_notifications() {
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
        let notification = notifications.recv().await.unwrap();
        assert_eq!(notification.method, "event");
        assert_eq!(notification.params["seq"], 1);
        connection.close().await;
    }

    #[tokio::test]
    async fn unknown_id_is_ignored() {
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
    async fn timeout_does_not_repeat_non_idempotent_request() {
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
    async fn error_preserves_kind_hint_and_request_id() {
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
                "code":-32000,"message":"free","data":{"kind":"blocked","hint":"human"}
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
                assert_eq!(hint.as_deref(), Some("human"));
                assert_eq!(request_id, id);
            }
            other => panic!("unexpected error: {other:?}"),
        }
        connection.close().await;
    }

    #[tokio::test]
    async fn dropped_notification_receiver_does_not_close_connection() {
        let transport = FakeTransport::new();
        let transport_ref: Arc<dyn Transport> = Arc::new(transport.clone());
        let connection = RpcConnection::new(transport_ref, 1);
        drop(connection.take_notifications());

        transport.push_inbound(json!({
            "jsonrpc": "2.0",
            "method": "event",
            "params": {"seq": 1}
        }));
        transport.push_inbound(json!({
            "jsonrpc": "2.0",
            "method": "heartbeat",
            "params": {"seq": 2}
        }));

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
        transport.push_inbound(json!({"jsonrpc": "2.0", "id": id, "result": {"ok": true}}));
        let result = request.await.unwrap().unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(connection.state().await, "ready");
        connection.close().await;
    }

    #[tokio::test]
    async fn full_notification_queue_marks_connection_lagged() {
        let transport = FakeTransport::new();
        let transport_ref: Arc<dyn Transport> = Arc::new(transport.clone());
        let connection = RpcConnection::new(transport_ref, 1);
        let _notifications = connection.take_notifications().unwrap();

        transport.push_inbound(json!({
            "jsonrpc": "2.0",
            "method": "event",
            "params": {"seq": 1}
        }));
        transport.push_inbound(json!({
            "jsonrpc": "2.0",
            "method": "event",
            "params": {"seq": 2}
        }));

        tokio::time::timeout(Duration::from_secs(5), async {
            while connection.state().await != "lagged" {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("connection should transition to lagged");
        connection.close().await;
    }

    #[tokio::test]
    async fn close_preserves_closed_state_on_transport_eof() {
        let transport = FakeTransport::new();
        let transport_ref: Arc<dyn Transport> = Arc::new(transport.clone());
        let connection = RpcConnection::new(transport_ref, 8);
        connection.close().await;
        tokio::task::yield_now().await;
        assert_eq!(connection.state().await, "closed");
    }
}
