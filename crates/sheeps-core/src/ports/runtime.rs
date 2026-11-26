//! Porta sincrona para execução de terminais.
//!
//! Subscrições, cursores, snapshots e reconexão pertencem ao adapter. O core
//! recebe apenas observações tipadas e nunca interpreta a tela do terminal.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult};
use crate::ids::{AttemptId, BotId, RunId};
use crate::model::{IdempotencyKey, approval::ActionPayload};

/// Referência opaca a um terminal criado pelo runtime.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TerminalRef {
    /// ID retornado pelo runtime; nunca é inventado pelo Sheeps.
    pub terminal_id: String,
    /// Máquina opcional para runtimes remotos.
    pub machine_id: Option<String>,
}

impl TerminalRef {
    /// Valida e cria uma referência de terminal.
    pub fn new(terminal_id: impl Into<String>, machine_id: Option<String>) -> DomainResult<Self> {
        let terminal_id = terminal_id.into();
        validate_runtime_id("terminal_id", &terminal_id)?;
        if let Some(machine) = &machine_id {
            validate_runtime_id("machine_id", machine)?;
        }
        Ok(Self {
            terminal_id,
            machine_id,
        })
    }
}

/// Labels fixas de rastreabilidade; não há mapa livre de labels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeLabels {
    /// Marcador fixo que identifica terminais do Sheeps.
    pub sheeps: bool,
    /// Bot dono do run.
    pub bot_id: BotId,
    /// Run em execução.
    pub run_id: RunId,
    /// Número do attempt (sempre 1 no MVP).
    pub attempt: u8,
}

/// Pedido de criação de terminal, sem segredos.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnRequest {
    /// Run dono do terminal.
    pub run_id: RunId,
    /// Attempt dono do terminal.
    pub attempt_id: AttemptId,
    /// Bot dono do run.
    pub bot_id: BotId,
    /// Comando e argumentos do provider.
    pub argv: Vec<String>,
    /// Diretório de trabalho já resolvido pelo coordenador.
    pub cwd: PathBuf,
    /// Chave de idempotência do run.
    pub idempotency_key: IdempotencyKey,
    /// Labels fixas de rastreabilidade.
    pub labels: RuntimeLabels,
}

impl SpawnRequest {
    /// Valida e cria um pedido de spawn.
    pub fn new(
        run_id: RunId,
        attempt_id: AttemptId,
        bot_id: BotId,
        argv: Vec<String>,
        cwd: PathBuf,
        idempotency_key: IdempotencyKey,
    ) -> DomainResult<Self> {
        if argv.is_empty() || argv.first().is_some_and(String::is_empty) {
            return Err(DomainError::invalid_value("argv"));
        }
        if argv.iter().any(|arg| arg.contains('\0')) {
            return Err(DomainError::invalid_value("argv"));
        }
        if cwd.as_os_str().is_empty() {
            return Err(DomainError::invalid_value("cwd"));
        }
        Ok(Self {
            run_id,
            attempt_id,
            bot_id,
            argv,
            cwd,
            labels: RuntimeLabels {
                sheeps: true,
                bot_id,
                run_id,
                attempt: 1,
            },
            idempotency_key,
        })
    }
}

/// Classificação estruturada de um bloqueio do runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "data")]
pub enum BlockedReason {
    /// Ação emitida por uma ferramenta estruturada do Sheeps.
    StructuredAction(ActionPayload),
    /// Pergunta que exige resposta humana.
    Question,
    /// Autenticação ou permissão do provider.
    Auth,
    /// Bloqueio que não pôde ser classificado.
    Unknown,
}

/// Estado observado no runtime. `Done`, `Idle` e exit zero não são sucesso.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "status", content = "data")]
pub enum RuntimeStatus {
    /// Provider trabalhando.
    Working,
    /// Resultado pronto para inspeção.
    Done,
    /// Terminal ocioso; não implica conclusão.
    Idle,
    /// Processo encerrado com o código informado.
    Exited { code: i32 },
    /// Provider bloqueado; a classificação determina o tratamento.
    Blocked(BlockedReason),
    /// Erro estruturado do runtime/provider.
    Error,
    /// Runtime ou observação desapareceram.
    Lost,
}

/// Observação pontual e tipada de um terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeObservation {
    /// Status observado.
    pub status: RuntimeStatus,
}

impl RuntimeObservation {
    /// Cria uma observação.
    pub const fn new(status: RuntimeStatus) -> Self {
        Self { status }
    }
}

/// Executa terminais e devolve observações sanitizadas.
pub trait RuntimePort {
    /// Cria um terminal.
    fn spawn(&self, request: SpawnRequest) -> DomainResult<TerminalRef>;
    /// Envia input ao terminal. O conteúdo nunca deve virar evento/log do core.
    fn send(&self, terminal: &TerminalRef, input: &str) -> DomainResult<()>;
    /// Lê o estado atual do terminal.
    fn observe(&self, terminal: &TerminalRef) -> DomainResult<RuntimeObservation>;
    /// Solicita parada da árvore do terminal.
    fn stop(&self, terminal: &TerminalRef) -> DomainResult<()>;
}

fn validate_runtime_id(field: &'static str, value: &str) -> DomainResult<()> {
    if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return Err(DomainError::invalid_value(field));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::BotId;
    use crate::model::IdempotencyKey;
    use ulid::Ulid;

    #[test]
    fn spawn_usa_labels_fixas_e_rejeita_comando_vazio() {
        let run = RunId::from_ulid(Ulid::from_parts(1, 1));
        let bot = BotId::from_ulid(Ulid::from_parts(1, 2));
        let attempt = AttemptId::from_ulid(Ulid::from_parts(1, 3));
        let request = SpawnRequest::new(
            run,
            attempt,
            bot,
            vec!["provider".into(), "--model".into(), "small".into()],
            PathBuf::from("/workspace"),
            IdempotencyKey::new("run-1").unwrap(),
        )
        .unwrap();
        assert!(request.labels.sheeps);
        assert_eq!(request.labels.run_id, run);
        assert_eq!(request.labels.attempt, 1);
        assert!(
            SpawnRequest::new(
                run,
                attempt,
                bot,
                vec![],
                PathBuf::from("/workspace"),
                IdempotencyKey::new("run-1").unwrap(),
            )
            .is_err()
        );
    }

    #[test]
    fn terminal_rejeita_id_vazio() {
        assert!(TerminalRef::new("", None).is_err());
        assert!(TerminalRef::new("term\n1", None).is_err());
    }
}
