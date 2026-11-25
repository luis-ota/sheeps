//! Sheep invocation through the typed runtime.
//!
//! The server never receives a shell, a raw `hc` client or a path to execute.
//! It receives an already registered [`SheepSpec`] and hands a structured
//! `argv` to the core's [`RuntimePort`], the real port to the runtime
//! (`herdr-core` in the composition root). The server is therefore an adapter,
//! not a second executor.

use std::path::PathBuf;
use std::sync::Mutex;

use sheeps_core::ids::{AttemptId, BotId, RunId};
use sheeps_core::model::IdempotencyKey;
use sheeps_core::ports::runtime::RuntimeStatus;
use sheeps_core::ports::{RuntimePort, SpawnRequest, TerminalRef};
use ulid::Ulid;

use crate::error::{ServerError, ServerResult};
use crate::store::approvals::action_digest;

/// Effective sheep fence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fence {
    /// Read only.
    Read,
    /// Reversible mutation in the pasture.
    Write,
    /// External effect; requires a gate.
    Act,
}

impl Fence {
    /// Contract name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Act => "act",
        }
    }
}

/// Registered sheep: name, argv and directory already resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheepSpec {
    /// Stable name within the workspace.
    pub name: String,
    /// Owning workspace.
    pub workspace_id: String,
    /// Provider command and arguments, without a shell.
    pub argv: Vec<String>,
    /// Pasture working directory.
    pub cwd: PathBuf,
    /// Effective fence.
    pub fence: Fence,
}

impl SheepSpec {
    /// Validates the spec and rejects any shell.
    pub fn new(
        name: impl Into<String>,
        workspace_id: impl Into<String>,
        argv: Vec<String>,
        cwd: PathBuf,
        fence: Fence,
    ) -> ServerResult<Self> {
        let spec = Self {
            name: name.into(),
            workspace_id: workspace_id.into(),
            argv,
            cwd,
            fence,
        };
        spec.validate()?;
        Ok(spec)
    }

    fn validate(&self) -> ServerResult<()> {
        if self.name.is_empty() || self.name.len() > 200 || self.workspace_id.is_empty() {
            return Err(ServerError::BadRequest("invalid sheep name"));
        }
        if self.argv.is_empty() || self.argv[0].is_empty() || self.cwd.as_os_str().is_empty() {
            return Err(ServerError::BadRequest("invalid sheep command"));
        }
        if self.argv.len() > 64 {
            return Err(ServerError::BadRequest("too many arguments"));
        }
        for argument in &self.argv {
            if argument.len() > 8_192
                || argument.contains('\0')
                || argument.chars().any(char::is_control)
            {
                return Err(ServerError::BadRequest("invalid argument"));
            }
        }
        reject_shell(&self.argv[0])?;
        Ok(())
    }

    /// Exact digest used by the gate and by idempotency.
    pub fn action_digest(&self, automation_id: &str, task: &str) -> String {
        action_digest(&[
            automation_id,
            &self.name,
            &self.argv.join("\u{1f}"),
            &self.cwd.to_string_lossy(),
            self.fence.as_str(),
            &crate::crypto::sha256_hex(task.as_bytes()),
        ])
    }
}

/// Registry of sheep known to the edge.
#[derive(Debug, Default, Clone)]
pub struct SheepRegistry {
    sheep: Vec<SheepSpec>,
}

impl SheepRegistry {
    /// Empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a sheep; name is unique per workspace.
    pub fn add(&mut self, spec: SheepSpec) -> ServerResult<()> {
        spec.validate()?;
        if self
            .sheep
            .iter()
            .any(|item| item.workspace_id == spec.workspace_id && item.name == spec.name)
        {
            return Err(ServerError::Conflict("duplicate sheep"));
        }
        self.sheep.push(spec);
        Ok(())
    }

    /// Looks up the sheep by workspace and name.
    pub fn get(&self, workspace_id: &str, name: &str) -> Option<&SheepSpec> {
        self.sheep
            .iter()
            .find(|item| item.workspace_id == workspace_id && item.name == name)
    }
}

fn reject_shell(program: &str) -> ServerResult<()> {
    const SHELLS: &[&str] = &[
        "sh",
        "bash",
        "zsh",
        "fish",
        "dash",
        "ksh",
        "csh",
        "tcsh",
        "ash",
        "busybox",
        "cmd",
        "cmd.exe",
        "powershell",
        "pwsh",
        "env",
        "xargs",
        "script",
    ];
    let base = std::path::Path::new(program)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or(program)
        .to_ascii_lowercase();
    if SHELLS.contains(&base.as_str()) {
        return Err(ServerError::ShellForbidden);
    }
    Ok(())
}

/// Request to invoke a sheep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvocationRequest {
    /// Workspace.
    pub workspace_id: String,
    /// Originating automation.
    pub automation_id: String,
    /// Work item.
    pub work_item_id: String,
    /// Resolved sheep.
    pub sheep: SheepSpec,
    /// Rendered task (data inside the untrusted block already applied).
    pub task: String,
}

/// Invocation receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvocationReceipt {
    /// Generated run.
    pub run_id: String,
    /// Terminal returned by the runtime (core id, never invented).
    pub terminal_id: String,
    /// Observed status.
    pub status: String,
    /// The runtime accepted and started the execution.
    pub started: bool,
}

/// Port used by the worker.
pub trait SheepInvoker {
    /// Invokes the sheep and returns the runtime receipt.
    fn invoke(&self, request: &InvocationRequest) -> ServerResult<InvocationReceipt>;
}

/// Adapter from the core's real port to the edge.
#[derive(Debug, Clone, Copy)]
pub struct RuntimePortInvoker<P> {
    port: P,
}

impl<P> RuntimePortInvoker<P> {
    /// Wraps the core runtime port.
    pub const fn new(port: P) -> Self {
        Self { port }
    }
}

impl<P: RuntimePort> SheepInvoker for RuntimePortInvoker<P> {
    fn invoke(&self, request: &InvocationRequest) -> ServerResult<InvocationReceipt> {
        let run_id = RunId::from_ulid(Ulid::new());
        let attempt_id = AttemptId::from_ulid(Ulid::new());
        let bot_id = BotId::from_ulid(Ulid::new());
        let idempotency_key = IdempotencyKey::new(format!(
            "auto:{automation}:{item}",
            automation = request.automation_id,
            item = request.work_item_id
        ))
        .map_err(|_| ServerError::BadRequest("invalid idempotency key"))?;
        let spawn = SpawnRequest::new(
            run_id,
            attempt_id,
            bot_id,
            request.sheep.argv.clone(),
            request.sheep.cwd.clone(),
            idempotency_key,
        )
        .map_err(|_| ServerError::Runtime("invalid spawn request"))?;
        let terminal: TerminalRef = self
            .port
            .spawn(spawn)
            .map_err(|_| ServerError::Runtime("runtime spawn failed"))?;
        self.port
            .send(&terminal, &request.task)
            .map_err(|_| ServerError::Runtime("runtime send failed"))?;
        let observation = self
            .port
            .observe(&terminal)
            .map_err(|_| ServerError::Runtime("runtime observe failed"))?;
        let (status, started) = match observation.status {
            RuntimeStatus::Working => ("working", true),
            RuntimeStatus::Done => ("done", true),
            RuntimeStatus::Idle => ("idle", false),
            RuntimeStatus::Exited { .. } => ("exited", false),
            RuntimeStatus::Blocked(_) => ("blocked", false),
            RuntimeStatus::Error => ("error", false),
            RuntimeStatus::Lost => ("lost", false),
        };
        Ok(InvocationReceipt {
            run_id: run_id.to_string(),
            terminal_id: terminal.terminal_id,
            status: status.to_owned(),
            started,
        })
    }
}

/// Test/observation invoker: records requests and simulates a start.
#[derive(Debug, Default)]
pub struct RecordingInvoker {
    requests: Mutex<Vec<InvocationRequest>>,
    fail: bool,
}

impl RecordingInvoker {
    /// Invoker that accepts everything.
    pub fn new() -> Self {
        Self::default()
    }

    /// Invoker that refuses every invocation.
    pub fn failing() -> Self {
        Self {
            requests: Mutex::new(Vec::new()),
            fail: true,
        }
    }

    /// Observed requests.
    pub fn requests(&self) -> Vec<InvocationRequest> {
        self.requests.lock().expect("lock").clone()
    }
}

impl SheepInvoker for RecordingInvoker {
    fn invoke(&self, request: &InvocationRequest) -> ServerResult<InvocationReceipt> {
        self.requests.lock().expect("lock").push(request.clone());
        if self.fail {
            return Err(ServerError::Runtime("simulated failure"));
        }
        Ok(InvocationReceipt {
            run_id: format!("run_{id}", id = Ulid::new()),
            terminal_id: format!("term_{id}", id = Ulid::new()),
            status: "working".to_owned(),
            started: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingRuntime {
        spawns: Arc<AtomicUsize>,
        argv: Arc<Mutex<Vec<Vec<String>>>>,
        inputs: Arc<Mutex<Vec<String>>>,
        status: RuntimeStatus,
    }

    impl RuntimePort for CountingRuntime {
        fn spawn(&self, request: SpawnRequest) -> sheeps_core::DomainResult<TerminalRef> {
            self.spawns.fetch_add(1, Ordering::SeqCst);
            self.argv.lock().unwrap().push(request.argv);
            TerminalRef::new("term-core-1", None)
        }

        fn send(&self, _terminal: &TerminalRef, input: &str) -> sheeps_core::DomainResult<()> {
            self.inputs.lock().unwrap().push(input.to_owned());
            Ok(())
        }

        fn observe(
            &self,
            _terminal: &TerminalRef,
        ) -> sheeps_core::DomainResult<sheeps_core::ports::RuntimeObservation> {
            Ok(sheeps_core::ports::RuntimeObservation::new(
                self.status.clone(),
            ))
        }

        fn stop(&self, _terminal: &TerminalRef) -> sheeps_core::DomainResult<()> {
            Ok(())
        }
    }

    fn sheep(argv: Vec<&str>) -> ServerResult<SheepSpec> {
        SheepSpec::new(
            "reviewer",
            "ws",
            argv.into_iter().map(str::to_owned).collect(),
            PathBuf::from("/pasture"),
            Fence::Read,
        )
    }

    #[test]
    fn shell_is_rejected_before_any_spawn() {
        for program in ["sh", "/bin/bash", "env", "pwsh"] {
            assert!(
                matches!(
                    sheep(vec![program, "-c", "echo hi"]),
                    Err(ServerError::ShellForbidden)
                ),
                "{program}"
            );
        }
    }

    #[test]
    fn invocation_uses_the_typed_runtime_port() {
        let spawns = Arc::new(AtomicUsize::new(0));
        let argv = Arc::new(Mutex::new(Vec::new()));
        let inputs = Arc::new(Mutex::new(Vec::new()));
        let runtime = CountingRuntime {
            spawns: Arc::clone(&spawns),
            argv: Arc::clone(&argv),
            inputs: Arc::clone(&inputs),
            status: RuntimeStatus::Working,
        };
        let invoker = RuntimePortInvoker::new(runtime);
        let request = InvocationRequest {
            workspace_id: "ws".into(),
            automation_id: "auto".into(),
            work_item_id: "wi_1".into(),
            sheep: sheep(vec!["provider", "--model", "small"]).unwrap(),
            task: "review the push".into(),
        };
        let receipt = invoker.invoke(&request).unwrap();
        assert!(receipt.started);
        assert_eq!(receipt.terminal_id, "term-core-1");
        assert_eq!(spawns.load(Ordering::SeqCst), 1);
        assert_eq!(
            argv.lock().unwrap()[0],
            vec!["provider", "--model", "small"]
        );
        assert_eq!(inputs.lock().unwrap()[0], "review the push");
    }

    #[test]
    fn digest_changes_when_argv_changes() {
        let first = sheep(vec!["provider", "--model", "small"]).unwrap();
        let second = sheep(vec!["provider", "--model", "large"]).unwrap();
        assert_ne!(
            first.action_digest("auto", "task"),
            second.action_digest("auto", "task")
        );
    }
}
