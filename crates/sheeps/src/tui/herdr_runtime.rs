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

use sheeps_core::ids::{BotId, RunId};
use sheeps_herdr::{
    ATTEMPT_LABEL, BOT_LABEL, EventEnvelope, EventFilter, EventUpdate, HerdrClient, HerdrConfig,
    HerdrError, HerdrEvent, HerdrPort, RUN_LABEL, ReadRequest, SHEEPS_MARKER, SendRequest,
    TerminalFilter, TerminalRecord, TerminalRef, TerminalState, TerminalStatus,
};
use sheeps_store::{BotRecord, ReaderStore};

use super::canvas::MessageEvent;
use super::message_feed::MessageFeed;
use super::runtime::{RuntimeEvent, RuntimePort, TerminalBinding};
use super::state::{
    Accessory, BotStatus, BotView, ConnectionState, Snapshot, ThreadKind, ThreadView, WorkspaceView,
};

/// Optional presentation labels written by the run producer.
const NAME_LABEL: &str = "sheeps.name";
const PROVIDER_LABEL: &str = "sheeps.provider";
const WORKSPACE_LABEL: &str = "sheeps.workspace";
const TASK_LABEL: &str = "sheeps.task";

/// Reply timeout for the actor. JSON-RPC requests have their own timeout;
/// this is the safety net against a stuck actor.
const ACTOR_TIMEOUT: Duration = Duration::from_secs(45);
/// Poll interval for reading the real screen of bound terminals.
const SCREEN_POLL: Duration = Duration::from_millis(400);

type Reply<T> = Sender<Result<T, String>>;
type Known = Arc<Mutex<HashMap<String, (BotId, RunId)>>>;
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
    client: Arc<HerdrClient>,
    state_path: StatePath,
    known: Known,
    terminals: Terminals,
    events: EventSlot,
    poller: Option<tokio::task::JoinHandle<()>>,
}

impl Worker {
    fn new(config: HerdrConfig, state_path: StatePath) -> Self {
        let client = Arc::new(HerdrClient::new(config));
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
            Request::SendMouse(_, _, reply) => {
                let _ = reply.send(Err(
                    "the core protocol does not accept raw mouse input; use observe mode".into(),
                ));
            }
            Request::Resize(_, _, _, reply) => {
                let _ = reply.send(Err(
                    "the core protocol does not expose terminal resizing".into()
                ));
            }
            Request::Approve(_, _, reply) => {
                let _ = reply.send(Err(
                    "approval belongs to the gate coordinator, not to the core adapter".into(),
                ));
            }
            Request::Reject(_, _, reply) => {
                let _ = reply.send(Err(
                    "rejection belongs to the gate coordinator, not to the core adapter".into(),
                ));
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
        let registered = read_registered_bots(lock(&self.state_path).as_deref());
        Ok(project_with_registered(
            &records,
            &registered,
            &self.known,
            now_ms(),
        ))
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
}

/// Core event loop: status, labels and reconnects become TUI events.
async fn run_events(client: Arc<HerdrClient>, events: Sender<RuntimeEvent>, known: Known) {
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
    client: Arc<HerdrClient>,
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
    KillFut: Future<Output = Result<(), HerdrError>>,
{
    let records = list().await?;
    let mut failures = Vec::new();
    for record in records {
        if !record.is_live() {
            continue;
        }
        let terminal = record.terminal;
        match kill(terminal.clone()).await {
            Ok(()) | Err(HerdrError::UnknownTerminal(_)) => {}
            Err(error) => {
                failures.push(format!("{}: {error}", terminal.as_display()));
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

fn read_registered_bots(state_path: Option<&std::path::Path>) -> Vec<BotRecord> {
    let Some(path) = state_path else {
        return Vec::new();
    };
    let Ok(reader) = ReaderStore::open(path) else {
        return Vec::new();
    };
    reader.list_all_bots(false).unwrap_or_default()
}

#[cfg(test)]
fn project(records: &[TerminalRecord], known: &Known, now_ms: u64) -> Snapshot {
    project_with_registered(records, &[], known, now_ms)
}

fn project_with_registered(
    records: &[TerminalRecord],
    registered: &[BotRecord],
    known: &Known,
    now_ms: u64,
) -> Snapshot {
    let registered_by_id: HashMap<BotId, &BotRecord> = registered
        .iter()
        .filter(|bot| bot.archived_at_ms.is_none())
        .map(|bot| (bot.bot_id, bot))
        .collect();

    let mut latest: HashMap<BotId, &TerminalRecord> = HashMap::new();
    for record in records {
        let Some(bot_id) = bot_of(record) else {
            continue;
        };
        // A finished chat terminal never defines a tile: it has no run and
        // nothing left to show.
        if run_of(record).is_none() && !record.is_live() {
            continue;
        }
        let replace = latest
            .get(&bot_id)
            .is_none_or(|current| projection_rank(record) >= projection_rank(current));
        if replace {
            latest.insert(bot_id, record);
        }
        remember_known(known, record);
    }

    let mut bots: Vec<BotView> = latest
        .iter()
        .map(|(&bot_id, record)| {
            let store_bot = registered_by_id.get(&bot_id).copied();
            bot_view(bot_id, record, store_bot, now_ms)
        })
        .collect();

    for bot in registered {
        if bot.archived_at_ms.is_some() || latest.contains_key(&bot.bot_id) {
            continue;
        }
        bots.push(registered_bot_view(bot));
    }

    bots.sort_by_key(|bot| (bot.status.rank(), bot.name.to_lowercase()));

    let mut grouped: BTreeMap<String, Vec<BotId>> = BTreeMap::new();
    for bot in &bots {
        grouped
            .entry(bot.workspace.clone())
            .or_default()
            .push(bot.id);
    }
    let workspaces = grouped
        .into_iter()
        .map(|(path, bot_ids)| workspace_view(path, bot_ids))
        .collect();

    Snapshot {
        workspaces,
        bots,
        connection: ConnectionState::Connected,
    }
}

/// Which terminal defines a bot's tile: a run-bound terminal before a chat
/// terminal (the same preference `attach_target` uses), then the newest.
fn projection_rank(record: &TerminalRecord) -> (bool, u64) {
    (run_of(record).is_some(), record.created_ms)
}

fn workspace_view(path: String, bot_ids: Vec<BotId>) -> WorkspaceView {
    let name = std::path::Path::new(&path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.clone());
    let thread_id = format!("{path}#main");
    WorkspaceView {
        workspace: path.clone(),
        name,
        path: path.clone(),
        expanded: true,
        threads: vec![ThreadView {
            workspace: path,
            id: thread_id,
            name: "main".into(),
            kind: ThreadKind::Channel,
            expanded: true,
            bot_ids: bot_ids.clone(),
            unread: 0,
        }],
        bot_ids,
    }
}

fn bot_view(
    bot_id: BotId,
    record: &TerminalRecord,
    registered: Option<&BotRecord>,
    now_ms: u64,
) -> BotView {
    let name = record
        .name
        .clone()
        .or_else(|| record.labels.get(NAME_LABEL).cloned())
        .or_else(|| registered.map(|bot| bot.name.clone()))
        .unwrap_or_else(|| short_name(bot_id));
    let provider = record
        .labels
        .get(PROVIDER_LABEL)
        .cloned()
        .or_else(|| registered.and_then(|bot| bot.provider.clone()))
        .unwrap_or_else(|| "hc".into());
    let workspace = record
        .labels
        .get(WORKSPACE_LABEL)
        .cloned()
        .or_else(|| registered.and_then(|bot| bot.workspace.clone()))
        .unwrap_or_else(|| record.cwd.clone());
    let task = record
        .labels
        .get(TASK_LABEL)
        .cloned()
        .filter(|task| !task.is_empty())
        .or_else(|| {
            let title = record.title.trim();
            if title.is_empty() {
                None
            } else {
                Some(title.to_owned())
            }
        })
        .unwrap_or_else(|| record.argv.join(" "));
    let ended = record.finished_ms.unwrap_or(now_ms);
    BotView {
        id: bot_id,
        name,
        provider,
        workspace,
        status: bot_status(record),
        task,
        elapsed: Duration::from_millis(ended.saturating_sub(record.created_ms)),
        accessory: Accessory::None,
        unread: false,
        seen: true,
        run_id: run_of(record),
        cost_usd: 0.0,
        acceptance_criteria: Vec::new(),
        approval: None,
    }
}

fn registered_bot_view(bot: &BotRecord) -> BotView {
    let provider = bot
        .provider
        .clone()
        .filter(|provider| !provider.is_empty())
        .unwrap_or_else(|| "unassigned".into());
    let workspace = bot
        .workspace
        .clone()
        .filter(|workspace| !workspace.is_empty())
        .unwrap_or_else(|| "default".into());
    let task = bot
        .role
        .clone()
        .filter(|role| !role.is_empty())
        .unwrap_or_else(|| "idle".into());
    BotView {
        id: bot.bot_id,
        name: bot.name.clone(),
        provider,
        workspace,
        status: BotStatus::Idle,
        task,
        elapsed: Duration::ZERO,
        accessory: Accessory::None,
        unread: false,
        seen: true,
        run_id: None,
        cost_usd: 0.0,
        acceptance_criteria: Vec::new(),
        approval: None,
    }
}

fn bot_status(record: &TerminalRecord) -> BotStatus {
    match record.state {
        TerminalState::Live => BotStatus::from_terminal(
            record
                .status
                .as_ref()
                .map(|status| status.state)
                .unwrap_or_default(),
            false,
            false,
        ),
        TerminalState::Finished => match (record.exit_code, record.signal) {
            // `Done` in the TUI means "ready for review", never success.
            (Some(0), None) => BotStatus::Done,
            (Some(_), _) | (None, Some(_)) => BotStatus::Failed,
            // Without an exit code there is evidence of neither success nor failure.
            (None, None) => BotStatus::Unknown,
        },
        TerminalState::Unknown => BotStatus::Unknown,
    }
}

fn binding_from_record(record: &TerminalRecord) -> Option<TerminalBinding> {
    Some(TerminalBinding {
        terminal_id: record.terminal.as_display(),
        run_id: run_of(record)?,
        attempt: record
            .labels
            .get(ATTEMPT_LABEL)
            .and_then(|value| value.parse().ok())
            .unwrap_or(1),
        provider: record
            .labels
            .get(PROVIDER_LABEL)
            .cloned()
            .unwrap_or_else(|| "hc".into()),
        workspace: record
            .labels
            .get(WORKSPACE_LABEL)
            .cloned()
            .unwrap_or_else(|| record.cwd.clone()),
    })
}

/// Attach notice for a sheep whose only terminal is a chat terminal. Chat
/// terminals carry `sheeps.bot_id` but no run, so they are shown on the canvas
/// and are never attached from here.
const CHAT_TERMINAL_NOTICE: &str =
    "this sheep is in a chat session; open it with `sheeps chat --bot <name>`";

/// The newest run-bound terminal of a bot. A chat terminal has no run and is
/// never selected here: attaching or reading it would treat it as a run.
fn newest_for_bot(records: &[TerminalRecord], bot_id: BotId) -> Option<&TerminalRecord> {
    records
        .iter()
        .filter(|record| bot_of(record) == Some(bot_id))
        .filter(|record| run_of(record).is_some())
        .max_by_key(|record| record.created_ms)
}

/// The terminal the canvas may attach to. `Ok(None)` when the bot has no
/// terminal at all; an error (with an explanation) when its only terminal is a
/// chat terminal, which the canvas shows but cannot attach to.
fn attach_target(
    records: &[TerminalRecord],
    bot_id: BotId,
) -> Result<Option<&TerminalRecord>, String> {
    if let Some(record) = newest_for_bot(records, bot_id) {
        return Ok(Some(record));
    }
    if records.iter().any(|record| bot_of(record) == Some(bot_id)) {
        return Err(CHAT_TERMINAL_NOTICE.into());
    }
    Ok(None)
}

fn remember(known: &Known, terminals: &Terminals, record: &TerminalRecord) {
    let (Some(bot_id), Some(run_id)) = (bot_of(record), run_of(record)) else {
        return;
    };
    let key = record.terminal.as_display();
    lock(known).insert(key.clone(), (bot_id, run_id));
    lock(terminals).insert(key, record.terminal.clone());
}

fn remember_known(known: &Known, record: &TerminalRecord) {
    let (Some(bot_id), Some(run_id)) = (bot_of(record), run_of(record)) else {
        return;
    };
    lock(known).insert(record.terminal.as_display(), (bot_id, run_id));
}

fn bot_of(record: &TerminalRecord) -> Option<BotId> {
    record
        .labels
        .get(SHEEPS_MARKER)
        .filter(|value| value.as_str() == "true")?;
    record
        .labels
        .get(BOT_LABEL)
        .and_then(|value| BotId::parse(value).ok())
}

fn run_of(record: &TerminalRecord) -> Option<RunId> {
    record
        .labels
        .get(RUN_LABEL)
        .and_then(|value| RunId::parse(value).ok())
}

fn terminal_for_bot(known: &Known, terminals: &Terminals, bot_id: BotId) -> Option<TerminalRef> {
    let key = lock(known)
        .iter()
        .find(|(_, (known_bot, _))| *known_bot == bot_id)
        .map(|(key, _)| key.clone())?;
    lock(terminals).get(&key).cloned()
}

fn short_name(bot_id: BotId) -> String {
    let raw = bot_id.to_string();
    let tail: String = raw.chars().rev().take(4).collect();
    let tail: String = tail.chars().rev().collect();
    format!("sheep-{}", tail.to_lowercase())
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

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
#[path = "herdr_runtime_chat_tests.rs"]
mod chat_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use sheeps_herdr::ProgramStatus;

    fn record(bot: &str, run: &str, created_ms: u64) -> TerminalRecord {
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
                (PROVIDER_LABEL.into(), "opencode".into()),
                (WORKSPACE_LABEL.into(), "/home/luis/dev/sheeps".into()),
                (TASK_LABEL.into(), "review auth".into()),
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
    fn projects_real_terminals_into_bots_and_workspaces() {
        let bot = BotId::parse("01K46SHEEPS000000000000001").unwrap();
        let run = RunId::parse("01K46SHEEPS000000000000002").unwrap();
        let records = vec![record(&bot.to_string(), &run.to_string(), 1_000)];
        let known = Arc::new(Mutex::new(HashMap::new()));
        let snapshot = project(&records, &known, 2_500);
        assert_eq!(snapshot.bots.len(), 1);
        assert_eq!(snapshot.bots[0].name, "sheep-0001");
        assert_eq!(snapshot.bots[0].status, BotStatus::Working);
        assert_eq!(snapshot.bots[0].elapsed, Duration::from_millis(1_500));
        assert_eq!(snapshot.workspaces.len(), 1);
        assert_eq!(snapshot.workspaces[0].threads[0].bot_ids, vec![bot]);
    }

    #[test]
    fn zero_exit_is_not_success_without_verification() {
        let bot = BotId::parse("01K46SHEEPS000000000000001").unwrap();
        let run = RunId::parse("01K46SHEEPS000000000000002").unwrap();
        let mut finished = record(&bot.to_string(), &run.to_string(), 1_000);
        finished.state = TerminalState::Finished;
        finished.exit_code = Some(0);
        finished.finished_ms = Some(4_000);
        assert_eq!(bot_status(&finished), BotStatus::Done);
        finished.exit_code = Some(2);
        assert_eq!(bot_status(&finished), BotStatus::Failed);
    }

    #[test]
    fn binding_uses_canonical_labels() {
        let bot = BotId::parse("01K46SHEEPS000000000000001").unwrap();
        let run = RunId::parse("01K46SHEEPS000000000000002").unwrap();
        let binding = binding_from_record(&record(&bot.to_string(), &run.to_string(), 1)).unwrap();
        assert_eq!(binding.run_id, run);
        assert_eq!(binding.provider, "opencode");
        assert_eq!(binding.workspace, "/home/luis/dev/sheeps");
        assert!(binding.terminal_id.contains("t-"));
    }

    #[test]
    fn screen_is_cleared_and_normalized() {
        assert_eq!(
            screen_bytes("one\nb\r\n"),
            b"\x1b[2J\x1b[Hone\r\nb\r\n".to_vec()
        );
    }

    fn registered_bot(
        bot_id: BotId,
        name: &str,
        role: Option<&str>,
        provider: Option<&str>,
        workspace: Option<&str>,
    ) -> BotRecord {
        BotRecord {
            bot_id,
            name: name.into(),
            role: role.map(str::to_owned),
            provider: provider.map(str::to_owned),
            workspace: workspace.map(str::to_owned),
            policy_version: None,
            archived_at_ms: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        }
    }

    #[test]
    fn projects_registered_bots_without_live_terminals_as_idle() {
        let bot = BotId::parse("01K46SHEEPS000000000000010").unwrap();
        let registered = vec![registered_bot(
            bot,
            "luna",
            Some("code review"),
            Some("claude"),
            Some("/home/luis/dev/sheeps"),
        )];
        let known = Arc::new(Mutex::new(HashMap::new()));
        let snapshot = project_with_registered(&[], &registered, &known, 2_500);
        assert_eq!(snapshot.bots.len(), 1);
        assert_eq!(snapshot.bots[0].id, bot);
        assert_eq!(snapshot.bots[0].name, "luna");
        assert_eq!(snapshot.bots[0].provider, "claude");
        assert_eq!(snapshot.bots[0].workspace, "/home/luis/dev/sheeps");
        assert_eq!(snapshot.bots[0].status, BotStatus::Idle);
        assert_eq!(snapshot.bots[0].task, "code review");
        assert!(snapshot.bots[0].run_id.is_none());
        assert_eq!(snapshot.workspaces.len(), 1);
        assert_eq!(snapshot.workspaces[0].bot_ids, vec![bot]);
    }

    #[test]
    fn merges_live_terminal_with_registered_bot_without_duplicating() {
        let live_id = BotId::parse("01K46SHEEPS000000000000011").unwrap();
        let idle_id = BotId::parse("01K46SHEEPS000000000000012").unwrap();
        let run = RunId::parse("01K46SHEEPS000000000000013").unwrap();
        let records = vec![record(&live_id.to_string(), &run.to_string(), 1_000)];
        let registered = vec![
            registered_bot(
                live_id,
                "stella",
                Some("backend"),
                Some("codex"),
                Some("/home/luis/dev/sheeps"),
            ),
            registered_bot(idle_id, "clara", None, Some("gemini"), None),
        ];
        let known = Arc::new(Mutex::new(HashMap::new()));
        let snapshot = project_with_registered(&records, &registered, &known, 2_500);
        assert_eq!(snapshot.bots.len(), 2);
        // Working ranks before Idle.
        assert_eq!(snapshot.bots[0].id, live_id);
        assert_eq!(snapshot.bots[0].name, "stella");
        assert_eq!(snapshot.bots[0].status, BotStatus::Working);
        assert_eq!(snapshot.bots[0].run_id, Some(run));
        assert_eq!(snapshot.bots[1].id, idle_id);
        assert_eq!(snapshot.bots[1].name, "clara");
        assert_eq!(snapshot.bots[1].status, BotStatus::Idle);
        assert_eq!(snapshot.bots[1].workspace, "default");
        assert_eq!(snapshot.bots[1].task, "idle");
    }

    #[test]
    fn read_registered_bots_reads_active_only_from_store() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("state.sqlite3");
        assert!(read_registered_bots(Some(&path)).is_empty());

        let active_id = BotId::parse("01K46SHEEPS000000000000020").unwrap();
        let archived_id = BotId::parse("01K46SHEEPS000000000000021").unwrap();
        let mut store = sheeps_store::Store::open(&path).expect("open store");
        store
            .create_bot(sheeps_store::NewBot {
                bot_id: active_id,
                name: "flora".into(),
                role: Some("qa".into()),
                provider: Some("codex".into()),
                workspace: Some("/repo".into()),
                policy_version: None,
                created_at_ms: 1_000,
            })
            .expect("create active");
        store
            .create_bot(sheeps_store::NewBot {
                bot_id: archived_id,
                name: "old".into(),
                role: None,
                provider: None,
                workspace: None,
                policy_version: None,
                created_at_ms: 1_001,
            })
            .expect("create archived");
        store.archive_bot(archived_id, 2_000).expect("archive");
        drop(store);

        let bots = read_registered_bots(Some(&path));
        assert_eq!(bots.len(), 1);
        assert_eq!(bots[0].bot_id, active_id);
        assert_eq!(bots[0].name, "flora");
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

        let live = record(&bot1.to_string(), &run1.to_string(), 1_000);
        let mut finished = record(&bot2.to_string(), &run2.to_string(), 1_000);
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
}
