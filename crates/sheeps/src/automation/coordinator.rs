use super::*;

struct WallClock;

impl Clock for WallClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_millis(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_millis() as u64)
                .unwrap_or_default(),
        )
    }
}

fn map_domain(error: DomainError) -> ServerError {
    match error {
        DomainError::InvalidValue { .. } => ServerError::BadRequest("domain_invalid_value"),
        DomainError::InvalidTransition { .. } => ServerError::Conflict("domain_invalid_transition"),
        DomainError::Conflict(_) => ServerError::Conflict("domain_conflict"),
        DomainError::NotFound { .. } => ServerError::NotFound("domain"),
        DomainError::PolicyDenied { .. } => ServerError::PolicyDenied,
        DomainError::ApprovalRequired { .. } => ServerError::ApprovalRequired,
        DomainError::ApprovalExpired { .. } => ServerError::ApprovalExpired,
        DomainError::ApprovalPayloadMismatch { .. } => {
            ServerError::Conflict("domain_payload_mismatch")
        }
        DomainError::NotHumanApprover => ServerError::ApprovalHumanOnly,
        DomainError::IdGenerationFailed => ServerError::Internal,
        DomainError::InvariantViolated(_) => ServerError::Conflict("domain_invariant"),
        DomainError::StoreFailure { .. } => ServerError::Unavailable,
        DomainError::RuntimeFailure { .. } => ServerError::Runtime("runtime unavailable"),
    }
}

fn core_fence(fence: Fence) -> CoreFence {
    match fence {
        Fence::Read => CoreFence::Read,
        Fence::Write => CoreFence::Write,
        Fence::Act => CoreFence::Act,
    }
}

fn stable_bot_id(workspace: &str, name: &str) -> BotId {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("automation:{workspace}:{name}").as_bytes());
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    let timestamp = u64::from_be_bytes(bytes[..8].try_into().expect("eight bytes"));
    let random = u128::from_be_bytes(bytes);
    BotId::from_ulid(ulid::Ulid::from_parts(timestamp, random))
}

/// Ensures the sheep's bot matches its configuration, through the canonical
/// `StorePort`. `save_bot` compares the content hash: a new immutable version
/// is written only when the sheep's configuration (argv, cwd, fence, name or
/// workspace) changes; an unchanged configuration writes nothing.
pub(super) fn ensure_bot(store: &mut ServerStore, spec: &SheepSpec) -> ServerResult<Bot> {
    let id = stable_bot_id(&spec.workspace_id, &spec.name);
    let now = Timestamp::from_millis(sheeps_server::store::now_ms() as u64);
    let policy = PolicySnapshot::new(
        PolicyVersion::new(1),
        core_fence(spec.fence),
        BTreeSet::new(),
    );
    let mut port = DomainStore::new(store.connection_mut());
    let mut tx = port.transaction().map_err(map_domain)?;
    // A changed configuration keeps the bot's identity and creation instant,
    // so only the content hash differs between versions.
    let created_at = match tx.load_bot(id).map_err(map_domain)? {
        Some(existing) => existing.created_at,
        None => now,
    };
    let bot = Bot::new(
        id,
        spec.name.clone(),
        sheeps_core::model::HumanId::new("local-operator").map_err(|_| ServerError::Internal)?,
        "automation sheep".to_owned(),
        ProviderConfig::new(
            "automation".to_owned(),
            spec.argv.clone(),
            spec.name.clone(),
        )
        .map_err(|_| ServerError::Internal)?,
        spec.cwd.clone(),
        policy,
        RunLimits::default(),
        created_at,
    )
    .map_err(|_| ServerError::Internal)?;
    tx.save_bot(&bot).map_err(map_domain)?;
    tx.commit().map_err(map_domain)?;
    Ok(bot)
}

/// Returns the attempt already persisted for a run, if any. Reads the canonical
/// `run_attempts` projection written in the same transaction as the attempt.
fn existing_attempt_id(connection: &Connection, run_id: RunId) -> ServerResult<Option<AttemptId>> {
    let raw: Option<String> = connection
        .query_row(
            "SELECT attempt_id FROM run_attempts WHERE run_id = ?1
             ORDER BY attempt_no ASC LIMIT 1",
            [run_id.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    raw.map(|raw| AttemptId::parse(&raw).map_err(|_| ServerError::Internal))
        .transpose()
}

/// `CoordinatorApi` implementation used by the edge's invoker.
pub struct CanonicalCoordinator {
    state: Arc<ServerState>,
}

impl CanonicalCoordinator {
    /// Wraps the shared edge state; all writes go through its single writer.
    pub const fn new(state: Arc<ServerState>) -> Self {
        Self { state }
    }
}

impl CoordinatorApi for CanonicalCoordinator {
    fn create_automation_run(&self, request: &InvocationRequest) -> ServerResult<PersistedRun> {
        self.state.with_store(|store| {
            let bot = ensure_bot(store, &request.sheep)?;
            let key = IdempotencyKey::new(format!(
                "automation:{automation}:{work}",
                automation = request.automation_id,
                work = request.work_item_id,
            ))
            .map_err(|_| ServerError::BadRequest("invalid idempotency key"))?;
            let creation = NewRun {
                idempotency_key: key.clone(),
                trigger: RunTrigger::Manual,
                task: request.task.clone(),
                acceptance_criteria: vec!["automation delivery completed".to_owned()],
            };
            let clock = WallClock;
            let mut ids = UlidIdGenerator;
            let mut service = DomainService::new(&clock, &mut ids);
            let creation = {
                let mut port = DomainStore::new(store.connection_mut());
                service
                    .create_run(&mut port, bot.id, creation)
                    .map_err(map_domain)?
            };
            let run = creation.into_run();
            // `create_attempt` does not link the run, so an idempotent replay
            // reuses the attempt from the canonical projection. A new attempt
            // is prepared only for a run that has none yet.
            let attempt_id = match existing_attempt_id(store.connection(), run.id)? {
                Some(id) => id,
                None => {
                    let mut port = DomainStore::new(store.connection_mut());
                    if matches!(run.state, RunState::Queued | RunState::Provisioning) {
                        service.prepare_run(&mut port, run.id).map_err(map_domain)?;
                    }
                    service
                        .create_attempt(&mut port, run.id)
                        .map_err(map_domain)?
                        .id
                }
            };
            Ok(PersistedRun {
                run_id: run.id,
                attempt_id,
                bot_id: bot.id,
                idempotency_key: key,
            })
        })
    }

    fn fail_run(&self, run_id: RunId, reason: &'static str) -> ServerResult<()> {
        self.state.with_store(|store| {
            let clock = WallClock;
            let mut ids = UlidIdGenerator;
            let mut service = DomainService::new(&clock, &mut ids);
            let reason = ReasonCode::new(reason.to_ascii_lowercase())
                .or_else(|_| ReasonCode::new("runtime_failed"))
                .map_err(map_domain)?;
            let mut port = DomainStore::new(store.connection_mut());
            service
                .fail_run(&mut port, run_id, FailureKind::Infrastructure, reason)
                .map_err(map_domain)
        })
    }
}
