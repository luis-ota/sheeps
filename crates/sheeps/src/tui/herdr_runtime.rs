//! Real TUI adapter over `herdr-core` (`hc`).
//!
//! The TUI is synchronous (crossterm loop) and the core client is async. The
//! boundary is an actor on its own thread with a dedicated Tokio runtime: each
//! port method sends a request and waits for a channel reply, without blocking
//! the composition root runtime and without inventing data.
//!
//! - `snapshot` reads `terminal.list` (authoritative source) and projects the
//!   records labeled with `sheeps.*` into the TUI view models.
//! - `subscribe` wires `events.subscribe` and translates status/size/reconnect.
//! - the pane content is read from `terminal.read` (the CLI's real screen), so
//!   the rendered grid is the core terminal's — never a fabricated transcript.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use sheeps_core::Timestamp;
use sheeps_core::chat::{ChatApprovalId, DecisionScope};
use sheeps_core::ids::BotId;
#[cfg(test)]
use sheeps_core::ids::RunId;
#[cfg(test)]
use sheeps_herdr::{ATTEMPT_LABEL, BOT_LABEL, RUN_LABEL, TerminalState};
use sheeps_herdr::{
    EventEnvelope, EventFilter, EventUpdate, HerdrClient, HerdrConfig, HerdrError, HerdrEvent,
    HerdrPort, ReadRequest, SHEEPS_MARKER, SendRequest, TerminalFilter, TerminalRecord,
    TerminalRef, TerminalStatus,
};
use sheeps_store::Store;
use sheeps_store::chat_model::{DecideChatApproval, DenyChatApproval};
use sheeps_store::model::{ApprovalState, DecideApprovalCommand};

use super::canvas::MessageEvent;
#[cfg(test)]
use super::herdr_projection::{CHAT_TERMINAL_NOTICE, TASK_LABEL, project};
use super::herdr_projection::{
    Known, attach_pending_approvals, attach_target, binding_from_record, bot_of, lock,
    newest_for_bot, project_with_registered, read_pending_approvals, read_registered_bots,
    remember_known, run_of,
};
use super::message_feed::MessageFeed;
use super::runtime::{RuntimeEvent, RuntimePort, TerminalBinding};
use super::state::Snapshot;

/// Reply timeout for the actor. JSON-RPC requests have their own timeout;
/// this is the safety net against a stuck actor.
const ACTOR_TIMEOUT: Duration = Duration::from_secs(45);
/// Poll interval for reading the real screen of bound terminals.
const SCREEN_POLL: Duration = Duration::from_millis(400);

type Reply<T> = Sender<Result<T, String>>;
type Terminals = Arc<Mutex<HashMap<String, TerminalRef>>>;
type EventSlot = Arc<Mutex<Option<Sender<RuntimeEvent>>>>;
type StatePath = Arc<Mutex<Option<PathBuf>>>;

#[allow(clippy::large_enum_variant)]
enum Request {
    Connect(Reply<()>),
    Snapshot(Reply<Snapshot>),
    Bind(BotId, Reply<Option<TerminalBinding>>),
    TerminalSnapshot(BotId, Reply<Vec<u8>>),
    Subscribe(Reply<Receiver<RuntimeEvent>>),
    SendInput(BotId, Vec<u8>, Reply<()>),
    SendMouse(BotId, Vec<u8>, Reply<()>),
    Resize(BotId, u16, u16, Reply<()>),
    Approve(BotId, String, Reply<()>),
    Reject(BotId, String, Reply<()>),
    Shutdown(Reply<()>),
    StopWorker,
}

/// Real TUI runtime. See the module docs for the actor design.
pub struct HerdrRuntime {
    requests: tokio::sync::mpsc::UnboundedSender<Request>,
    /// Store path used to read registered sheep for the sidebar roster.
    state_path: StatePath,
    /// Chat traffic for the canvas. Idle until `watch_chat_traffic` is called.
    messages: MessageFeed,
}

impl std::fmt::Debug for HerdrRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HerdrRuntime")
    }
}

impl HerdrRuntime {
    /// Starts the actor and performs a real `hello` before returning.
    ///
    /// If `hc` is missing, the handshake fails or capabilities are refused,
    /// the error is returned — the TUI only opens with an honest reason.
    pub fn connect(config: HerdrConfig) -> Result<Self, String> {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let state_path: StatePath = Arc::new(Mutex::new(
            crate::paths::state_dir().map(|dir| dir.join("state.sqlite3")),
        ));
        let worker_state_path = Arc::clone(&state_path);
        let _worker = thread::Builder::new()
            .name("sheeps-herdr".into())
            .spawn(move || worker_main(config, worker_state_path, receiver))
            .map_err(|error| format!("herdr-core thread: {error}"))?;

        let runtime = Self {
            requests: sender,
            state_path,
            messages: MessageFeed::idle(),
        };
        runtime.call(Request::Connect, ACTOR_TIMEOUT)?;
        Ok(runtime)
    }

    /// Reads the chat store at `state_path` for canvas message traffic and
    /// registered sheep. The store is only read, never created or migrated;
    /// without it the canvas shows no traffic. Starts from the store's end, so
    /// history is not replayed.
    pub fn watch_chat_traffic(&mut self, state_path: PathBuf) {
        *lock(&self.state_path) = Some(state_path.clone());
        self.messages = MessageFeed::watch(state_path);
    }

    fn call<T>(
        &self,
        make: impl FnOnce(Reply<T>) -> Request,
        timeout: Duration,
    ) -> Result<T, String> {
        let (reply, receiver) = mpsc::channel();
        self.requests
            .send(make(reply))
            .map_err(|_| "herdr-core runtime stopped".to_owned())?;
        receiver
            .recv_timeout(timeout)
            .map_err(|_| "herdr-core runtime did not answer in time".to_owned())?
    }
}

impl Drop for HerdrRuntime {
    fn drop(&mut self) {
        let _ = self.requests.send(Request::StopWorker);
    }
}

impl RuntimePort for HerdrRuntime {
    fn snapshot(&mut self) -> Result<Snapshot, String> {
        let snapshot = self.call(Request::Snapshot, ACTOR_TIMEOUT)?;
        // Messages only name sheep on the roster, so the feed tracks it here.
        self.messages
            .set_roster(snapshot.bots.iter().map(|bot| bot.id));
        Ok(snapshot)
    }

    fn drain_message_events(&mut self) -> Vec<MessageEvent> {
        self.messages.drain()
    }

    fn set_canvas_open(&mut self, open: bool) {
        self.messages.set_open(open);
    }

    fn bind_terminal(&mut self, bot_id: BotId) -> Result<Option<TerminalBinding>, String> {
        self.call(|reply| Request::Bind(bot_id, reply), ACTOR_TIMEOUT)
    }

    fn terminal_snapshot(&mut self, bot_id: BotId) -> Result<Vec<u8>, String> {
        self.call(
            |reply| Request::TerminalSnapshot(bot_id, reply),
            ACTOR_TIMEOUT,
        )
    }

    fn subscribe(&mut self) -> Result<Receiver<RuntimeEvent>, String> {
        self.call(Request::Subscribe, ACTOR_TIMEOUT)
    }

    fn send_input(&mut self, bot_id: BotId, bytes: Vec<u8>) -> Result<(), String> {
        self.call(
            |reply| Request::SendInput(bot_id, bytes, reply),
            ACTOR_TIMEOUT,
        )
    }

    fn send_mouse(&mut self, bot_id: BotId, bytes: Vec<u8>) -> Result<(), String> {
        self.call(
            |reply| Request::SendMouse(bot_id, bytes, reply),
            ACTOR_TIMEOUT,
        )
    }

    fn resize(&mut self, bot_id: BotId, rows: u16, cols: u16) -> Result<(), String> {
        self.call(
            |reply| Request::Resize(bot_id, rows, cols, reply),
            ACTOR_TIMEOUT,
        )
    }

    fn approve(&mut self, bot_id: BotId, approval_id: &str) -> Result<(), String> {
        self.call(
            |reply| Request::Approve(bot_id, approval_id.to_owned(), reply),
            ACTOR_TIMEOUT,
        )
    }

    fn reject(&mut self, bot_id: BotId, approval_id: &str) -> Result<(), String> {
        self.call(
            |reply| Request::Reject(bot_id, approval_id.to_owned(), reply),
            ACTOR_TIMEOUT,
        )
    }

    fn shutdown(&mut self) -> Result<(), String> {
        self.call(Request::Shutdown, ACTOR_TIMEOUT)
    }
}

fn worker_main(
    config: HerdrConfig,
    state_path: StatePath,
    mut requests: tokio::sync::mpsc::UnboundedReceiver<Request>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(_) => return,
    };
    runtime.block_on(async move {
        let mut worker = Worker::new(config, state_path);
        while let Some(request) = requests.recv().await {
            if worker.handle(request).await {
                break;
            }
        }
    });
}

struct Worker {
    client: Arc<dyn HerdrPort>,
    state_path: StatePath,
    known: Known,
    terminals: Terminals,
    events: EventSlot,
    poller: Option<tokio::task::JoinHandle<()>>,
}

impl Worker {
    fn new(config: HerdrConfig, state_path: StatePath) -> Self {
        let client: Arc<dyn HerdrPort> = Arc::new(HerdrClient::new(config));
        Self::with_port(client, state_path)
    }

    fn with_port(client: Arc<dyn HerdrPort>, state_path: StatePath) -> Self {
        Self {
            client,
            state_path,
            known: Arc::new(Mutex::new(HashMap::new())),
            terminals: Arc::new(Mutex::new(HashMap::new())),
            events: Arc::new(Mutex::new(None)),
            poller: None,
        }
    }

    fn start_poller(&mut self) {
        if self.poller.is_some() {
            return;
        }
        self.poller = Some(tokio::spawn(poll_screens(
            Arc::clone(&self.client),
            Arc::clone(&self.known),
            Arc::clone(&self.terminals),
            Arc::clone(&self.events),
        )));
    }

    fn stop_background(&mut self) {
        if let Some(poller) = self.poller.take() {
            poller.abort();
        }
        *lock(&self.events) = None;
    }

    async fn handle(&mut self, request: Request) -> bool {
        match request {
            Request::Connect(reply) => {
                let result = self.client.connect().await.map(|_| ()).map_err(err);
                if result.is_ok() {
                    self.start_poller();
                }
                let _ = reply.send(result);
            }
            Request::Snapshot(reply) => {
                let _ = reply.send(self.snapshot().await);
            }
            Request::Bind(bot_id, reply) => {
                let result = self.bind(bot_id).await;
                let _ = reply.send(result);
            }
            Request::TerminalSnapshot(bot_id, reply) => {
                let _ = reply.send(self.terminal_snapshot(bot_id).await);
            }
            Request::Subscribe(reply) => {
                let result = self.subscribe();
                let _ = reply.send(result);
            }
            Request::SendInput(bot_id, bytes, reply) => {
                let _ = reply.send(self.send_input(bot_id, &bytes).await);
            }
            Request::SendMouse(bot_id, bytes, reply) => {
                let _ = reply.send(self.send_mouse(bot_id, &bytes).await);
            }
            Request::Resize(bot_id, rows, cols, reply) => {
                let _ = reply.send(self.resize(bot_id, rows, cols).await);
            }
            Request::Approve(bot_id, approval_id, reply) => {
                let _ = reply.send(self.decide_approval(bot_id, &approval_id, true).await);
            }
            Request::Reject(bot_id, approval_id, reply) => {
                let _ = reply.send(self.decide_approval(bot_id, &approval_id, false).await);
            }
            Request::Shutdown(reply) => {
                let result = self.shutdown_terminals().await;
                let stopped = result.is_ok();
                if stopped {
                    self.stop_background();
                }
                let _ = reply.send(result);
                return stopped;
            }
            Request::StopWorker => {
                self.stop_background();
                return true;
            }
        }
        false
    }

    async fn records(&self) -> Result<Vec<TerminalRecord>, String> {
        let filter = TerminalFilter {
            labels: BTreeMap::from([(SHEEPS_MARKER.to_owned(), "true".to_owned())]),
            include_finished: true,
        };
        self.client
            .list(filter)
            .await
            .map(|snapshot| snapshot.terminals)
            .map_err(err)
    }

    async fn snapshot(&self) -> Result<Snapshot, String> {
        let records = self.records().await?;
        for record in &records {
            remember(&self.known, &self.terminals, record);
        }
        let state_path = lock(&self.state_path).clone();
        let now = now_ms();
        let (registered, approvals) = tokio::task::spawn_blocking(move || {
            (
                read_registered_bots(state_path.as_deref()),
                read_pending_approvals(state_path.as_deref(), now),
            )
        })
        .await
        .unwrap_or_default();
        let mut snapshot = project_with_registered(&records, &registered, &self.known, now);
        attach_pending_approvals(&mut snapshot, &approvals);
        Ok(snapshot)
    }

    async fn shutdown_terminals(&self) -> Result<(), String> {
        let list_client = Arc::clone(&self.client);
        let kill_client = Arc::clone(&self.client);
        let filter = TerminalFilter {
            labels: BTreeMap::from([(SHEEPS_MARKER.to_owned(), "true".to_owned())]),
            include_finished: false,
        };
        shutdown_with(
            move || async move {
                list_client
                    .list(filter)
                    .await
                    .map(|snapshot| snapshot.terminals)
                    .map_err(err)
            },
            move |terminal| {
                let client = Arc::clone(&kill_client);
                async move { client.kill(&terminal).await.map(|_| ()) }
            },
        )
        .await
    }

    async fn bind(&self, bot_id: BotId) -> Result<Option<TerminalBinding>, String> {
        let records = self.records().await?;
        let Some(record) = attach_target(&records, bot_id)? else {
            return Ok(None);
        };
        remember(&self.known, &self.terminals, record);
        Ok(binding_from_record(record))
    }

    async fn terminal_snapshot(&self, bot_id: BotId) -> Result<Vec<u8>, String> {
        let terminal = terminal_for_bot(&self.known, &self.terminals, bot_id);
        let terminal = match terminal {
            Some(terminal) => terminal,
            None => {
                let records = self.records().await?;
                let record = newest_for_bot(&records, bot_id)
                    .ok_or_else(|| format!("no core terminal for bot {bot_id}"))?;
                remember(&self.known, &self.terminals, record);
                record.terminal.clone()
            }
        };
        let read = self
            .client
            .read(ReadRequest::screen(terminal))
            .await
            .map_err(err)?;
        Ok(screen_bytes(&read.text))
    }

    fn subscribe(&self) -> Result<Receiver<RuntimeEvent>, String> {
        let mut slot = lock(&self.events);
        if slot.is_some() {
            return Err("event channel already has a consumer".into());
        }
        let (sender, receiver) = mpsc::channel();
        *slot = Some(sender.clone());
        tokio::spawn(run_events(
            Arc::clone(&self.client),
            sender,
            Arc::clone(&self.known),
        ));
        Ok(receiver)
    }

    async fn send_input(&self, bot_id: BotId, bytes: &[u8]) -> Result<(), String> {
        let terminal = terminal_for_bot(&self.known, &self.terminals, bot_id)
            .ok_or_else(|| format!("bot {bot_id} has no bound terminal"))?;
        let text = String::from_utf8_lossy(bytes)
            .trim_end_matches(['\r', '\n'])
            .to_owned();
        let request = SendRequest {
            terminal,
            text,
            caller: Some(format!("sheeps.tui.{bot_id}")),
            if_status: None,
        };
        self.client.send(request).await.map(|_| ()).map_err(err)
    }

    async fn send_mouse(&self, bot_id: BotId, bytes: &[u8]) -> Result<(), String> {
        let terminal = terminal_for_bot(&self.known, &self.terminals, bot_id)
            .ok_or_else(|| format!("bot {bot_id} has no bound terminal"))?;
        send_mouse_with(terminal, bytes, |terminal, bytes| async move {
            self.client.send_raw(&terminal, bytes).await.map_err(err)
        })
        .await
    }

    async fn resize(&self, bot_id: BotId, rows: u16, cols: u16) -> Result<(), String> {
        let terminal = terminal_for_bot(&self.known, &self.terminals, bot_id)
            .ok_or_else(|| format!("bot {bot_id} has no bound terminal"))?;
        resize_with(terminal, rows, cols, |terminal, rows, cols| async move {
            self.client.resize(&terminal, rows, cols).await.map_err(err)
        })
        .await
    }

    async fn decide_approval(
        &self,
        bot_id: BotId,
        approval_id: &str,
        approve: bool,
    ) -> Result<(), String> {
        let path = lock(&self.state_path)
            .clone()
            .ok_or_else(|| "no state store configured".to_owned())?;
        let approval_id = approval_id.to_owned();
        let now = now_ms();
        tokio::task::spawn_blocking(move || {
            decide_approval_in_store(&path, bot_id, &approval_id, approve, now)
        })
        .await
        .map_err(|error| format!("approval task failed: {error}"))?
    }
}

async fn send_mouse_with<'a, Fut>(
    terminal: TerminalRef,
    bytes: &'a [u8],
    call: impl FnOnce(TerminalRef, &'a [u8]) -> Fut,
) -> Result<(), String>
where
    Fut: Future<Output = Result<(), String>>,
{
    call(terminal, bytes).await
}

async fn resize_with<Fut>(
    terminal: TerminalRef,
    rows: u16,
    cols: u16,
    call: impl FnOnce(TerminalRef, u16, u16) -> Fut,
) -> Result<(), String>
where
    Fut: Future<Output = Result<(), String>>,
{
    call(terminal, rows, cols).await
}

fn decide_approval_in_store(
    path: &PathBuf,
    _bot_id: BotId,
    approval_id: &str,
    approve: bool,
    now: u64,
) -> Result<(), String> {
    if !path.exists() {
        return Err("state store does not exist".to_owned());
    }
    #[cfg(unix)]
    let actor = format!("uid:{}", rustix::process::geteuid().as_raw());
    #[cfg(not(unix))]
    return Err("no authenticated local actor on this platform".to_owned());

    let mut store = Store::open(path).map_err(|error| error.to_string())?;
    if let Ok(chat_id) = ChatApprovalId::parse(approval_id) {
        let approval = store
            .chat_approval(chat_id)
            .map_err(|error| error.to_string())?;
        let session = store
            .get_chat_session(approval.session_id)
            .map_err(|error| error.to_string())?;
        let nonce = match store
            .gate_display_nonce(chat_id)
            .map_err(|error| error.to_string())?
        {
            Some(existing) => existing,
            None => {
                let minted = ulid::Ulid::new().to_string();
                store
                    .issue_gate_display(chat_id, &minted)
                    .map_err(|error| error.to_string())?;
                minted
            }
        };
        let now_ts = Timestamp::from_millis(now);
        store
            .mark_gate_displayed(chat_id, &nonce, now_ts)
            .map_err(|error| error.to_string())?;
        let remaining_s = approval.expires_at.as_millis().saturating_sub(now) / 1000;
        let gate_view = sheeps_chat_proof::GateView {
            id: approval.id,
            command: approval.command.clone(),
            risk: approval.risk_class.word().to_owned(),
            reason: approval.reason.clone(),
            expires_in: format!("{remaining_s}s"),
            index: 1,
            total: 1,
            nonce,
        };
        let backend = ratatui::backend::TestBackend::new(240, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap_or_else(|error| match error {});
        let mut cap = None;
        terminal
            .draw(|frame| {
                let area = frame.area();
                cap = sheeps_chat_proof::render_gate(
                    frame,
                    area,
                    approval.session_id,
                    "sheep",
                    &gate_view,
                    true,
                );
            })
            .unwrap_or_else(|error| match error {});
        let evidence = cap
            .ok_or_else(|| "gate command did not fit for proof rendering".to_owned())?
            .into_evidence();
        if approve {
            store
                .approve_chat_gate(
                    DecideChatApproval {
                        approval_id: approval.id,
                        scope: DecisionScope::Once,
                        decided_by: actor,
                        evidence,
                        note: None,
                        decided_at: now_ts,
                    },
                    &session.flock_id,
                )
                .map_err(|error| error.to_string())?;
        } else {
            store
                .deny_chat_gate(
                    DenyChatApproval {
                        approval_id: approval.id,
                        decided_by: actor,
                        evidence,
                        note: Some("rejected in TUI".to_owned()),
                        decided_at: now_ts,
                    },
                    &session.flock_id,
                )
                .map_err(|error| error.to_string())?;
        }
        return Ok(());
    }

    if let Ok(ulid) = ulid::Ulid::from_string(approval_id) {
        let decided_at_ms = i64::try_from(now).unwrap_or(i64::MAX);
        store
            .decide_approval(DecideApprovalCommand {
                approval_id: ulid,
                expected_state: ApprovalState::Pending,
                approved: approve,
                decided_by: actor,
                decision_reason: (!approve).then(|| "rejected in TUI".to_owned()),
                decided_at_ms,
            })
            .map_err(|error| error.to_string())?;
        return Ok(());
    }

    Err(format!("invalid approval id: {approval_id}"))
}

/// Core event loop: status, labels and reconnects become TUI events.
async fn run_events(client: Arc<dyn HerdrPort>, events: Sender<RuntimeEvent>, known: Known) {
    let filter = EventFilter {
        labels: BTreeMap::from([(SHEEPS_MARKER.to_owned(), "true".to_owned())]),
        terminal: None,
        children_of: None,
    };
    let mut subscription = match client.subscribe(filter).await {
        Ok(subscription) => subscription,
        Err(_) => {
            let _ = events.send(RuntimeEvent::EventsLost);
            return;
        }
    };
    loop {
        let update = match subscription.next().await {
            Ok(update) => update,
            Err(_) => {
                let _ = events.send(RuntimeEvent::EventsLost);
                return;
            }
        };
        match update {
            EventUpdate::Snapshot { terminals, .. } => {
                for record in &terminals {
                    remember_known(&known, record);
                }
                let _ = events.send(RuntimeEvent::Connected);
                for record in &terminals {
                    send_status(&events, &known, record);
                }
            }
            EventUpdate::Event { event, .. } => translate_event(&events, &known, event),
            EventUpdate::Heartbeat { .. } => {}
            EventUpdate::Lagged { .. } | EventUpdate::ReconcileRequired { .. } => {
                let _ = events.send(RuntimeEvent::EventsLost);
            }
            EventUpdate::Disconnected { .. } => {
                let entries: Vec<_> = lock(&known).values().copied().collect();
                for (bot_id, run_id) in entries {
                    let _ = events.send(RuntimeEvent::Disconnected { bot_id, run_id });
                }
            }
        }
    }
}

fn translate_event(events: &Sender<RuntimeEvent>, known: &Known, envelope: EventEnvelope) {
    let key = envelope.terminal.as_ref().map(TerminalRef::as_display);
    match envelope.event {
        HerdrEvent::Created(record) | HerdrEvent::Restarted(record) => {
            remember_known(known, &record);
            send_status(events, known, &record);
        }
        HerdrEvent::Status { status, .. } => {
            let Some(key) = key else { return };
            let Some((bot_id, run_id)) = lock(known).get(&key).copied() else {
                return;
            };
            let status = status.map(|status| status.state).unwrap_or_default();
            let _ = events.send(RuntimeEvent::Status {
                bot_id,
                run_id,
                status,
            });
        }
        HerdrEvent::Labels {
            record: Some(record),
            ..
        } => {
            remember_known(known, &record);
            send_status(events, known, &record);
        }
        HerdrEvent::Size { cols, rows } => {
            let Some(key) = key else { return };
            let Some((bot_id, run_id)) = lock(known).get(&key).copied() else {
                return;
            };
            let _ = events.send(RuntimeEvent::Resized {
                bot_id,
                run_id,
                rows,
                cols,
            });
        }
        HerdrEvent::Finished(finish) => {
            let Some(key) = key else { return };
            let Some((bot_id, run_id)) = lock(known).get(&key).copied() else {
                return;
            };
            let status =
                if finish.exit_code.is_some_and(|code| code != 0) || finish.signal.is_some() {
                    TerminalStatus::Error
                } else {
                    // Exit zero is not human acceptance; the screen does not
                    // infer success and the status stays unknown until verified.
                    TerminalStatus::Unknown
                };
            let _ = events.send(RuntimeEvent::Status {
                bot_id,
                run_id,
                status,
            });
        }
        HerdrEvent::Lost(_) | HerdrEvent::Removed => {
            let Some(key) = key else { return };
            let Some((bot_id, run_id)) = lock(known).get(&key).copied() else {
                return;
            };
            let _ = events.send(RuntimeEvent::Status {
                bot_id,
                run_id,
                status: TerminalStatus::Unknown,
            });
        }
        _ => {}
    }
}

fn send_status(events: &Sender<RuntimeEvent>, known: &Known, record: &TerminalRecord) {
    let key = record.terminal.as_display();
    if let Some((bot_id, run_id)) = lock(known).get(&key).copied() {
        let _ = events.send(RuntimeEvent::Status {
            bot_id,
            run_id,
            status: record
                .status
                .as_ref()
                .map(|status| status.state)
                .unwrap_or_default(),
        });
    }
}

/// Continuous real-screen reads; emits only when the text changes.
async fn poll_screens(
    client: Arc<dyn HerdrPort>,
    known: Known,
    terminals: Terminals,
    events: EventSlot,
) {
    let mut last: HashMap<String, String> = HashMap::new();
    loop {
        tokio::time::sleep(SCREEN_POLL).await;
        let snapshot: Vec<(String, TerminalRef)> = lock(&terminals)
            .iter()
            .map(|(key, terminal)| (key.clone(), terminal.clone()))
            .collect();
        for (key, terminal) in snapshot {
            let Ok(read) = client.read(ReadRequest::screen(terminal)).await else {
                continue;
            };
            if last.get(&key) == Some(&read.text) {
                continue;
            }
            last.insert(key.clone(), read.text.clone());
            let Some((bot_id, run_id)) = lock(&known).get(&key).copied() else {
                continue;
            };
            let sender = lock(&events).clone();
            if let Some(sender) = sender {
                let _ = sender.send(RuntimeEvent::Output {
                    bot_id,
                    run_id,
                    bytes: screen_bytes(&read.text),
                });
            }
        }
    }
}

async fn shutdown_with<ListFut, KillFut>(
    list: impl FnOnce() -> ListFut,
    mut kill: impl FnMut(TerminalRef) -> KillFut,
) -> Result<(), String>
where
    ListFut: Future<Output = Result<Vec<TerminalRecord>, String>>,
    KillFut: Future<Output = Result<(), HerdrError>> + Send + 'static,
{
    let records = list().await?;
    let mut kills = tokio::task::JoinSet::new();
    for record in records {
        if !record.is_live() {
            continue;
        }
        let terminal = record.terminal;
        let fut = kill(terminal.clone());
        kills.spawn(async move { (terminal, fut.await) });
    }
    let mut failures = Vec::new();
    while let Some(joined) = kills.join_next().await {
        match joined {
            Ok((_, Ok(()) | Err(HerdrError::UnknownTerminal(_)))) => {}
            Ok((terminal, Err(error))) => {
                failures.push(format!("{}: {error}", terminal.as_display()));
            }
            Err(error) => {
                failures.push(format!("kill task failed: {error}"));
            }
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "failed to stop {} terminal(s): {}",
            failures.len(),
            failures.join("; ")
        ))
    }
}

fn remember(known: &Known, terminals: &Terminals, record: &TerminalRecord) {
    let (Some(bot_id), Some(run_id)) = (bot_of(record), run_of(record)) else {
        return;
    };
    let key = record.terminal.as_display();
    lock(known).insert(key.clone(), (bot_id, run_id));
    lock(terminals).insert(key, record.terminal.clone());
}

fn terminal_for_bot(known: &Known, terminals: &Terminals, bot_id: BotId) -> Option<TerminalRef> {
    let key = lock(known)
        .iter()
        .find(|(_, (known_bot, _))| *known_bot == bot_id)
        .map(|(key, _)| key.clone())?;
    lock(terminals).get(&key).cloned()
}

/// Authoritative screen bytes for the VT parser: clears and redraws so the
/// pane shows exactly what the core reports (no fabricated history).
fn screen_bytes(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len() + 8);
    bytes.extend_from_slice(b"\x1b[2J\x1b[H");
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            bytes.extend_from_slice(b"\r\n");
        }
        bytes.extend_from_slice(line.trim_end_matches('\r').as_bytes());
    }
    bytes
}

fn err(error: HerdrError) -> String {
    error.to_string()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
#[path = "herdr_runtime_chat_tests.rs"]
mod chat_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use sheeps_herdr::ProgramStatus;

    fn live_record(bot: &str, run: &str, created_ms: u64) -> TerminalRecord {
        TerminalRecord {
            terminal: TerminalRef::local("core-1", format!("t-{bot}")),
            state: TerminalState::Live,
            state_word: "live".into(),
            status: Some(ProgramStatus {
                state: TerminalStatus::Working,
                word: "working".into(),
                kind: None,
                msg: None,
                app: None,
                progress: None,
                title: None,
            }),
            records: BTreeMap::new(),
            reported: true,
            turn: 1,
            parent: None,
            labels: BTreeMap::from([
                (SHEEPS_MARKER.into(), "true".into()),
                (BOT_LABEL.into(), bot.into()),
                (RUN_LABEL.into(), run.into()),
                (ATTEMPT_LABEL.into(), "1".into()),
            ]),
            name: None,
            title: String::new(),
            reason: None,
            exit_code: None,
            signal: None,
            pid: Some(10),
            foreground: None,
            keep: false,
            cols: 120,
            rows: 40,
            created_ms,
            finished_ms: None,
            status_ms: None,
            screen: "exact".into(),
            argv: vec!["opencode".into()],
            cwd: "/home/luis/dev/sheeps".into(),
        }
    }

    #[test]
    fn screen_is_cleared_and_normalized() {
        assert_eq!(
            screen_bytes("one\nb\r\n"),
            b"\x1b[2J\x1b[Hone\r\nb\r\n".to_vec()
        );
    }

    #[test]
    fn shutdown_kills_only_live_terminals_and_surfaces_errors() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let bot1 = BotId::parse("01K46SHEEPS000000000000030").unwrap();
        let bot2 = BotId::parse("01K46SHEEPS000000000000031").unwrap();
        let run1 = RunId::parse("01K46SHEEPS000000000000032").unwrap();
        let run2 = RunId::parse("01K46SHEEPS000000000000033").unwrap();

        let live = live_record(&bot1.to_string(), &run1.to_string(), 1_000);
        let mut finished = live_record(&bot2.to_string(), &run2.to_string(), 1_000);
        finished.state = TerminalState::Finished;

        // Kills live terminals and skips finished ones.
        let killed: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let killed_ref = Arc::clone(&killed);
        let live_clone = live.clone();
        let finished_clone = finished.clone();
        let result = rt.block_on(shutdown_with(
            move || async move { Ok(vec![live_clone, finished_clone]) },
            move |terminal| {
                let killed_ref = Arc::clone(&killed_ref);
                async move {
                    lock(&killed_ref).push(terminal.as_display());
                    Ok(())
                }
            },
        ));
        assert!(result.is_ok());
        assert_eq!(lock(&killed).as_slice(), &[live.terminal.as_display()]);

        // Surfaces list failure honestly.
        let list_err = rt.block_on(shutdown_with(
            || async { Err("herdr-core unavailable: missing hc".to_owned()) },
            |_| async { Ok(()) },
        ));
        assert!(
            list_err
                .unwrap_err()
                .contains("herdr-core unavailable: missing hc")
        );

        // Surfaces kill failure honestly, while ignoring UnknownTerminal.
        let live_gone = live.clone();
        let gone_ok = rt.block_on(shutdown_with(
            move || async move { Ok(vec![live_gone]) },
            |terminal| async move { Err(HerdrError::UnknownTerminal(terminal)) },
        ));
        assert!(gone_ok.is_ok());

        let live_fail = live.clone();
        let kill_err = rt.block_on(shutdown_with(
            move || async move { Ok(vec![live_fail]) },
            |_| async { Err(HerdrError::Transport("broken pipe".into())) },
        ));
        assert!(kill_err.unwrap_err().contains("broken pipe"));
    }

    #[test]
    fn shutdown_kills_live_terminals_concurrently() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("runtime");
        let bot1 = BotId::parse("01K46SHEEPS000000000000040").unwrap();
        let bot2 = BotId::parse("01K46SHEEPS000000000000041").unwrap();
        let run1 = RunId::parse("01K46SHEEPS000000000000042").unwrap();
        let run2 = RunId::parse("01K46SHEEPS000000000000043").unwrap();
        let live1 = live_record(&bot1.to_string(), &run1.to_string(), 1_000);
        let live2 = live_record(&bot2.to_string(), &run2.to_string(), 1_001);

        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let killed: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let killed_ref = Arc::clone(&killed);
        let result = rt.block_on(async {
            tokio::time::timeout(
                Duration::from_secs(2),
                shutdown_with(
                    move || async move { Ok(vec![live1, live2]) },
                    move |terminal| {
                        let barrier = Arc::clone(&barrier);
                        let killed_ref = Arc::clone(&killed_ref);
                        async move {
                            barrier.wait().await;
                            lock(&killed_ref).push(terminal.as_display());
                            Ok(())
                        }
                    },
                ),
            )
            .await
        });
        assert!(
            result.expect("concurrent kills must not deadlock").is_ok(),
            "all concurrent kills should succeed"
        );
        assert_eq!(lock(&killed).len(), 2);
    }

    #[test]
    fn resize_and_send_mouse_dispatch_to_bound_terminal() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let bot = BotId::parse("01K46SHEEPS000000000000050").unwrap();
        let run = RunId::parse("01K46SHEEPS000000000000051").unwrap();
        let record = live_record(&bot.to_string(), &run.to_string(), 1_000);
        let known: Known = Arc::new(Mutex::new(HashMap::new()));
        let terminals: Terminals = Arc::new(Mutex::new(HashMap::new()));
        remember(&known, &terminals, &record);

        let bound = terminal_for_bot(&known, &terminals, bot).expect("bound terminal");
        let resized = Arc::new(Mutex::new(None));
        let resized_slot = Arc::clone(&resized);
        let res = rt.block_on(resize_with(bound.clone(), 42, 132, |t, r, c| {
            let resized_slot = Arc::clone(&resized_slot);
            async move {
                *resized_slot.lock().unwrap() = Some((t.as_display(), r, c));
                Ok(())
            }
        }));
        assert!(res.is_ok());
        assert_eq!(
            *resized.lock().unwrap(),
            Some((bound.as_display(), 42, 132))
        );

        let mouse_bytes = Arc::new(Mutex::new(None));
        let mouse_slot = Arc::clone(&mouse_bytes);
        let mouse_res = rt.block_on(send_mouse_with(bound.clone(), b"\x1b[<0;10;5M", |t, b| {
            let captured = b.to_vec();
            let mouse_slot = Arc::clone(&mouse_slot);
            async move {
                *mouse_slot.lock().unwrap() = Some((t.as_display(), captured));
                Ok(())
            }
        }));
        assert!(mouse_res.is_ok());
        assert_eq!(
            *mouse_bytes.lock().unwrap(),
            Some((bound.as_display(), b"\x1b[<0;10;5M".to_vec()))
        );
    }

    #[test]
    fn store_approve_and_reject_project_and_clear_pending_approvals() {
        use sheeps_core::chat::{
            ActionCommand, ActionKind, ChatApproval, ChatApprovalId, MessageId, Origin, Part,
            PartId, QueueItemId, RiskClass, SessionId, Turn, TurnId,
        };
        use sheeps_store::chat_model::{
            NewChatApproval, NewChatMessage, NewChatPart, NewChatSession, NewQueueItem,
            SubmitChatMessage,
        };

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("state.sqlite3");
        let mut store = Store::open(&path).expect("open store");
        let now = Timestamp::from_millis(10_000);
        let bot_id = BotId::parse("01K46SHEEPS000000000000060").unwrap();
        let session_id = SessionId::from_ulid(ulid::Ulid::new());
        store
            .create_chat_session(NewChatSession {
                id: session_id,
                flock_id: "flock-tui".into(),
                bot_id: "mimosa".into(),
                title: "/tmp/ws".into(),
                adapter_id: "opencode".into(),
                created_at: now,
            })
            .expect("create session");
        store
            .pin_chat_sheep_bot_id(session_id, bot_id)
            .expect("pin bot");

        let msg_id = MessageId::from_ulid(ulid::Ulid::new());
        let item_id = QueueItemId::from_ulid(ulid::Ulid::new());
        store
            .submit_chat_message(
                SubmitChatMessage {
                    session_id,
                    message: NewChatMessage {
                        id: msg_id,
                        turn_id: None,
                        origin: Origin::Human,
                        author_id: Some("tester".to_owned()),
                        reply_to: None,
                        parts: vec![NewChatPart {
                            id: PartId::from_ulid(ulid::Ulid::new()),
                            ordinal: 0,
                            part: Part::Text {
                                text: "run".to_owned(),
                                markdown: false,
                            },
                        }],
                        created_at: now,
                    },
                    queue: Some(NewQueueItem {
                        id: item_id,
                        body: "run".to_owned(),
                        created_at: now,
                        retry_of: None,
                    }),
                },
                now,
            )
            .expect("submit message");
        store
            .claim_chat_item(session_id, now)
            .expect("claim item")
            .expect("claimed");
        let turn_id = TurnId::from_ulid(ulid::Ulid::new());
        store
            .record_chat_dispatch(
                item_id,
                Turn::pending(
                    turn_id,
                    session_id,
                    msg_id,
                    item_id,
                    1,
                    format!("n_{turn_id}"),
                    now,
                ),
                Timestamp::from_millis(now.as_millis().saturating_add(90_000)),
                now,
            )
            .expect("record dispatch");

        let app_id_1 = ChatApprovalId::from_ulid(ulid::Ulid::new());
        let cmd_1 = ActionCommand::new(
            ActionKind::Exec,
            vec!["echo".into(), "hi".into()],
            "/tmp/ws",
            vec![],
        )
        .expect("cmd");
        let approval_1 = ChatApproval::request(
            app_id_1,
            session_id,
            Some(turn_id),
            cmd_1,
            RiskClass::Execute,
            Some("run echo".into()),
            "v1",
            now,
            60_000,
        )
        .expect("approval");
        store
            .request_chat_approval(
                NewChatApproval {
                    flock_id: "flock-tui".into(),
                    approval: approval_1,
                },
                now,
            )
            .expect("insert approval");
        drop(store);

        let pending = read_pending_approvals(Some(&path), 10_000);
        assert!(pending.contains_key(&bot_id));
        assert_eq!(pending[&bot_id].id, app_id_1.to_string());

        decide_approval_in_store(&path, bot_id, &app_id_1.to_string(), true, 10_500)
            .expect("approve chat gate");
        let after = read_pending_approvals(Some(&path), 10_500);
        assert!(!after.contains_key(&bot_id));

        let app_id_2 = ChatApprovalId::from_ulid(ulid::Ulid::new());
        let cmd_2 = ActionCommand::new(ActionKind::Exec, vec!["ls".into()], "/tmp/ws", vec![])
            .expect("cmd2");
        let approval_2 = ChatApproval::request(
            app_id_2,
            session_id,
            Some(turn_id),
            cmd_2,
            RiskClass::Execute,
            Some("list".into()),
            "v1",
            now,
            60_000,
        )
        .expect("approval2");
        let mut store = Store::open(&path).expect("reopen store");
        store
            .request_chat_approval(
                NewChatApproval {
                    flock_id: "flock-tui".into(),
                    approval: approval_2,
                },
                now,
            )
            .expect("insert approval2");
        drop(store);
        decide_approval_in_store(&path, bot_id, &app_id_2.to_string(), false, 10_600)
            .expect("reject chat gate");
        assert!(read_pending_approvals(Some(&path), 10_600).is_empty());
    }
}
