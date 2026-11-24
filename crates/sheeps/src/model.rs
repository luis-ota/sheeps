//! Modelo durável do coordenador.
//!
//! Estes tipos são uma ponte temporária para o domínio/store que estão sendo
//! implementados em paralelo. As identidades continuam saindo de
//! `sheeps_core::model`; os estados canônicos do produto ficam aqui até o core
//! expor `WaitingInput`, `Verifying`, `Ready`, `Accepted` e `TimedOut`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sheeps_core::model::{BotId, RunId};
use ulid::Ulid;

pub fn new_id() -> String {
    Ulid::new().to_string()
}

pub fn bot_id() -> String {
    BotId::generate().to_string()
}

pub fn run_id() -> String {
    RunId::generate().to_string()
}

/// Estado canônico do run. `Succeeded` do scaffold do core é mapeado para
/// `NeedsReview`, nunca para `Accepted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Queued,
    Provisioning,
    Starting,
    Running,
    WaitingApproval,
    WaitingInput,
    NeedsReview,
    Verifying,
    Ready,
    Accepted,
    Failed,
    Cancelled,
    TimedOut,
    Unknown,
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Provisioning => "provisioning",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::WaitingApproval => "waiting_gate",
            Self::WaitingInput => "waiting_input",
            Self::NeedsReview => "needs_review",
            Self::Verifying => "verifying",
            Self::Ready => "ready",
            Self::Accepted => "accepted",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
            Self::Unknown => "unknown",
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Accepted | Self::Failed | Self::Cancelled | Self::TimedOut
        )
    }

    pub fn needs_human(self) -> bool {
        matches!(self, Self::WaitingApproval | Self::WaitingInput)
    }
}

/// Perfil de cerca. É um guardrail de orquestração, não um sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FenceProfile {
    Read,
    Write,
    Act,
}

impl FenceProfile {
    pub fn rank(self) -> u8 {
        match self {
            Self::Read => 0,
            Self::Write => 1,
            Self::Act => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pasture {
    pub id: String,
    pub name: String,
    pub path: String,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    pub id: String,
    pub name: String,
    pub host: String,
    pub user: Option<String>,
    pub port: u16,
    pub identity_file: Option<String>,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bot {
    pub id: String,
    pub name: String,
    pub template: String,
    pub template_version: String,
    pub pasture_id: String,
    pub machine_id: String,
    pub fence: FenceProfile,
    pub argv: Vec<String>,
    pub instructions: String,
    pub parent_bot_id: Option<String>,
    pub depth: u32,
    pub created_at_ms: u64,
    pub archived: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalBinding {
    pub core_id: String,
    pub machine_id: String,
    pub terminal_id: String,
    pub labels: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub bot_id: String,
    pub task: String,
    pub parent_run_id: Option<String>,
    pub attempt: u32,
    pub desired: RunStatus,
    pub observed: RunStatus,
    pub machine_id: String,
    pub terminal: Option<TerminalBinding>,
    pub spec_hash: String,
    pub policy_hash: String,
    pub config_hash: String,
    pub idempotency_key: String,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
    pub next_action: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskPriority {
    Routine,
    Human,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Created,
    Active,
    Retry,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueTask {
    pub id: String,
    pub run_id: String,
    pub bot_id: String,
    pub workspace: String,
    pub priority: TaskPriority,
    pub state: TaskState,
    pub attempts: u32,
    pub available_at_ms: u64,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutboxKind {
    SpawnTerminal,
    SendTask,
    SendContext,
    StopTerminal,
    VerifyRun,
    ExecuteApprovedAction,
}

impl OutboxKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SpawnTerminal => "spawn_terminal",
            Self::SendTask => "send_task",
            Self::SendContext => "send_context",
            Self::StopTerminal => "stop_terminal",
            Self::VerifyRun => "verify_run",
            Self::ExecuteApprovedAction => "execute_approved_action",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutboxState {
    Pending,
    Active,
    Retry,
    Completed,
    Failed,
    Ambiguous,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxItem {
    pub id: String,
    pub kind: OutboxKind,
    pub run_id: String,
    pub task_id: Option<String>,
    pub state: OutboxState,
    pub payload: serde_json::Value,
    pub payload_hash: String,
    pub idempotency_key: String,
    pub attempts: u32,
    pub available_at_ms: u64,
    pub lease_until_ms: Option<u64>,
    pub approval_id: Option<String>,
    pub receipt: Option<serde_json::Value>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaseKind {
    Workspace,
    Task,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    pub key: String,
    pub kind: LeaseKind,
    pub owner: String,
    pub expires_at_ms: u64,
}

/// Ação externa estruturada. Aprovação de tela do provider não é autoridade.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalAction {
    RunCommand,
    SendMessage,
    GitPush,
    Merge,
    Deploy,
    Rollback,
    Publish,
    Payment,
    DeleteSensitive,
    Sudo,
    PermissionChange,
    FenceChange,
}

impl ExternalAction {
    pub fn is_high_risk(self) -> bool {
        !matches!(self, Self::RunCommand)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::RunCommand => "run_command",
            Self::SendMessage => "send_message",
            Self::GitPush => "git_push",
            Self::Merge => "merge",
            Self::Deploy => "deploy",
            Self::Rollback => "rollback",
            Self::Publish => "publish",
            Self::Payment => "payment",
            Self::DeleteSensitive => "delete_sensitive",
            Self::Sudo => "sudo",
            Self::PermissionChange => "permission_change",
            Self::FenceChange => "fence_change",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    ApprovedOnce,
    ApprovedRun,
    Denied,
    Expired,
    Superseded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub id: String,
    pub run_id: String,
    pub bot_id: String,
    pub machine_id: String,
    pub pasture_id: String,
    pub requester: String,
    pub approver_identity: Option<String>,
    pub action: ExternalAction,
    pub arguments: Vec<String>,
    pub destination: String,
    pub payload: serde_json::Value,
    pub payload_hash: String,
    pub policy_version: String,
    pub reason: String,
    pub impact: String,
    pub artifacts: Vec<String>,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    pub decided_at_ms: Option<u64>,
    pub status: ApprovalStatus,
    pub consumed: bool,
    pub receipt: Option<serde_json::Value>,
}

/// Pedido estruturado recebido do runtime. `blocked` sem esta classificação
/// vira `unknown`; nunca cria um gate automaticamente.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalDraft {
    pub action: ExternalAction,
    pub arguments: Vec<String>,
    pub destination: String,
    pub payload: serde_json::Value,
    pub reason: String,
    pub impact: String,
    pub artifacts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    pub id: String,
    pub run_id: String,
    pub path: String,
    pub kind: String,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineEvent {
    pub id: String,
    pub run_id: Option<String>,
    pub kind: String,
    pub payload: serde_json::Value,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub id: String,
    pub bot_id: String,
    pub service: String,
    pub scopes: Vec<String>,
    pub revoked_at_ms: Option<u64>,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateRecord {
    pub name: String,
    pub version: String,
    pub tier: String,
    pub fence: FenceProfile,
    pub description: String,
    pub instructions: String,
    pub source_path: Option<String>,
    pub installed_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Routine {
    pub id: String,
    pub name: String,
    pub template: String,
    pub cron: String,
    pub timezone: String,
    pub task: String,
    pub pasture_id: String,
    pub machine_id: String,
    pub created_at_ms: u64,
    pub last_run_at_ms: Option<u64>,
    pub active_run_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineRun {
    pub id: String,
    pub routine_id: String,
    pub run_id: Option<String>,
    pub scheduled_at_ms: u64,
    pub outcome: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub bell: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { bell: true }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdempotencyReceipt {
    pub request_hash: String,
    pub response: serde_json::Value,
    pub created_at_ms: u64,
}

/// Snapshot atômico do writer. O adaptador SQLite final deverá substituir
/// esta serialização por transações/repositórios tipados.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateSnapshot {
    pub schema_version: u32,
    pub herd: String,
    #[serde(default)]
    pub pastures: BTreeMap<String, Pasture>,
    #[serde(default)]
    pub machines: BTreeMap<String, Machine>,
    #[serde(default)]
    pub bots: BTreeMap<String, Bot>,
    #[serde(default)]
    pub runs: BTreeMap<String, Run>,
    #[serde(default)]
    pub tasks: BTreeMap<String, QueueTask>,
    #[serde(default)]
    pub outbox: BTreeMap<String, OutboxItem>,
    #[serde(default)]
    pub leases: BTreeMap<String, Lease>,
    #[serde(default)]
    pub approvals: BTreeMap<String, Approval>,
    #[serde(default)]
    pub artifacts: BTreeMap<String, Artifact>,
    #[serde(default)]
    pub grants: BTreeMap<String, Grant>,
    #[serde(default)]
    pub templates: BTreeMap<String, TemplateRecord>,
    #[serde(default)]
    pub routines: BTreeMap<String, Routine>,
    #[serde(default)]
    pub routine_runs: BTreeMap<String, RoutineRun>,
    #[serde(default)]
    pub events: Vec<TimelineEvent>,
    #[serde(default)]
    pub receipts: BTreeMap<String, IdempotencyReceipt>,
    #[serde(default)]
    pub settings: Settings,
}

impl StateSnapshot {
    pub fn new(herd: impl Into<String>, now_ms: u64) -> Self {
        let mut state = Self {
            schema_version: 1,
            herd: herd.into(),
            pastures: BTreeMap::new(),
            machines: BTreeMap::new(),
            bots: BTreeMap::new(),
            runs: BTreeMap::new(),
            tasks: BTreeMap::new(),
            outbox: BTreeMap::new(),
            leases: BTreeMap::new(),
            approvals: BTreeMap::new(),
            artifacts: BTreeMap::new(),
            grants: BTreeMap::new(),
            templates: BTreeMap::new(),
            routines: BTreeMap::new(),
            routine_runs: BTreeMap::new(),
            events: Vec::new(),
            receipts: BTreeMap::new(),
            settings: Settings::default(),
        };
        for (name, fence, description) in [
            ("reviewer", FenceProfile::Read, "Revisão read-only com evidência"),
            ("test-runner", FenceProfile::Read, "Executa checks allowlisted"),
            ("fixer", FenceProfile::Write, "Corrige no pasto e produz diff"),
            ("watchdog", FenceProfile::Read, "Monitora e resume novidades"),
            ("incident", FenceProfile::Read, "Diagnostica incidentes sem escrever"),
        ] {
            state.templates.insert(
                name.to_owned(),
                TemplateRecord {
                    name: name.to_owned(),
                    version: "0.1.0".to_owned(),
                    tier: "official".to_owned(),
                    fence,
                    description: description.to_owned(),
                    instructions: String::new(),
                    source_path: None,
                    installed_at_ms: now_ms,
                },
            );
        }
        state
    }

    pub fn bot(&self, reference: &str) -> Option<&Bot> {
        self.bots
            .get(reference)
            .or_else(|| self.bots.values().find(|bot| bot.name == reference))
    }

    pub fn run(&self, reference: &str) -> Option<&Run> {
        self.runs
            .get(reference)
            .or_else(|| self.runs.values().find(|run| run.id == reference))
    }

    pub fn latest_run_for_bot(&self, bot_id: &str) -> Option<&Run> {
        self.runs
            .values()
            .filter(|run| run.bot_id == bot_id)
            .max_by_key(|run| run.created_at_ms)
    }

    pub fn active_run_for_bot(&self, bot_id: &str) -> Option<&Run> {
        self.runs
            .values()
            .find(|run| run.bot_id == bot_id && !run.observed.is_terminal())
    }

    pub fn event(&mut self, kind: &str, run_id: Option<&str>, payload: serde_json::Value, now: u64) {
        self.events.push(TimelineEvent {
            id: new_id(),
            run_id: run_id.map(str::to_owned),
            kind: kind.to_owned(),
            payload,
            created_at_ms: now,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_inicial_tem_cinco_templates_oficiais() {
        let state = StateSnapshot::new("default", 1);
        assert_eq!(state.templates.len(), 5);
        assert!(state.templates.contains_key("reviewer"));
    }

    #[test]
    fn resolved_por_id_ou_nome() {
        let mut state = StateSnapshot::new("default", 1);
        let id = bot_id();
        state.bots.insert(
            id.clone(),
            Bot {
                id: id.clone(),
                name: "review".to_owned(),
                template: "reviewer".to_owned(),
                template_version: "0.1.0".to_owned(),
                pasture_id: "p".to_owned(),
                machine_id: "m".to_owned(),
                fence: FenceProfile::Read,
                argv: vec!["opencode".to_owned()],
                instructions: String::new(),
                parent_bot_id: None,
                depth: 0,
                created_at_ms: 1,
                archived: false,
            },
        );
        assert_eq!(state.bot("review").map(|bot| bot.id.as_str()), Some(id.as_str()));
        assert_eq!(state.bot(&id).unwrap().name, "review");
    }

    #[test]
    fn acoes_de_alto_risco_nunca_viram_aprovacao_por_run() {
        for action in [
            ExternalAction::Merge,
            ExternalAction::Deploy,
            ExternalAction::Rollback,
            ExternalAction::Publish,
            ExternalAction::Payment,
            ExternalAction::DeleteSensitive,
            ExternalAction::Sudo,
            ExternalAction::PermissionChange,
            ExternalAction::FenceChange,
        ] {
            assert!(action.is_high_risk(), "{action:?}");
        }
        assert!(!ExternalAction::RunCommand.is_high_risk());
    }
}
