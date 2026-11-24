//! Seleção pura da fila: prioridade humano, um run por bot e lock por pasto.

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    model::{LeaseKind, StateSnapshot, TaskPriority, TaskState},
    util::hash_bytes,
};

/// Retorna tasks prontas para virar `active`, respeitando concorrência e locks.
pub fn dispatchable(state: &StateSnapshot, now: u64, limit: usize) -> Vec<String> {
    let mut active_bots: BTreeSet<String> = state
        .tasks
        .values()
        .filter(|task| task.state == TaskState::Active)
        .map(|task| task.bot_id.clone())
        .collect();
    let mut occupied_workspaces: BTreeSet<String> = state
        .leases
        .values()
        .filter(|lease| lease.kind == LeaseKind::Workspace && lease.expires_at_ms > now)
        .map(|lease| lease.key.clone())
        .collect();

    let mut candidates: Vec<_> = state
        .tasks
        .values()
        .filter(|task| {
            matches!(task.state, TaskState::Created | TaskState::Retry)
                && task.available_at_ms <= now
        })
        .collect();
    candidates.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then(a.available_at_ms.cmp(&b.available_at_ms))
            .then(a.id.cmp(&b.id))
    });

    let mut selected = Vec::new();
    for task in candidates {
        if selected.len() >= limit {
            break;
        }
        let Some(bot) = state.bots.get(&task.bot_id) else {
            continue;
        };
        if bot.archived || active_bots.contains(&task.bot_id) {
            continue;
        }
        let Some(run) = state.runs.get(&task.run_id) else {
            continue;
        };
        if run.observed.is_terminal() || occupied_workspaces.contains(&task.workspace) {
            continue;
        }
        active_bots.insert(task.bot_id.clone());
        occupied_workspaces.insert(task.workspace.clone());
        selected.push(task.id.clone());
    }
    selected
}

/// Backoff exponencial com jitter determinístico. O seed deve vir do ID da
/// task/outbox, nunca do relógio, para testes e reconstrução após crash.
pub fn backoff_ms(attempt: u32, base_ms: u64, max_ms: u64, seed: &str) -> u64 {
    if base_ms == 0 || max_ms == 0 {
        return 0;
    }
    let exponent = attempt.saturating_sub(1).min(16);
    let delay = base_ms
        .saturating_mul(1_u64 << exponent)
        .min(max_ms);
    let digest = hash_bytes(seed.as_bytes());
    let jitter_seed = u64::from_str_radix(&digest[..16], 16).unwrap_or(0);
    let jitter_range = (delay / 4).saturating_add(1);
    delay.saturating_add(jitter_seed % jitter_range).min(max_ms)
}

pub fn retry_allowed(transient: bool, attempts: u32, max_attempts: u32) -> bool {
    transient && attempts < max_attempts
}

pub fn counts(state: &StateSnapshot) -> BTreeMap<&'static str, usize> {
    let mut counts = BTreeMap::new();
    for task in state.tasks.values() {
        let key = match task.state {
            TaskState::Created => "created",
            TaskState::Active => "active",
            TaskState::Retry => "retry",
            TaskState::Completed => "completed",
            TaskState::Failed => "failed",
            TaskState::Cancelled => "cancelled",
        };
        *counts.entry(key).or_insert(0) += 1;
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FenceProfile, OutboxItem, OutboxKind, OutboxState, QueueTask, Run, RunStatus, TaskPriority, bot_id, new_id, run_id};

    fn task(state: &mut StateSnapshot, priority: TaskPriority, workspace: &str, bot: &str) -> String {
        let id = new_id();
        let run = run_id();
        state.runs.insert(
            run.clone(),
            Run {
                id: run.clone(),
                bot_id: bot.to_owned(),
                task: "t".to_owned(),
                parent_run_id: None,
                attempt: 1,
                desired: RunStatus::Queued,
                observed: RunStatus::Queued,
                machine_id: "local".to_owned(),
                terminal: None,
                spec_hash: "s".to_owned(),
                policy_hash: "p".to_owned(),
                config_hash: "c".to_owned(),
                idempotency_key: "k".to_owned(),
                created_at_ms: 1,
                updated_at_ms: 1,
                finished_at_ms: None,
                exit_code: None,
                error: None,
                next_action: None,
            },
        );
        state.tasks.insert(
            id.clone(),
            QueueTask {
                id: id.clone(),
                run_id: run,
                bot_id: bot.to_owned(),
                workspace: workspace.to_owned(),
                priority,
                state: TaskState::Created,
                attempts: 0,
                available_at_ms: 1,
                last_error: None,
            },
        );
        id
    }

    fn add_bot(state: &mut StateSnapshot, name: &str) -> String {
        let id = bot_id();
        state.bots.insert(
            id.clone(),
            crate::model::Bot {
                id: id.clone(),
                name: name.to_owned(),
                template: "fixer".to_owned(),
                template_version: "0.1.0".to_owned(),
                pasture_id: "p".to_owned(),
                machine_id: "local".to_owned(),
                fence: FenceProfile::Write,
                argv: vec!["opencode".to_owned()],
                instructions: String::new(),
                parent_bot_id: None,
                depth: 0,
                created_at_ms: 1,
                archived: false,
            },
        );
        id
    }

    #[test]
    fn humano_tem_prioridade_sobre_rotina() {
        let mut state = StateSnapshot::new("default", 1);
        let a = add_bot(&mut state, "a");
        let b = add_bot(&mut state, "b");
        let routine = task(&mut state, TaskPriority::Routine, "one", &a);
        let human = task(&mut state, TaskPriority::Human, "two", &b);
        assert_eq!(dispatchable(&state, 10, 1), vec![human.clone()]);
        assert_eq!(dispatchable(&state, 10, 2), vec![human, routine]);
    }

    #[test]
    fn lock_de_workspace_impede_dois_writers() {
        let mut state = StateSnapshot::new("default", 1);
        let a = add_bot(&mut state, "a");
        let b = add_bot(&mut state, "b");
        let first = task(&mut state, TaskPriority::Human, "same", &a);
        task(&mut state, TaskPriority::Human, "same", &b);
        assert_eq!(dispatchable(&state, 10, 2), vec![first.clone()]);
        state.leases.insert(
            "workspace/same".to_owned(),
            crate::model::Lease {
                key: "same".to_owned(),
                kind: LeaseKind::Workspace,
                owner: first.clone(),
                expires_at_ms: 100,
            },
        );
        assert!(dispatchable(&state, 10, 2).is_empty());
        assert_eq!(dispatchable(&state, 101, 2), vec![second]);
    }

    #[test]
    fn bot_so_pode_ter_uma_task_ativa() {
        let mut state = StateSnapshot::new("default", 1);
        let a = add_bot(&mut state, "a");
        let first = task(&mut state, TaskPriority::Human, "one", &a);
        let second = task(&mut state, TaskPriority::Human, "two", &a);
        state.tasks.get_mut(&first).unwrap().state = TaskState::Active;
        assert!(dispatchable(&state, 10, 8).is_empty());
    }

    #[test]
    fn backoff_e_deterministico_e_limitado() {
        let a = backoff_ms(3, 100, 1000, "task");
        assert_eq!(a, backoff_ms(3, 100, 1000, "task"));
        assert!(a >= 400 && a <= 1000);
        assert_eq!(backoff_ms(30, 100, 1000, "task"), 1000);
    }

    #[test]
    fn retry_so_para_falha_transiente_e_dentro_do_limite() {
        assert!(retry_allowed(true, 1, 3));
        assert!(!retry_allowed(false, 1, 3));
        assert!(!retry_allowed(true, 3, 3));
    }

    #[test]
    fn contagem_ignora_outbox() {
        let mut state = StateSnapshot::new("default", 1);
        let a = add_bot(&mut state, "a");
        let id = task(&mut state, TaskPriority::Human, "one", &a);
        state.outbox.insert(
            new_id(),
            OutboxItem {
                id: new_id(),
                kind: OutboxKind::SpawnTerminal,
                run_id: state.tasks[&id].run_id.clone(),
                task_id: Some(id.clone()),
                state: OutboxState::Pending,
                payload: serde_json::json!({}),
                payload_hash: "h".to_owned(),
                idempotency_key: "k".to_owned(),
                attempts: 0,
                available_at_ms: 1,
                lease_until_ms: None,
                approval_id: None,
                receipt: None,
                last_error: None,
            },
        );
        assert_eq!(counts(&state)["created"], 1);
    }
}
