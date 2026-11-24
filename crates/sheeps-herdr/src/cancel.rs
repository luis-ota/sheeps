//! Planejamento puro da árvore de cancelamento.

use std::collections::{BTreeMap, BTreeSet};

use crate::error::HerdrError;
use crate::model::{
    HERD_LABEL, RUN_LABEL, SHEEPS_MARKER, RunOwnership, TerminalRecord, TerminalRef,
    TerminalSnapshot,
};

/// Reconstrói a árvore e ordena folhas antes dos pais.
///
/// Inclui nós do mesmo run mesmo que estejam fora da descendência direta.
/// Nenhum kill é executado aqui.
pub(crate) fn plan_tree(
    snapshot: &TerminalSnapshot,
    root: &TerminalRef,
    ownership: &RunOwnership,
) -> Result<Vec<TerminalRecord>, HerdrError> {
    let records: BTreeMap<&TerminalRef, &TerminalRecord> = snapshot
        .terminals
        .iter()
        .map(|record| (&record.terminal, record))
        .collect();
    let root_record = records
        .get(root)
        .ok_or_else(|| HerdrError::UnknownTerminal(root.clone()))?;
    if !ownership.matches(&root_record.labels) {
        return Err(HerdrError::Conflict(
            "terminal raiz não pertence ao run esperado".into(),
        ));
    }

    let mut included = BTreeSet::from([root.clone()]);
    for record in &snapshot.terminals {
        let same_run = record.labels.get(SHEEPS_MARKER).map(String::as_str) == Some("true")
            && record.labels.get(HERD_LABEL) == Some(&ownership.herd_id)
            && record.labels.get(RUN_LABEL) == Some(&ownership.run_id);
        if same_run {
            included.insert(record.terminal.clone());
        }
    }

    loop {
        let mut added = false;
        for record in &snapshot.terminals {
            if included.contains(&record.terminal) {
                continue;
            }
            if record
                .parent
                .as_ref()
                .is_some_and(|parent| included.contains(parent))
            {
                included.insert(record.terminal.clone());
                added = true;
            }
        }
        if !added {
            break;
        }
    }

    let mut remaining = included;
    let mut ordered = Vec::with_capacity(remaining.len());
    while !remaining.is_empty() {
        let leaves: Vec<TerminalRef> = remaining
            .iter()
            .filter(|terminal| {
                !snapshot.terminals.iter().any(|record| {
                    remaining.contains(&record.terminal)
                        && record.parent.as_ref() == Some(*terminal)
                })
            })
            .cloned()
            .collect();
        if leaves.is_empty() {
            return Err(HerdrError::Conflict(
                "ciclo na árvore de terminais; cancelamento requer reconciliação".into(),
            ));
        }
        for terminal in leaves {
            if let Some(record) = records.get(&terminal) {
                ordered.push((*record).clone());
            }
            remaining.remove(&terminal);
        }
    }
    Ok(ordered)
}

/// Se um registro ainda precisa de kill explícito.
pub(crate) fn needs_kill(record: &TerminalRecord) -> bool {
    record.is_live() || record.is_spawn_pending()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        ATTEMPT_LABEL, BOT_LABEL, SPAWN_LABEL, TerminalState,
    };

    fn ownership() -> RunOwnership {
        RunOwnership {
            herd_id: "herd".into(),
            bot_id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
            run_id: "01ARZ3NDEKTSV4RRFFQ69G5FAW".into(),
            attempt: 1,
            spawn_id: "01ARZ3NDEKTSV4RRFFQ69G5FAX".into(),
        }
    }

    fn record(id: &str, parent: Option<&str>, owner: &RunOwnership) -> TerminalRecord {
        let mut labels = owner.labels().unwrap();
        if id == "outsider" {
            labels.insert(RUN_LABEL.into(), "another-run".into());
        }
        TerminalRecord {
            terminal: TerminalRef::local("core", id),
            state: TerminalState::Live,
            state_word: "live".into(),
            status: None,
            records: BTreeMap::new(),
            reported: false,
            turn: 0,
            parent: parent.map(|parent| TerminalRef::local("core", parent)),
            labels,
            name: None,
            title: String::new(),
            reason: None,
            exit_code: None,
            signal: None,
            pid: Some(1),
            foreground: None,
            keep: true,
            cols: 120,
            rows: 40,
            created_ms: 1,
            finished_ms: None,
            status_ms: None,
            screen: "exact".into(),
            argv: vec!["agent".into()],
            cwd: "/tmp".into(),
        }
    }

    #[test]
    fn ordena_folhas_antes_dos_pais_e_inclui_outlive_parent() {
        let owner = ownership();
        let snapshot = TerminalSnapshot {
            terminals: vec![
                record("t1", None, &owner),
                record("t2", Some("t1"), &owner),
                record("t3", Some("t2"), &owner),
                record("outsider", None, &owner),
            ],
            hidden_finished: 0,
            machines: vec![],
        };
        let plan = plan_tree(&snapshot, &TerminalRef::local("core", "t1"), &owner).unwrap();
        let ids: Vec<_> = plan.iter().map(|record| record.terminal.terminal_id.as_str()).collect();
        assert_eq!(ids, vec!["outsider", "t3", "t2", "t1"]);
    }

    #[test]
    fn inclui_no_do_run_fora_da_arvore() {
        let owner = ownership();
        let snapshot = TerminalSnapshot {
            terminals: vec![
                record("t1", None, &owner),
                record("t9", None, &owner),
            ],
            hidden_finished: 0,
            machines: vec![],
        };
        let plan = plan_tree(&snapshot, &TerminalRef::local("core", "t1"), &owner).unwrap();
        assert_eq!(plan.len(), 2);
    }

    #[test]
    fn recusa_raiz_de_outro_run() {
        let owner = ownership();
        let snapshot = TerminalSnapshot {
            terminals: vec![record("t1", None, &owner)],
            hidden_finished: 0,
            machines: vec![],
        };
        let mut other = owner.clone();
        other.run_id = "01ARZ3NDEKTSV4RRFFQ69G5FAY".into();
        assert!(matches!(
            plan_tree(&snapshot, &TerminalRef::local("core", "t1"), &other),
            Err(HerdrError::Conflict(_))
        ));
    }

    #[test]
    fn labels_do_run_sao_usadas_sem_depender_de_nome() {
        let owner = ownership();
        let mut root = record("t1", None, &owner);
        root.name = Some("nome-volatil".into());
        assert_eq!(root.labels[BOT_LABEL], owner.bot_id);
        assert_eq!(root.labels[ATTEMPT_LABEL], "1");
        assert_eq!(root.labels[SPAWN_LABEL], owner.spawn_id);
    }
}
