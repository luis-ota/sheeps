//! High-level client over `hc connect`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, RwLock as StdRwLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::{Mutex, RwLock};
use tracing::warn;

use crate::HerdrPort;
use crate::attach::{AttachMode, AttachPlan};
use crate::cancel::{needs_kill, plan_tree};
use crate::capabilities::{HerdrCapabilities, PROTOCOL_GENERATION, ValidationMode};
use crate::error::HerdrError;
use crate::events::{
    EventSubscription, hello_to_capabilities, snapshot_from_wire, terminal_from_wire,
    terminal_ref_from_address,
};
use crate::model::{
    CancelOutcome, CancelPolicy, ChildrenMode, EventFilter, InterruptEffect, InterruptOutcome,
    LabelPatch, ReadRequest, RunOwnership, SHEEPS_MARKER, SPAWN_LABEL, SendOutcome, SendRequest,
    SpawnRequest, TerminalFilter, TerminalRead, TerminalRecord, TerminalRef, TerminalSnapshot,
    TerminalState, WaitOutcome, WaitRequest, ensure_no_ownership_conflict,
};
use crate::rpc::wire;
use crate::rpc::{
    EVENTS_SUBSCRIBE, HELLO, MACHINE_LIST, RpcConnection, TERMINAL_GET, TERMINAL_INTERRUPT,
    TERMINAL_KEEP, TERMINAL_KILL, TERMINAL_LABEL, TERMINAL_LIST, TERMINAL_READ, TERMINAL_RESIZE,
    TERMINAL_RUN, TERMINAL_SEND, TERMINAL_WAIT,
};
use crate::transport::Transport;
use crate::transport::stdio::StdioTransport;

/// Client and subscriber configuration.
#[derive(Debug, Clone)]
pub struct HerdrConfig {
    /// `hc` executable.
    pub hc_program: PathBuf,
    /// Session passed to `hc connect --session` and `HC_SESSION`.
    pub session: Option<String>,
    /// Additional environment inherited by the subprocess.
    pub environment: BTreeMap<String, String>,
    /// Timeout of each JSON-RPC request.
    pub request_timeout: Duration,
    /// Limit of one JSON-RPC line.
    pub max_line_bytes: usize,
    /// Version policy.
    pub validation_mode: ValidationMode,
    /// Capacity of the consumer's event queue.
    pub event_capacity: usize,
    /// Deadline without notifications before considering the heartbeat late.
    pub heartbeat_timeout: Duration,
    /// Initial subscriber reconnection backoff.
    pub reconnect_backoff: Duration,
}

impl Default for HerdrConfig {
    fn default() -> Self {
        Self {
            hc_program: PathBuf::from("hc"),
            session: std::env::var_os("HC_SESSION")
                .map(|value| value.to_string_lossy().into_owned()),
            environment: BTreeMap::new(),
            request_timeout: Duration::from_secs(30),
            max_line_bytes: 8 * 1024 * 1024,
            validation_mode: ValidationMode::Compatible,
            event_capacity: 256,
            heartbeat_timeout: Duration::from_secs(20),
            reconnect_backoff: Duration::from_secs(1),
        }
    }
}

impl HerdrConfig {
    pub(crate) fn connect_args(&self) -> Vec<OsString> {
        let mut args = vec![OsString::from("connect"), OsString::from("--json")];
        if let Some(session) = &self.session {
            args.push(OsString::from("--session"));
            args.push(OsString::from(session));
        }
        args
    }

    pub(crate) fn connect_environment(&self) -> BTreeMap<String, String> {
        let mut environment = self.environment.clone();
        if let Some(session) = &self.session {
            environment.insert("HC_SESSION".into(), session.clone());
        }
        environment
    }
}

/// Real client of `herdr-core`.
#[derive(Debug)]
pub struct HerdrClient {
    config: HerdrConfig,
    connection: RwLock<Option<Arc<RpcConnection>>>,
    capabilities: StdRwLock<Option<HerdrCapabilities>>,
    aliases: StdRwLock<BTreeMap<String, String>>,
    terminal_locks: Mutex<HashMap<TerminalRef, Arc<Mutex<()>>>>,
    connect_lock: Mutex<()>,
}

impl HerdrClient {
    /// Creates a client with a lazy connection.
    pub fn new(config: HerdrConfig) -> Self {
        Self {
            config,
            connection: RwLock::new(None),
            capabilities: StdRwLock::new(None),
            aliases: StdRwLock::new(BTreeMap::new()),
            terminal_locks: Mutex::new(HashMap::new()),
            connect_lock: Mutex::new(()),
        }
    }

    /// Creates a client already connected to an injected transport.
    ///
    /// Used by contract tests; does not start `hc`.
    pub async fn connect_with(
        config: HerdrConfig,
        transport: Arc<dyn Transport>,
    ) -> Result<Self, HerdrError> {
        let connection = RpcConnection::new(transport, config.event_capacity);
        let (capabilities, aliases) = Self::handshake(&connection, &config).await?;
        let client = Self::new(config);
        *client.connection.write().await = Some(Arc::new(connection));
        *client.capabilities.write().expect("capabilities lock") = Some(capabilities);
        *client.aliases.write().expect("aliases lock") = aliases;
        Ok(client)
    }

    /// Opens `hc connect`, performs `hello` and validates capabilities.
    pub async fn connect(&self) -> Result<HerdrCapabilities, HerdrError> {
        let _connect_guard = self.connect_lock.lock().await;
        if let Some(capabilities) = self.cached_capabilities() {
            match self.existing_connection().await? {
                Some(connection) => match connection.state().await {
                    "ready" | "reconciling" => return Ok(capabilities),
                    "ambiguous" => {
                        return Err(HerdrError::ReconcileRequired(
                            "result of a previous operation is uncertain".into(),
                        ));
                    }
                    _ => self.close().await,
                },
                None => self.close().await,
            }
        }

        let transport = StdioTransport::spawn(
            &self.config.hc_program,
            &self.config.connect_args(),
            &self.config.connect_environment(),
            self.config.max_line_bytes,
        )?;
        let transport: Arc<dyn Transport> = Arc::new(transport);
        let connection = RpcConnection::new(transport, self.config.event_capacity);
        let (capabilities, aliases) = match Self::handshake(&connection, &self.config).await {
            Ok(result) => result,
            Err(err) => {
                connection.close().await;
                return Err(err);
            }
        };
        *self.connection.write().await = Some(Arc::new(connection));
        *self.capabilities.write().expect("capabilities lock") = Some(capabilities.clone());
        *self.aliases.write().expect("aliases lock") = aliases;
        for warning in &capabilities.warnings {
            warn!(%warning, "core compatibility warning");
        }
        Ok(capabilities)
    }

    /// Closes only the control connection.
    pub async fn close(&self) {
        if let Some(connection) = self.connection.write().await.take() {
            connection.close().await;
        }
        *self.capabilities.write().expect("capabilities lock") = None;
        self.aliases.write().expect("aliases lock").clear();
        self.terminal_locks.lock().await.clear();
    }

    /// Negotiated capabilities, connecting if necessary.
    pub async fn capabilities(&self) -> Result<HerdrCapabilities, HerdrError> {
        self.connect().await
    }

    async fn handshake(
        connection: &RpcConnection,
        config: &HerdrConfig,
    ) -> Result<(HerdrCapabilities, BTreeMap<String, String>), HerdrError> {
        let hello: wire::HelloResult = serde_json::from_value(
            connection
                .request(
                    HELLO,
                    json!({"generation": PROTOCOL_GENERATION, "framed": false}),
                    config.request_timeout,
                )
                .await?,
        )
        .map_err(|err| HerdrError::Internal(format!("invalid hello: {err}")))?;
        let capabilities = hello_to_capabilities(hello, config.validation_mode)?;
        let mut aliases = BTreeMap::new();
        if capabilities.supports_method(MACHINE_LIST) {
            let machines: wire::MachineListResult = serde_json::from_value(
                connection
                    .request(MACHINE_LIST, json!({}), config.request_timeout)
                    .await?,
            )
            .map_err(|err| HerdrError::Internal(format!("invalid machine.list: {err}")))?;
            aliases = machines
                .machines
                .into_iter()
                .map(|machine| (machine.id, machine.name))
                .collect();
        }
        Ok((capabilities, aliases))
    }

    async fn connection(&self) -> Result<Arc<RpcConnection>, HerdrError> {
        self.connect().await?;
        self.connection
            .read()
            .await
            .clone()
            .ok_or_else(|| HerdrError::Unavailable("control connection missing".into()))
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value, HerdrError> {
        let connection = match self.existing_connection().await? {
            Some(connection) => connection,
            None => self.connection().await?,
        };
        connection
            .request(method, params, self.config.request_timeout)
            .await
    }

    async fn existing_connection(&self) -> Result<Option<Arc<RpcConnection>>, HerdrError> {
        let connection = self.connection.read().await.clone();
        let Some(connection) = connection else {
            return Ok(None);
        };
        match connection.state().await {
            "ready" | "reconciling" | "ambiguous" => Ok(Some(connection)),
            _ => Ok(None),
        }
    }

    fn cached_capabilities(&self) -> Option<HerdrCapabilities> {
        self.capabilities.read().expect("capabilities lock").clone()
    }

    fn current_capabilities(&self) -> Result<HerdrCapabilities, HerdrError> {
        self.cached_capabilities()
            .ok_or_else(|| HerdrError::Unavailable("client not connected".into()))
    }

    async fn resolve_address(&self, terminal: &TerminalRef) -> Result<String, HerdrError> {
        terminal.validate()?;
        let capabilities = self.connect().await?;
        if terminal.core_id != capabilities.core_id() {
            return Err(HerdrError::Conflict(
                "terminal belongs to another core".into(),
            ));
        }
        let alias = terminal
            .machine_id
            .as_ref()
            .and_then(|id| self.aliases.read().expect("aliases lock").get(id).cloned());
        if terminal.machine_id.is_some() && alias.is_none() {
            return Err(HerdrError::MachineUnknown(
                terminal.machine_id.clone().unwrap_or_default(),
            ));
        }
        Ok(terminal.address(alias.as_deref()))
    }

    fn record_from_wire(&self, terminal: wire::TerminalWire) -> Result<TerminalRecord, HerdrError> {
        let capabilities = self.current_capabilities()?;
        let aliases = self.aliases.read().expect("aliases lock").clone();
        terminal_from_wire(terminal, capabilities.core_id(), &aliases)
    }

    fn snapshot_from_wire(
        &self,
        snapshot: wire::ListResult,
    ) -> Result<TerminalSnapshot, HerdrError> {
        let capabilities = self.current_capabilities()?;
        let aliases = self.aliases.read().expect("aliases lock").clone();
        let snapshot = snapshot_from_wire(snapshot, capabilities.core_id(), &aliases)?;
        let mut current = self.aliases.write().expect("aliases lock");
        for (id, alias) in snapshot.machine_aliases() {
            current.insert(id, alias);
        }
        Ok(snapshot)
    }

    async fn terminal_lock(&self, terminal: &TerminalRef) -> Arc<Mutex<()>> {
        let mut locks = self.terminal_locks.lock().await;
        locks
            .entry(terminal.clone())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    async fn remove_terminal_lock(&self, terminal: &TerminalRef) {
        self.terminal_locks.lock().await.remove(terminal);
    }

    async fn get_owned(&self, terminal: &TerminalRef) -> Result<TerminalRecord, HerdrError> {
        let record = self.get(terminal).await?;
        if record.labels.get(SHEEPS_MARKER).map(String::as_str) != Some("true") {
            return Err(HerdrError::Conflict(
                "destructive operation requires label sheeps=true".into(),
            ));
        }
        Ok(record)
    }

    async fn confirm_run_ownership(
        &self,
        terminal: &TerminalRef,
        ownership: &RunOwnership,
    ) -> Result<(), HerdrError> {
        let record = self.get(terminal).await?;
        if !ownership.matches(&record.labels) {
            return Err(HerdrError::Conflict(format!(
                "terminal {terminal} changed run before cancellation"
            )));
        }
        if !needs_kill(&record) {
            return Err(HerdrError::Finished);
        }
        Ok(())
    }

    async fn reconcile_spawn(
        &self,
        request: &SpawnRequest,
        original: HerdrError,
    ) -> Result<TerminalRef, HerdrError> {
        let spawn_id = request.labels.get(SPAWN_LABEL).cloned().ok_or_else(|| {
            HerdrError::ReconcileRequired(
                "spawn without sheeps.spawn_id cannot be reconciled".into(),
            )
        })?;
        let connection = self.existing_connection().await?.ok_or_else(|| {
            HerdrError::ReconcileRequired("connection is no longer ambiguous".into())
        })?;
        connection.begin_reconciliation().await;
        let result = self
            .list(TerminalFilter {
                labels: BTreeMap::from([(SPAWN_LABEL.into(), spawn_id.clone())]),
                include_finished: true,
            })
            .await;
        match result {
            Ok(snapshot) => {
                connection.finish_reconciliation().await;
                let matches: Vec<_> = snapshot
                    .terminals
                    .into_iter()
                    .filter(|record| record.labels.get(SPAWN_LABEL) == Some(&spawn_id))
                    .collect();
                match matches.as_slice() {
                    [] => Err(original),
                    [record] if record.is_spawn_pending() => {
                        Err(HerdrError::SpawnPending(record.terminal.clone()))
                    }
                    [record] => Ok(record.terminal.clone()),
                    _ => Err(HerdrError::Conflict(
                        "more than one terminal with the same sheeps.spawn_id".into(),
                    )),
                }
            }
            Err(err) => Err(HerdrError::ReconcileRequired(format!(
                "could not reconcile spawn: {err}"
            ))),
        }
    }

    fn wait_from_wire(
        &self,
        result: wire::WaitResult,
        expected: &TerminalRef,
    ) -> Result<WaitOutcome, HerdrError> {
        let capabilities = self.current_capabilities()?;
        let aliases = self.aliases.read().expect("aliases lock").clone();
        let terminal =
            terminal_ref_from_address(capabilities.core_id(), &result.terminal, &aliases)?;
        if &terminal != expected {
            return Err(HerdrError::StatusMismatch(
                "terminal.wait returned another terminal".into(),
            ));
        }
        Ok(WaitOutcome {
            terminal,
            ended: result.ended,
            reason: result.reason,
            turn: result.turn,
            status: result.status,
            exit_code: result.exit_code,
            signal: result.signal,
            from: result.from,
            children: result
                .children
                .into_iter()
                .map(|child| {
                    let child_terminal = terminal_ref_from_address(
                        capabilities.core_id(),
                        &child.terminal,
                        &aliases,
                    )?;
                    Ok(WaitOutcome {
                        terminal: child_terminal.clone(),
                        ended: child.ended,
                        reason: child.reason,
                        turn: child.turn,
                        status: child.status,
                        exit_code: child.exit_code,
                        signal: child.signal,
                        from: child.from,
                        children: child
                            .children
                            .into_iter()
                            .map(|grandchild| self.wait_from_wire(grandchild, &child_terminal))
                            .collect::<Result<Vec<_>, _>>()?,
                    })
                })
                .collect::<Result<Vec<_>, HerdrError>>()?,
        })
    }
}

#[async_trait]
impl crate::HerdrPort for HerdrClient {
    async fn connect(&self) -> Result<HerdrCapabilities, HerdrError> {
        HerdrClient::connect(self).await
    }

    async fn spawn(&self, request: SpawnRequest) -> Result<TerminalRef, HerdrError> {
        request.validate()?;
        let capabilities = self.connect().await?;
        capabilities.require_method(TERMINAL_RUN)?;
        let on = if let Some(machine_id) = request.machine_id.clone().or_else(|| {
            request
                .parent
                .as_ref()
                .and_then(|parent| parent.machine_id.clone())
        }) {
            Some(
                self.aliases
                    .read()
                    .expect("aliases lock")
                    .get(&machine_id)
                    .cloned()
                    .ok_or_else(|| HerdrError::MachineUnknown(machine_id.clone()))?,
            )
        } else {
            None
        };
        // The MVP creates one terminal per run. `parent` is only sent when
        // explicit; otherwise `no_parent` prevents an accidental parent.
        let parent = match &request.parent {
            Some(parent) => Some(self.resolve_address(parent).await?),
            None => None,
        };
        let mut params = json!({
            "argv": request.argv,
            "cwd": request.cwd,
            "env": request.environment,
            "labels": request.labels,
            "keep": request.keep,
            "size": {"cols": request.size.cols, "rows": request.size.rows},
            "no_parent": parent.is_none(),
            "outlive_parent": request.outlive_parent,
            "wait": false,
        });
        if let Some(parent) = parent {
            params["parent"] = json!(parent);
        }
        if let Some(on) = on {
            params["on"] = json!(on);
        }
        if let Some(name) = &request.name {
            params["name"] = json!(name);
        }

        let value = match self.request(TERMINAL_RUN, params).await {
            Ok(value) => value,
            Err(err) if err.requires_reconciliation() => {
                return self.reconcile_spawn(&request, err).await;
            }
            Err(err) => return Err(map_rpc_error(err, None)),
        };
        let terminal: wire::TerminalWire = serde_json::from_value(value)
            .map_err(|err| HerdrError::Internal(format!("invalid terminal.run: {err}")))?;
        let record = self.record_from_wire(terminal)?;
        if record.is_spawn_pending() {
            return Err(HerdrError::SpawnPending(record.terminal));
        }
        Ok(record.terminal)
    }

    async fn get(&self, terminal: &TerminalRef) -> Result<TerminalRecord, HerdrError> {
        let address = self.resolve_address(terminal).await?;
        let value = match self
            .request(TERMINAL_GET, json!({"terminal": address}))
            .await
        {
            Ok(value) => value,
            Err(err) => {
                let mapped = map_rpc_error(err, Some(terminal));
                if matches!(mapped, HerdrError::UnknownTerminal(_)) {
                    self.remove_terminal_lock(terminal).await;
                }
                return Err(mapped);
            }
        };
        let wire: wire::TerminalWire = serde_json::from_value(value)
            .map_err(|err| HerdrError::Internal(format!("invalid terminal.get: {err}")))?;
        let record = self.record_from_wire(wire)?;
        if record.state != TerminalState::Live {
            self.remove_terminal_lock(terminal).await;
        }
        Ok(record)
    }

    async fn list(&self, filter: TerminalFilter) -> Result<TerminalSnapshot, HerdrError> {
        LabelPatch::from(filter.labels.clone()).validate()?;
        let value = self
            .request(
                TERMINAL_LIST,
                json!({"all": filter.include_finished, "labels": filter.labels}),
            )
            .await?;
        let snapshot: wire::ListResult = serde_json::from_value(value)
            .map_err(|err| HerdrError::Internal(format!("invalid terminal.list: {err}")))?;
        self.snapshot_from_wire(snapshot)
    }

    async fn send(&self, request: SendRequest) -> Result<SendOutcome, HerdrError> {
        let lock = self.terminal_lock(&request.terminal).await;
        let _guard = lock.lock().await;
        if let Some(caller) = &request.caller {
            if caller.trim().is_empty() {
                return Err(HerdrError::InvalidParams("caller cannot be empty".into()));
            }
        }
        let address = self.resolve_address(&request.terminal).await?;
        let mut params = json!({
            "terminal": address,
            "text": request.text,
            "caller": request.caller.unwrap_or_else(|| "sheeps".into()),
            "wait": false,
        });
        if let Some(status) = request.if_status {
            params["if"] = json!(status.as_word());
        }
        let value = match self.request(TERMINAL_SEND, params).await {
            Ok(value) => value,
            Err(err) => {
                let mapped = map_rpc_error(err, Some(&request.terminal));
                if matches!(
                    mapped,
                    HerdrError::UnknownTerminal(_) | HerdrError::Finished
                ) {
                    self.remove_terminal_lock(&request.terminal).await;
                }
                return Err(mapped);
            }
        };
        let result: wire::SendResult = serde_json::from_value(value)
            .map_err(|err| HerdrError::Internal(format!("invalid terminal.send: {err}")))?;
        Ok(SendOutcome {
            turn: result.turn,
            status: result.status,
            started: result.started,
        })
    }

    async fn send_raw(&self, terminal: &TerminalRef, bytes: &[u8]) -> Result<(), HerdrError> {
        if bytes.is_empty() {
            return Ok(());
        }
        let text = std::str::from_utf8(bytes)
            .map_err(|_| HerdrError::InvalidParams("send_raw requires valid UTF-8 bytes".into()))?;
        let lock = self.terminal_lock(terminal).await;
        let _guard = lock.lock().await;
        let address = self.resolve_address(terminal).await?;
        let params = json!({
            "terminal": address,
            "text": text,
            "caller": "sheeps",
            "wait": false,
        });
        match self.request(TERMINAL_SEND, params).await {
            Ok(_) => Ok(()),
            Err(err) => {
                let mapped = map_rpc_error(err, Some(terminal));
                if matches!(
                    mapped,
                    HerdrError::UnknownTerminal(_) | HerdrError::Finished
                ) {
                    self.remove_terminal_lock(terminal).await;
                }
                Err(mapped)
            }
        }
    }

    async fn resize(&self, terminal: &TerminalRef, rows: u16, cols: u16) -> Result<(), HerdrError> {
        if rows == 0 || cols == 0 {
            return Err(HerdrError::InvalidParams(
                "terminal rows and cols must be non-zero".into(),
            ));
        }
        let lock = self.terminal_lock(terminal).await;
        let _guard = lock.lock().await;
        let address = self.resolve_address(terminal).await?;
        self.current_capabilities()?
            .require_method(TERMINAL_RESIZE)?;
        let params = json!({
            "terminal": address,
            "rows": rows,
            "cols": cols,
        });
        match self.request(TERMINAL_RESIZE, params).await {
            Ok(_) => Ok(()),
            Err(err) => {
                let mapped = map_rpc_error(err, Some(terminal));
                if matches!(
                    mapped,
                    HerdrError::UnknownTerminal(_) | HerdrError::Finished
                ) {
                    self.remove_terminal_lock(terminal).await;
                }
                Err(mapped)
            }
        }
    }

    async fn read(&self, request: ReadRequest) -> Result<TerminalRead, HerdrError> {
        let address = self.resolve_address(&request.terminal).await?;
        let value = self
            .request(
                TERMINAL_READ,
                json!({"terminal": address, "lines": request.lines, "caller": request.caller}),
            )
            .await
            .map_err(|err| map_rpc_error(err, Some(&request.terminal)))?;
        let result: wire::ReadResult = serde_json::from_value(value)
            .map_err(|err| HerdrError::Internal(format!("invalid terminal.read: {err}")))?;
        Ok(TerminalRead {
            text: result.text,
            complete: result.complete,
            how: result.how,
            why: result.why,
        })
    }

    async fn wait(&self, request: WaitRequest) -> Result<WaitOutcome, HerdrError> {
        let lock = self.terminal_lock(&request.terminal).await;
        let _guard = lock.lock().await;
        let address = self.resolve_address(&request.terminal).await?;
        if request.caller.trim().is_empty() {
            return Err(HerdrError::InvalidParams("caller cannot be empty".into()));
        }
        let mut params = json!({
            "terminal": address,
            "caller": request.caller,
            "timeout": request.timeout.as_secs_f64(),
        });
        if let Some(output) = request.output {
            params["output"] = json!(output);
        }
        if let Some(children) = request.children {
            params["children"] = json!(match children {
                ChildrenMode::Any => "any",
                ChildrenMode::All => "all",
            });
        }
        let value = match self.request(TERMINAL_WAIT, params).await {
            Ok(value) => value,
            Err(err) => {
                let mapped = map_rpc_error(err, Some(&request.terminal));
                if matches!(mapped, HerdrError::UnknownTerminal(_)) {
                    self.remove_terminal_lock(&request.terminal).await;
                }
                return Err(mapped);
            }
        };
        let result: wire::WaitResult = serde_json::from_value(value)
            .map_err(|err| HerdrError::Internal(format!("invalid terminal.wait: {err}")))?;
        let outcome = self.wait_from_wire(result, &request.terminal)?;
        if outcome.ended
            && (outcome.exit_code.is_some()
                || outcome.signal.is_some()
                || matches!(
                    outcome.reason.as_str(),
                    "exited" | "killed" | "finished" | "lost"
                ))
        {
            self.remove_terminal_lock(&request.terminal).await;
        }
        if let Some(expected) = request.expected_turn {
            if outcome.turn != expected {
                return Err(HerdrError::StatusMismatch(format!(
                    "returned turn {} differs from the sent {expected}",
                    outcome.turn
                )));
            }
        }
        Ok(outcome)
    }

    async fn set_labels(
        &self,
        terminal: &TerminalRef,
        labels: LabelPatch,
    ) -> Result<TerminalRecord, HerdrError> {
        labels.validate()?;
        let current = self.get_owned(terminal).await?;
        ensure_no_ownership_conflict(&current.labels, &labels)?;
        let address = self.resolve_address(terminal).await?;
        let value = self
            .request(
                TERMINAL_LABEL,
                json!({"terminal": address, "labels": labels.0}),
            )
            .await
            .map_err(|err| map_rpc_error(err, Some(terminal)))?;
        let wire: wire::TerminalWire = serde_json::from_value(value)
            .map_err(|err| HerdrError::Internal(format!("invalid terminal.label: {err}")))?;
        self.record_from_wire(wire)
    }

    async fn set_keep(
        &self,
        terminal: &TerminalRef,
        keep: bool,
    ) -> Result<TerminalRecord, HerdrError> {
        self.current_capabilities()?.require_method(TERMINAL_KEEP)?;
        self.get_owned(terminal).await?;
        let address = self.resolve_address(terminal).await?;
        let value = self
            .request(TERMINAL_KEEP, json!({"terminal": address, "keep": keep}))
            .await
            .map_err(|err| map_rpc_error(err, Some(terminal)))?;
        let wire: wire::TerminalWire = serde_json::from_value(value)
            .map_err(|err| HerdrError::Internal(format!("invalid terminal.keep: {err}")))?;
        self.record_from_wire(wire)
    }

    async fn interrupt(
        &self,
        terminal: &TerminalRef,
        timeout: Duration,
    ) -> Result<InterruptOutcome, HerdrError> {
        self.get_owned(terminal).await?;
        let address = self.resolve_address(terminal).await?;
        let value = self
            .request(
                TERMINAL_INTERRUPT,
                json!({"terminal": address, "timeout": timeout.as_secs_f64()}),
            )
            .await
            .map_err(|err| map_rpc_error(err, Some(terminal)))?;
        let result: wire::InterruptResult = serde_json::from_value(value)
            .map_err(|err| HerdrError::Internal(format!("invalid terminal.interrupt: {err}")))?;
        let outcome = match result.outcome.as_str() {
            "stopped" => InterruptEffect::Stopped,
            "exited" => InterruptEffect::Exited,
            "still_working" => InterruptEffect::StillWorking,
            other => InterruptEffect::Unknown(other.to_owned()),
        };
        Ok(InterruptOutcome {
            key: result.key,
            outcome,
        })
    }

    async fn kill(&self, terminal: &TerminalRef) -> Result<TerminalRecord, HerdrError> {
        self.get_owned(terminal).await?;
        let address = self.resolve_address(terminal).await?;
        let value = match self
            .request(TERMINAL_KILL, json!({"terminal": address}))
            .await
        {
            Ok(value) => value,
            Err(err) => {
                let mapped = map_rpc_error(err, Some(terminal));
                if matches!(
                    mapped,
                    HerdrError::UnknownTerminal(_) | HerdrError::Finished
                ) {
                    self.remove_terminal_lock(terminal).await;
                }
                return Err(mapped);
            }
        };
        let wire: wire::TerminalWire = serde_json::from_value(value)
            .map_err(|err| HerdrError::Internal(format!("invalid terminal.kill: {err}")))?;
        let record = self.record_from_wire(wire)?;
        self.remove_terminal_lock(terminal).await;
        Ok(record)
    }

    async fn cancel_tree(
        &self,
        root: &TerminalRef,
        policy: CancelPolicy,
    ) -> Result<CancelOutcome, HerdrError> {
        policy.validate()?;
        let root_record = self.get_owned(root).await?;
        let ownership = RunOwnership::from_labels(&root_record.labels)?.ok_or_else(|| {
            HerdrError::Conflict("root does not have full ownership of the run".into())
        })?;
        let deadline = Instant::now() + policy.overall_timeout;
        let mut interrupted = BTreeSet::new();
        let mut killed = BTreeSet::new();
        let mut already_finished = BTreeSet::new();
        let mut errors = Vec::new();
        let mut remaining = Vec::new();

        for _ in 0..policy.max_passes {
            if Instant::now() >= deadline {
                errors.push("overall deadline exceeded".into());
                break;
            }
            let snapshot = self
                .list(TerminalFilter {
                    labels: BTreeMap::from([(SHEEPS_MARKER.into(), "true".into())]),
                    include_finished: true,
                })
                .await?;
            let effective =
                effective_snapshot(snapshot, root, &root_record, &killed, &already_finished);
            let ordered = plan_tree(&effective, root, &ownership)?;
            let live: BTreeSet<TerminalRef> = ordered
                .iter()
                .filter(|record| needs_kill(record))
                .map(|record| record.terminal.clone())
                .collect();
            if live.is_empty() {
                for record in &ordered {
                    already_finished.insert(record.terminal.clone());
                }
                remaining.clear();
                break;
            }

            for record in &ordered {
                if !live.contains(&record.terminal) {
                    already_finished.insert(record.terminal.clone());
                    continue;
                }
                let has_live_child = ordered.iter().any(|child| {
                    live.contains(&child.terminal)
                        && child.parent.as_ref() == Some(&record.terminal)
                });
                if has_live_child || Instant::now() >= deadline {
                    continue;
                }
                match self
                    .confirm_run_ownership(&record.terminal, &ownership)
                    .await
                {
                    Err(HerdrError::UnknownTerminal(_)) | Err(HerdrError::Finished) => {
                        already_finished.insert(record.terminal.clone());
                        continue;
                    }
                    Err(err) => {
                        errors.push(format!("{}: {err}", record.terminal));
                        continue;
                    }
                    Ok(()) => {}
                }
                match self
                    .interrupt(&record.terminal, policy.interrupt_timeout)
                    .await
                {
                    Ok(_) => {
                        interrupted.insert(record.terminal.clone());
                    }
                    Err(err) if err.is_not_found() || matches!(err, HerdrError::Finished) => {
                        already_finished.insert(record.terminal.clone());
                    }
                    Err(err) => errors.push(format!("{}: {err}", record.terminal)),
                }
            }
            let sleep_for = policy
                .interrupt_timeout
                .min(deadline.saturating_duration_since(Instant::now()));
            if !sleep_for.is_zero() {
                tokio::time::sleep(sleep_for).await;
            }
            if Instant::now() >= deadline {
                errors.push("overall deadline exceeded after interruption".into());
                break;
            }

            let snapshot = self
                .list(TerminalFilter {
                    labels: BTreeMap::from([(SHEEPS_MARKER.into(), "true".into())]),
                    include_finished: true,
                })
                .await?;
            let effective =
                effective_snapshot(snapshot, root, &root_record, &killed, &already_finished);
            let ordered = plan_tree(&effective, root, &ownership)?;
            for record in &ordered {
                if !needs_kill(record) || Instant::now() >= deadline {
                    continue;
                }
                match self
                    .confirm_run_ownership(&record.terminal, &ownership)
                    .await
                {
                    Err(HerdrError::UnknownTerminal(_)) | Err(HerdrError::Finished) => {
                        already_finished.insert(record.terminal.clone());
                        continue;
                    }
                    Err(err) => {
                        errors.push(format!("{}: {err}", record.terminal));
                        continue;
                    }
                    Ok(()) => {}
                }
                match self.kill(&record.terminal).await {
                    Ok(_) => {
                        killed.insert(record.terminal.clone());
                    }
                    Err(err) if err.is_not_found() || matches!(err, HerdrError::Finished) => {
                        already_finished.insert(record.terminal.clone());
                    }
                    Err(err) => errors.push(format!("{}: {err}", record.terminal)),
                }
            }
        }

        let snapshot = self
            .list(TerminalFilter {
                labels: BTreeMap::from([(SHEEPS_MARKER.into(), "true".into())]),
                include_finished: true,
            })
            .await?;
        let effective =
            effective_snapshot(snapshot, root, &root_record, &killed, &already_finished);
        if let Ok(ordered) = plan_tree(&effective, root, &ownership) {
            remaining = ordered
                .into_iter()
                .filter(needs_kill)
                .map(|record| record.terminal)
                .collect();
        } else {
            errors.push("could not rebuild the tree during the final check".into());
        }
        let complete = remaining.is_empty() && errors.is_empty();
        Ok(CancelOutcome {
            root: root.clone(),
            interrupted: interrupted.into_iter().collect(),
            killed: killed.into_iter().collect(),
            already_finished: already_finished.into_iter().collect(),
            remaining,
            complete,
            detached_processes_may_survive: cfg!(unix),
            errors,
        })
    }

    async fn subscribe(&self, filter: EventFilter) -> Result<EventSubscription, HerdrError> {
        filter.validate()?;
        self.connect().await?;
        self.current_capabilities()?
            .require_method(EVENTS_SUBSCRIBE)?;
        Ok(crate::events::subscriber::spawn(
            self.config.clone(),
            filter,
            self.config.event_capacity,
        ))
    }

    fn attach_plan(
        &self,
        terminal: &TerminalRef,
        mode: AttachMode,
    ) -> Result<AttachPlan, HerdrError> {
        let capabilities = self.current_capabilities()?;
        if terminal.core_id != capabilities.core_id() {
            return Err(HerdrError::Conflict(
                "terminal belongs to another core".into(),
            ));
        }
        let alias = terminal
            .machine_id
            .as_ref()
            .and_then(|id| self.aliases.read().expect("aliases lock").get(id).cloned());
        AttachPlan::build(
            self.config.hc_program.clone(),
            self.config.session.as_deref(),
            terminal,
            alias.as_deref(),
            mode,
            0,
        )
    }
}

fn effective_snapshot(
    snapshot: TerminalSnapshot,
    root: &TerminalRef,
    root_record: &TerminalRecord,
    killed: &BTreeSet<TerminalRef>,
    already_finished: &BTreeSet<TerminalRef>,
) -> TerminalSnapshot {
    let mut snapshot = snapshot;
    if !snapshot
        .terminals
        .iter()
        .any(|record| &record.terminal == root)
    {
        let mut record = root_record.clone();
        if killed.contains(root) || already_finished.contains(root) {
            record.state = crate::model::TerminalState::Finished;
            record.state_word = "finished".into();
            record.reason.get_or_insert_with(|| "killed".into());
            record.pid = None;
            record.foreground = None;
        }
        snapshot.terminals.push(record);
    }
    snapshot
}

fn map_rpc_error(err: HerdrError, terminal: Option<&TerminalRef>) -> HerdrError {
    let HerdrError::Rpc {
        code,
        kind,
        message,
        hint,
        request_id,
    } = err
    else {
        return err;
    };
    match kind.as_str() {
        "not_found" => terminal
            .cloned()
            .map(HerdrError::UnknownTerminal)
            .unwrap_or(HerdrError::Unavailable(message)),
        "machine_unknown" => HerdrError::MachineUnknown(hint.unwrap_or(message)),
        "unavailable" => HerdrError::Unavailable(message),
        "blocked" => HerdrError::Blocked(message),
        "status_mismatch" => HerdrError::StatusMismatch(message),
        "name_taken" => HerdrError::NameTaken,
        "spawn_failed" => HerdrError::SpawnFailed(message),
        "finished" => HerdrError::Finished,
        "invalid_params" => HerdrError::InvalidParams(message),
        "needs_framed" => HerdrError::NeedsFramed(message),
        _ => HerdrError::Rpc {
            code,
            kind,
            message,
            hint,
            request_id,
        },
    }
}
