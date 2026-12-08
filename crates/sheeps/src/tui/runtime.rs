//! Real terminal port, isolated from the TUI and `sheeps-herdr`.
//!
//! The runtime delivers bytes/deltas, status and canonical binding. The TUI keeps a
//! VT parser per run; no layer transforms the output into a transcript.

use std::num::NonZeroU16;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use sheeps_core::ids::{BotId, RunId};
use sheeps_herdr::TerminalStatus;

#[cfg(test)]
use super::state::BotStatus;
#[cfg(test)]
use super::state::next_run_id;
#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use std::sync::Arc;
#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(test)]
use std::sync::mpsc::{self, Sender};

#[derive(Debug, Clone)]
pub struct TerminalBinding {
    pub terminal_id: String,
    pub run_id: RunId,
    pub attempt: u32,
    pub provider: String,
    pub workspace: String,
}

/// Maximum scrollback lines retained by each embedded VT parser.
pub(crate) const TERMINAL_SCROLLBACK_CAPACITY: usize = 2_000;

/// VT parser per run. The TUI owns this grid; the runtime delivers only bytes.
pub struct TerminalSession {
    pub binding: TerminalBinding,
    parser: vt100::Parser,
}

impl TerminalSession {
    pub fn new(binding: TerminalBinding, rows: u16, cols: u16) -> Self {
        Self {
            binding,
            parser: vt100::Parser::new(
                NonZeroU16::new(rows.max(1)).unwrap(),
                NonZeroU16::new(cols.max(1)).unwrap(),
                TERMINAL_SCROLLBACK_CAPACITY,
            ),
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        self.parser.set_size(
            NonZeroU16::new(rows.max(1)).unwrap(),
            NonZeroU16::new(cols.max(1)).unwrap(),
        );
    }

    pub fn set_scrollback(&mut self, offset: usize) {
        self.parser.screen_mut().set_scrollback(offset);
    }

    pub fn screen(&self) -> &vt100::Screen {
        self.parser.screen()
    }
}

#[derive(Debug, Clone)]
pub enum RuntimeEvent {
    Output {
        bot_id: BotId,
        run_id: RunId,
        bytes: Vec<u8>,
    },
    Status {
        bot_id: BotId,
        run_id: RunId,
        status: TerminalStatus,
    },
    Resized {
        bot_id: BotId,
        run_id: RunId,
        rows: u16,
        cols: u16,
    },
    Disconnected {
        bot_id: BotId,
        run_id: RunId,
    },
    EventsLost,
    Connected,
}

pub trait RuntimePort: Send {
    fn snapshot(&mut self) -> Result<super::state::Snapshot, String>;
    fn bind_terminal(&mut self, bot_id: BotId) -> Result<Option<TerminalBinding>, String>;
    /// Authoritative snapshot of the grid at bind/reconnection time.
    fn terminal_snapshot(&mut self, bot_id: BotId) -> Result<Vec<u8>, String>;
    fn subscribe(&mut self) -> Result<Receiver<RuntimeEvent>, String>;
    fn send_input(&mut self, bot_id: BotId, bytes: Vec<u8>) -> Result<(), String>;
    fn send_mouse(&mut self, bot_id: BotId, bytes: Vec<u8>) -> Result<(), String>;
    fn resize(&mut self, bot_id: BotId, rows: u16, cols: u16) -> Result<(), String>;
    fn approve(&mut self, bot_id: BotId, approval_id: &str) -> Result<(), String>;
    fn reject(&mut self, bot_id: BotId, approval_id: &str) -> Result<(), String>;
    /// Messages exchanged since the last call, between sheep and with the
    /// foreman, for the canvas to animate. Sources that cannot observe
    /// messages keep the empty default, so the canvas draws none rather than
    /// inventing traffic.
    ///
    /// Contract for implementors:
    /// - the source keeps a bounded queue and drops the oldest events when it
    ///   is full, so an unattended TUI cannot grow memory;
    /// - each call returns and removes what is queued (drain semantics);
    /// - the TUI calls this on every poll even while the canvas is closed, and
    ///   discards the result then, so events never pile up or show up late
    ///   when the canvas is reopened.
    fn drain_message_events(&mut self) -> Vec<super::canvas::MessageEvent> {
        Vec::new()
    }
    /// Whether the canvas is on screen. A source that reads a store polls only
    /// while it is open; reopening starts again from the end of the traffic.
    fn set_canvas_open(&mut self, _open: bool) {}
    /// Explicitly stop the runtime and its agents. Detaching the TUI must not
    /// call this; only the quit confirmation does.
    fn shutdown(&mut self) -> Result<(), String> {
        Ok(())
    }
}

/// Runtime used while the real adapter (`sheeps-herdr`) is not wired up.
///
/// It does not invent bots, terminals or approvals: every operation returns an
/// explicit error and the TUI opens in an empty state with that reason visible.
pub struct UnavailableRuntime {
    reason: String,
}

impl UnavailableRuntime {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }

    fn unavailable<T>(&self) -> Result<T, String> {
        Err(self.reason.clone())
    }
}

impl RuntimePort for UnavailableRuntime {
    fn snapshot(&mut self) -> Result<super::state::Snapshot, String> {
        self.unavailable()
    }

    fn bind_terminal(&mut self, _bot_id: BotId) -> Result<Option<TerminalBinding>, String> {
        self.unavailable()
    }

    fn terminal_snapshot(&mut self, _bot_id: BotId) -> Result<Vec<u8>, String> {
        self.unavailable()
    }

    fn subscribe(&mut self) -> Result<Receiver<RuntimeEvent>, String> {
        self.unavailable()
    }

    fn send_input(&mut self, _bot_id: BotId, _bytes: Vec<u8>) -> Result<(), String> {
        self.unavailable()
    }

    fn send_mouse(&mut self, _bot_id: BotId, _bytes: Vec<u8>) -> Result<(), String> {
        self.unavailable()
    }

    fn resize(&mut self, _bot_id: BotId, _rows: u16, _cols: u16) -> Result<(), String> {
        self.unavailable()
    }

    fn approve(&mut self, _bot_id: BotId, _approval_id: &str) -> Result<(), String> {
        self.unavailable()
    }

    fn reject(&mut self, _bot_id: BotId, _approval_id: &str) -> Result<(), String> {
        self.unavailable()
    }
}

#[derive(Debug, Clone)]
pub struct Approval {
    pub id: String,
    pub action: String,
    pub destination: String,
    pub payload: String,
    pub expires_in: Duration,
}

#[cfg(test)]
#[derive(Debug, Clone)]
struct MockState {
    binding: TerminalBinding,
    status: TerminalStatus,
    elapsed: Duration,
    frame: u64,
}

#[cfg(test)]
pub struct MockRuntime {
    selected: Option<BotId>,
    sessions: HashMap<BotId, MockState>,
    sender: Sender<RuntimeEvent>,
    receiver: Option<Receiver<RuntimeEvent>>,
    last_snapshot: super::state::Snapshot,
    shutdown_flag: Option<Arc<AtomicBool>>,
}

#[cfg(test)]
impl MockRuntime {
    pub fn new() -> Self {
        let (sender, receiver) = mpsc::channel();
        let snapshot = super::state::mock_snapshot(None);
        Self {
            selected: None,
            sessions: HashMap::new(),
            sender,
            receiver: Some(receiver),
            last_snapshot: snapshot,
            shutdown_flag: None,
        }
    }

    pub fn with_shutdown_flag(mut self, flag: Arc<AtomicBool>) -> Self {
        self.shutdown_flag = Some(flag);
        self
    }

    fn ensure_session(&mut self, bot_id: BotId) -> Result<(), String> {
        if self.sessions.contains_key(&bot_id) {
            return Ok(());
        }
        let snapshot = super::state::mock_snapshot(Some(bot_id));
        let bot = snapshot
            .bots
            .iter()
            .find(|bot| bot.id == bot_id)
            .ok_or("unknown bot")?;
        let run_id = bot.run_id.unwrap_or_else(next_run_id);
        self.sessions.insert(
            bot_id,
            MockState {
                binding: TerminalBinding {
                    terminal_id: format!("mock-{bot_id}-{run_id}"),
                    run_id,
                    attempt: 1,
                    provider: bot.provider.clone(),
                    workspace: bot.workspace.clone(),
                },
                status: match bot.status {
                    BotStatus::Working | BotStatus::Preparing => TerminalStatus::Working,
                    BotStatus::Blocked => TerminalStatus::Blocked,
                    BotStatus::Failed => TerminalStatus::Error,
                    BotStatus::Done => TerminalStatus::Done,
                    BotStatus::Idle => TerminalStatus::Idle,
                    BotStatus::Unknown => TerminalStatus::Unknown,
                },
                elapsed: Duration::ZERO,
                frame: 0,
            },
        );
        Ok(())
    }

    fn intro(&self, bot_id: BotId) -> Result<Vec<u8>, String> {
        let session = self.sessions.get(&bot_id).ok_or("terminal not bound")?;
        let snapshot = super::state::mock_snapshot(Some(bot_id));
        let bot = snapshot
            .bots
            .iter()
            .find(|bot| bot.id == bot_id)
            .ok_or("unknown bot")?;
        let name = bot.name.replace('&', "&&");
        let provider = bot.provider.replace('&', "&&");
        Ok(format!(
            "\x1b[?1049h\x1b[2J\x1b[H\x1b[1;38;5;114m{name} - test terminal\x1b[0m\r\n\
             provider: {provider}  -  run: {}\r\n\
             \x1b[2mTest fixture; no data leaves here for production.\x1b[0m\r\n\r\n\
             \x1b[36m>\x1b[0m ",
            session.binding.run_id
        )
        .into_bytes())
    }

    fn push_output(&self, bot_id: BotId, bytes: Vec<u8>) {
        let Some(session) = self.sessions.get(&bot_id) else {
            return;
        };
        let _ = self.sender.send(RuntimeEvent::Output {
            bot_id,
            run_id: session.binding.run_id,
            bytes,
        });
    }
}

#[cfg(test)]
impl Default for MockRuntime {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
impl RuntimePort for MockRuntime {
    fn snapshot(&mut self) -> Result<super::state::Snapshot, String> {
        let mut snapshot = super::state::mock_snapshot(self.selected);
        for bot in &mut snapshot.bots {
            if let Some(session) = self.sessions.get(&bot.id) {
                bot.elapsed = session.elapsed;
                bot.status = match session.status {
                    TerminalStatus::Working => BotStatus::Working,
                    TerminalStatus::Blocked => BotStatus::Blocked,
                    TerminalStatus::Error => BotStatus::Failed,
                    TerminalStatus::Done => BotStatus::Done,
                    TerminalStatus::Idle => BotStatus::Idle,
                    TerminalStatus::Unknown => BotStatus::Unknown,
                };
            }
        }
        self.last_snapshot = snapshot;
        Ok(self.last_snapshot.clone())
    }

    fn bind_terminal(&mut self, bot_id: BotId) -> Result<Option<TerminalBinding>, String> {
        self.selected = Some(bot_id);
        self.ensure_session(bot_id)?;
        Ok(self
            .sessions
            .get(&bot_id)
            .map(|session| session.binding.clone()))
    }

    fn terminal_snapshot(&mut self, bot_id: BotId) -> Result<Vec<u8>, String> {
        self.ensure_session(bot_id)?;
        self.intro(bot_id)
    }

    fn subscribe(&mut self) -> Result<Receiver<RuntimeEvent>, String> {
        self.receiver
            .take()
            .ok_or_else(|| "event channel already has a consumer".to_owned())
    }

    fn send_input(&mut self, bot_id: BotId, bytes: Vec<u8>) -> Result<(), String> {
        self.ensure_session(bot_id)?;
        if !bytes.is_empty() {
            // The mock adapter echoes the input as output; the parser belongs to the TUI.
            self.push_output(bot_id, bytes);
        }
        Ok(())
    }

    fn send_mouse(&mut self, bot_id: BotId, bytes: Vec<u8>) -> Result<(), String> {
        self.send_input(bot_id, bytes)
    }

    fn resize(&mut self, bot_id: BotId, rows: u16, cols: u16) -> Result<(), String> {
        self.ensure_session(bot_id)?;
        let session = self.sessions.get(&bot_id).ok_or("terminal not bound")?;
        let _ = self.sender.send(RuntimeEvent::Resized {
            bot_id,
            run_id: session.binding.run_id,
            rows,
            cols,
        });
        Ok(())
    }

    fn approve(&mut self, bot_id: BotId, approval_id: &str) -> Result<(), String> {
        let message = format!("\r\n\x1b[33m+ approved (mock): {approval_id}\x1b[0m\r\n> ");
        self.ensure_session(bot_id)?;
        if let Some(session) = self.sessions.get_mut(&bot_id) {
            session.status = TerminalStatus::Working;
        }
        self.push_output(bot_id, message.into_bytes());
        Ok(())
    }

    fn reject(&mut self, bot_id: BotId, approval_id: &str) -> Result<(), String> {
        let message = format!("\r\n\x1b[31mx denied (mock): {approval_id}\x1b[0m\r\n> ");
        self.ensure_session(bot_id)?;
        if let Some(session) = self.sessions.get_mut(&bot_id) {
            session.status = TerminalStatus::Blocked;
        }
        self.push_output(bot_id, message.into_bytes());
        Ok(())
    }

    fn shutdown(&mut self) -> Result<(), String> {
        if let Some(flag) = &self.shutdown_flag {
            flag.store(true, Ordering::SeqCst);
        }
        Ok(())
    }
}

/// Short tick for the mock: imitates an agent working without depending on timers.
/// The real runtime will send events through a bounded channel.
#[cfg(test)]
pub fn mock_tick(runtime: &mut MockRuntime) {
    for session in runtime.sessions.values_mut() {
        if session.status == TerminalStatus::Working {
            session.elapsed = session.elapsed.saturating_add(Duration::from_millis(250));
        }
    }
    let active: Vec<_> = runtime
        .sessions
        .iter()
        .filter_map(|(id, session)| {
            (session.status == TerminalStatus::Working
                && session.elapsed >= Duration::from_millis(1_800))
            .then_some(*id)
        })
        .collect();
    for bot_id in active {
        let Some(session) = runtime.sessions.get_mut(&bot_id) else {
            continue;
        };
        session.frame = session.frame.wrapping_add(1);
        let line = match session.frame % 4 {
            0 => "\r\n\x1b[32m+ file src/auth.rs reviewed",
            1 => "\r\n\x1b[36m-> running cargo test -p sheeps",
            2 => "\r\n\x1b[2m... waiting for test results",
            _ => "\r\n\x1b[38;5;215m!\x1b[0m 2 warnings; no failures",
        };
        session.elapsed = Duration::ZERO;
        runtime.push_output(bot_id, line.as_bytes().to_vec());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_keeps_binding_per_bot() {
        let mut runtime = MockRuntime::new();
        let snapshot = runtime.snapshot().unwrap();
        let first = snapshot.bots[0].id;
        let second = snapshot.bots[1].id;
        let first_binding = runtime.bind_terminal(first).unwrap().unwrap();
        let second_binding = runtime.bind_terminal(second).unwrap().unwrap();
        assert_ne!(first_binding.terminal_id, second_binding.terminal_id);
        let bytes = runtime.terminal_snapshot(first).unwrap();
        assert!(String::from_utf8_lossy(&bytes).contains("\x1b[?1049h"));
    }
}
