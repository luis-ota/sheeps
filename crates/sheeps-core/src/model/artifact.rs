//! Artefatos são referências a conteúdo externo, nunca conteúdo no domínio.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult};
use crate::events::{DomainEvent, EventMeta, EventPayload};
use crate::hash::ContentHash;
use crate::ids::{ArtifactId, AttemptId, RunId};
use crate::model::Run;
use crate::time::Timestamp;

/// Tipo de artefato produzido por um run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    /// Patch aplicável.
    Patch,
    /// Log de testes.
    TestsLog,
    /// Revisão.
    Review,
    /// Relatório.
    Report,
    /// Diff.
    Diff,
    /// Saída genérica.
    Output,
}

/// Referência persistente a um artefato.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    /// ID do artefato.
    pub id: ArtifactId,
    /// Run produtor.
    pub run_id: RunId,
    /// Attempt produtor.
    pub attempt_id: AttemptId,
    /// Tipo.
    pub kind: ArtifactKind,
    /// Caminho relativo dentro do diretório de artefatos.
    pub relative_path: PathBuf,
    /// Hash obrigatório do conteúdo.
    pub content_hash: ContentHash,
    /// Tamanho obrigatório em bytes.
    pub size_bytes: u64,
    /// Instante de registro.
    pub created_at: Timestamp,
}

impl Artifact {
    /// Cria um artefato garantindo que o attempt pertence ao run.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: ArtifactId,
        run: &Run,
        attempt_id: AttemptId,
        kind: ArtifactKind,
        relative_path: PathBuf,
        content_hash: ContentHash,
        size_bytes: u64,
        created_at: Timestamp,
        meta: EventMeta,
    ) -> DomainResult<(Self, DomainEvent)> {
        if run.current_attempt_id != Some(attempt_id) {
            return Err(DomainError::invariant(
                "artefato deve referenciar o attempt atual do run",
            ));
        }
        validate_relative_path(&relative_path)?;
        let artifact = Self {
            id,
            run_id: run.id,
            attempt_id,
            kind,
            relative_path,
            content_hash,
            size_bytes,
            created_at,
        };
        let event = DomainEvent::new(
            EventPayload::ArtifactRecorded {
                artifact_id: artifact.id,
                attempt_id: artifact.attempt_id,
                kind: artifact.kind,
                content_hash: artifact.content_hash,
                size_bytes: artifact.size_bytes,
            },
            run.bot_id,
            meta,
        )
        .for_run(run.id)
        .for_attempt(attempt_id)
        .with_policy(run.bot_snapshot.policy.version);
        Ok((artifact, event))
    }

    /// Valida um artefato reidratado. A relação com o run é verificada pelo
    /// store/coordinator ao carregar os agregados.
    pub fn validate(&self) -> DomainResult<()> {
        validate_relative_path(&self.relative_path)
    }
}

fn validate_relative_path(path: &Path) -> DomainResult<()> {
    if path.as_os_str().is_empty()
        || path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(DomainError::invalid_value("relative_path"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{BotId, CorrelationId, EventId};
    use crate::model::{Bot, BotSnapshot, HumanId, IdempotencyKey, ProviderConfig, RunLimits};
    use crate::policy::{Fence, PolicySnapshot, PolicyVersion};
    use std::collections::BTreeSet;
    use ulid::Ulid;

    fn run() -> Run {
        let mut value = build_run();
        value.current_attempt_id = Some(AttemptId::from(Ulid::from_parts(1, 4)));
        value
    }

    fn build_run() -> Run {
        let bot = Bot::new(
            BotId::from(Ulid::from_parts(1, 1)),
            "helper".into(),
            HumanId::new("user-1").unwrap(),
            "Instruções".into(),
            ProviderConfig::new("generic".into(), vec!["provider".into()], "small".into()).unwrap(),
            PathBuf::from("/workspace"),
            PolicySnapshot::new(PolicyVersion::new(1), Fence::Act, BTreeSet::new()),
            RunLimits::default(),
            Timestamp::from_millis(1),
        )
        .unwrap();
        let snapshot: BotSnapshot = bot.snapshot();
        let spec_hash =
            Run::compute_spec_hash("Tarefa", &["Critério".to_string()], &snapshot).unwrap();
        Run::from_snapshot(
            RunId::from(Ulid::from_parts(1, 2)),
            bot.id,
            IdempotencyKey::new("run-1").unwrap(),
            crate::model::RunTrigger::Manual,
            "Tarefa".into(),
            vec!["Critério".into()],
            snapshot,
            spec_hash,
            Timestamp::from_millis(2),
        )
        .unwrap()
    }

    fn meta() -> EventMeta {
        EventMeta {
            event_id: EventId::from(Ulid::from_parts(1, 10)),
            occurred_at: Timestamp::from_millis(10),
            correlation_id: CorrelationId::from(Ulid::from_parts(1, 11)),
        }
    }

    #[test]
    fn artefato_rejeita_path_invalido() {
        for path in ["", "/abs", "../escape", "safe/../../escape"] {
            assert!(
                Artifact::new(
                    ArtifactId::from(Ulid::from_parts(1, 3)),
                    &run(),
                    AttemptId::from(Ulid::from_parts(1, 4)),
                    ArtifactKind::Report,
                    PathBuf::from(path),
                    ContentHash::compute_bytes(b"data"),
                    4,
                    Timestamp::from_millis(10),
                    meta(),
                )
                .is_err()
            );
        }
    }

    #[test]
    fn artefato_de_outro_attempt_e_rejeitado() {
        let value = run();
        assert!(
            Artifact::new(
                ArtifactId::from(Ulid::from_parts(1, 3)),
                &value,
                AttemptId::from(Ulid::from_parts(1, 99)),
                ArtifactKind::Report,
                PathBuf::from("reports/result.md"),
                ContentHash::compute_bytes(b"data"),
                4,
                Timestamp::from_millis(10),
                meta(),
            )
            .is_err()
        );
    }
}
