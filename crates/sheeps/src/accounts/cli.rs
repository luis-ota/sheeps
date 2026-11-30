//! Clap contract for account registry and routing commands.

use std::path::PathBuf;

use clap::{Args, Subcommand, ValueEnum};

#[derive(Debug, Args)]
pub struct AccountsCommand {
    #[command(subcommand)]
    pub action: AccountAction,
}

#[derive(Debug, Subcommand)]
pub enum AccountAction {
    /// enroll a new account in an isolated codex home and start managed login
    Add {
        /// engine id (only codex is supported in this slice)
        #[arg(long, default_value = "codex")]
        engine: String,
        /// provider id (only openai is supported in this slice)
        #[arg(long, default_value = "openai")]
        provider: String,
        /// mutable local label; never an email or credential
        #[arg(long)]
        label: String,
        /// workspace authorized to use this account; defaults to the current directory
        #[arg(long, value_name = "PATH")]
        workspace: Option<PathBuf>,
        /// lower values are preferred within the pool
        #[arg(long, default_value_t = 0)]
        priority: i32,
        /// use the device-code ceremony instead of the browser callback
        #[arg(long)]
        device_code: bool,
        /// maximum time to wait for managed login completion
        #[arg(long, default_value_t = 600)]
        login_timeout_secs: u64,
        /// emit one json object
        #[arg(long)]
        json: bool,
    },
    /// list nonsecret account inventory without refreshing credentials
    List {
        #[arg(long)]
        engine: Option<String>,
        #[arg(long)]
        provider: Option<String>,
        /// include removal tombstones
        #[arg(long)]
        include_removed: bool,
        #[arg(long)]
        json: bool,
    },
    /// inspect one account, its quota windows, and its runtime binding
    Inspect {
        account_id: String,
        #[arg(long)]
        json: bool,
    },
    /// run managed codex login again for one account
    Login {
        account_id: String,
        #[arg(long)]
        device_code: bool,
        /// maximum time to wait for managed login completion
        #[arg(long, default_value_t = 600)]
        login_timeout_secs: u64,
        #[arg(long)]
        json: bool,
    },
    /// explicitly probe account metadata and structured quota windows
    Check {
        /// account id; omit when using --all
        account_id: Option<String>,
        /// check every non-removed account in the codex/openai pool
        #[arg(long, conflicts_with = "account_id")]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// block new admission immediately
    Disable {
        account_id: String,
        #[arg(long)]
        json: bool,
    },
    /// make a previously disabled account eligible again
    Enable {
        account_id: String,
        #[arg(long)]
        json: bool,
    },
    /// create a local removal tombstone; engine credentials are not revoked
    Remove {
        account_id: String,
        #[arg(long)]
        json: bool,
    },
    /// read immutable routing audit without provider payloads
    Audit {
        #[arg(long)]
        account_id: Option<String>,
        #[arg(long)]
        pool_id: Option<String>,
        #[arg(long, default_value_t = 100)]
        limit: u32,
        #[arg(long)]
        json: bool,
    },
    /// transactionally select and reserve an account for a logical run
    Route {
        #[arg(long)]
        run_id: String,
        /// pool id; defaults to the codex/openai pool
        #[arg(long)]
        pool_id: Option<String>,
        #[arg(long)]
        model: String,
        #[arg(long)]
        model_family: Option<String>,
        #[arg(long)]
        tier: Option<String>,
        /// authorized workspace scope
        #[arg(long, value_name = "PATH")]
        workspace: Option<PathBuf>,
        /// soft sticky affinity
        #[arg(long)]
        preferred_account_id: Option<String>,
        /// hard pin; waits even when another account has capacity
        #[arg(long)]
        required_account_id: Option<String>,
        /// account bound to an in-progress native turn
        #[arg(long)]
        current_account_id: Option<String>,
        /// continuity guarantee for this route
        #[arg(long, value_enum, default_value_t = ContinuityArg::NewThread)]
        continuity: ContinuityArg,
        /// reservation owner recorded in audit
        #[arg(long)]
        owner: Option<String>,
        #[arg(long, default_value_t = 0)]
        reserved_tokens: u64,
        #[arg(long, default_value_t = 0)]
        reserved_spend_micros: u64,
        #[arg(long, default_value_t = 900)]
        lease_ttl_secs: i64,
        #[arg(long)]
        json: bool,
    },
    /// release a live reservation with its fencing token
    Release {
        #[arg(long)]
        lease_id: String,
        #[arg(long)]
        fencing_token: u64,
        #[arg(long)]
        owner: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// inspect, heartbeat, or explicitly reconcile one route lease
    Lease {
        #[command(subcommand)]
        action: LeaseAction,
    },
    /// inspect, pause, resume, or cancel a durable capacity wait
    Wait {
        #[command(subcommand)]
        action: WaitAction,
    },
    /// run the durable capacity coordinator; --once performs one bounded tick
    Coordinator {
        #[arg(long)]
        once: bool,
        #[arg(long, default_value_t = 1000)]
        interval_ms: u64,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum LeaseAction {
    /// read one lease with its derived active/expired/released/reconciled status
    Inspect {
        lease_id: String,
        #[arg(long)]
        json: bool,
    },
    /// extend a live lease; an expired lease cannot be revived
    Heartbeat {
        lease_id: String,
        #[arg(long)]
        fencing_token: u64,
        #[arg(long, default_value_t = 900)]
        lease_ttl_secs: i64,
        #[arg(long)]
        owner: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// explicitly reconcile a lease and its route after loss of trust
    Reconcile {
        lease_id: String,
        #[arg(long)]
        fencing_token: u64,
        #[arg(long, value_enum)]
        action: LeaseReconcileArg,
        #[arg(long)]
        reason: String,
        #[arg(long)]
        owner: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LeaseReconcileArg {
    Release,
    Abandon,
}

impl LeaseReconcileArg {
    pub fn as_domain(self) -> sheeps_core::accounts::LeaseReconciliationAction {
        match self {
            Self::Release => sheeps_core::accounts::LeaseReconciliationAction::Release,
            Self::Abandon => sheeps_core::accounts::LeaseReconciliationAction::Abandon,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum WaitAction {
    Inspect {
        ticket_id: String,
        #[arg(long)]
        json: bool,
    },
    Pause {
        ticket_id: String,
        #[arg(long)]
        json: bool,
    },
    Resume {
        ticket_id: String,
        #[arg(long)]
        json: bool,
    },
    Cancel {
        ticket_id: String,
        #[arg(long)]
        json: bool,
    },
    /// configure auto-continue behavior for one durable wait ticket
    AutoContinue {
        ticket_id: String,
        /// auto-continue this wait once without changing config.toml
        #[arg(long, conflicts_with_all = ["always", "manual"])]
        once: bool,
        /// persist [limits] auto_continue = true in config.toml and arm this wait
        #[arg(long, conflicts_with_all = ["once", "manual"])]
        always: bool,
        /// keep manual resume (do not auto-continue this wait)
        #[arg(long, conflicts_with_all = ["once", "always"])]
        manual: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ContinuityArg {
    OpaqueCli,
    NewThread,
}

impl ContinuityArg {
    pub fn as_domain(self) -> sheeps_core::accounts::ContinuityMode {
        match self {
            Self::OpaqueCli => sheeps_core::accounts::ContinuityMode::OpaqueCli,
            Self::NewThread => sheeps_core::accounts::ContinuityMode::NewThread,
        }
    }
}

#[derive(Debug, Args)]
pub struct PoolsCommand {
    #[command(subcommand)]
    pub action: PoolAction,
}

#[derive(Debug, Subcommand)]
pub enum PoolAction {
    /// inspect pool membership, reservations, wait state, and queue order
    Inspect {
        /// pool id; defaults to the codex/openai pool
        pool_id: Option<String>,
        #[arg(long)]
        json: bool,
    },
}
