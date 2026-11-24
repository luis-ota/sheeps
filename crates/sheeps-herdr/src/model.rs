//! Modelos de domínio expostos pela porta Herdr.
//!
//! Os tipos preservam fatos do Core; não inferem sucesso, aprovação ou conclusão.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::HerdrError;

/// Referência durável a um terminal.
///
/// `terminal_id` é o ID local do Core (`t7`). Para máquinas remotas,
/// `machine_id` é o ID permanente; o alias atual é resolvido pelo cliente.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TerminalRef {
    /// ID permanente do Core agregador.
    pub core_id: String,
    /// ID permanente da máquina remota; `None` para o Core local.
    pub machine_id: Option<String>,
    /// ID local retornado pelo Core.
    pub terminal_id: String,
}

impl TerminalRef {
    /// Cria uma referência local.
    pub fn local(core_id: impl Into<String>, terminal_id: impl Into<String>) -> Self {
        Self {
            core_id: core_id.into(),
            machine_id: None,
            terminal_id: terminal_id.into(),
        }
    }

    /// Cria uma referência remota.
    pub fn remote(
        core_id: impl Into<String>,
        machine_id: impl Into<String>,
        terminal_id: impl Into<String>,
    ) -> Self {
        Self {
            core_id: core_id.into(),
            machine_id: Some(machine_id.into()),
            terminal_id: terminal_id.into(),
        }
    }

    /// Endereço volátil para uma chamada ao Core.
    pub fn address(&self, machine_alias: Option<&str>) -> String {
        match (&self.machine_id, machine_alias) {
            (Some(_), Some(alias)) => format!("{alias}/{}", self.terminal_id),
            _ => self.terminal_id.clone(),
        }
    }

    /// Forma estável para diagnósticos, sem depender de alias.
    pub fn as_display(&self) -> String {
        match &self.machine_id {
            Some(machine) => format!("{}/{}@{}", self.core_id, machine, self.terminal_id),
            None => format!("{}/{}", self.core_id, self.terminal_id),
        }
    }

    pub(crate) fn validate(&self) -> Result<(), HerdrError> {
        if self.core_id.trim().is_empty() || self.terminal_id.trim().is_empty() {
            return Err(HerdrError::InvalidParams(
                "TerminalRef exige core_id e terminal_id não vazios".into(),
            ));
        }
        if self
            .machine_id
            .as_ref()
            .is_some_and(|machine| machine.trim().is_empty())
        {
            return Err(HerdrError::InvalidParams(
                "machine_id não pode ser vazio".into(),
            ));
        }
        Ok(())
    }
}

impl fmt::Display for TerminalRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_display())
    }
}

/// Estado do registro do terminal, não do run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TerminalState {
    /// Programa vivo, inclusive um shell de recuperação ainda não iniciado.
    Live,
    /// Programa encerrado.
    Finished,
    /// Palavra desconhecida do Core.
    #[default]
    Unknown,
}

/// Status semântico reportado pelo programa via OSC 7501.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TerminalStatus {
    /// Ausente ou palavra desconhecida.
    #[default]
    Unknown,
    /// Programa aguardando; não é sucesso.
    Idle,
    /// Programa trabalhando.
    Working,
    /// Programa bloqueado.
    Blocked,
    /// Resultado pronto para inspeção; não é sucesso.
    Done,
    /// Erro reportado pelo programa.
    Error,
}

impl TerminalStatus {
    /// Converte a palavra OSC 7501 sem inventar classificação.
    pub fn from_word(word: &str) -> Self {
        match word {
            "idle" => Self::Idle,
            "working" => Self::Working,
            "blocked" => Self::Blocked,
            "done" => Self::Done,
            "error" => Self::Error,
            _ => Self::Unknown,
        }
    }

    /// Palavra canônica, quando conhecida.
    pub fn as_word(self) -> Option<&'static str> {
        match self {
            Self::Idle => Some("idle"),
            Self::Working => Some("working"),
            Self::Blocked => Some("blocked"),
            Self::Done => Some("done"),
            Self::Error => Some("error"),
            Self::Unknown => None,
        }
    }
}

/// Classificação de um status `blocked`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlockedKind {
    /// Permissão do provider.
    Permission,
    /// Pergunta ao humano.
    Question,
    /// Autenticação necessária.
    Auth,
    /// Classificação ausente ou desconhecida.
    Unknown,
}

impl BlockedKind {
    /// Converte `kind` sem inferir pela mensagem.
    pub fn from_word(word: Option<&str>) -> Self {
        match word {
            Some("permission") => Self::Permission,
            Some("question") => Self::Question,
            Some("auth") => Self::Auth,
            _ => Self::Unknown,
        }
    }
}

/// Um registro OSC 7501, preservando a palavra original.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramStatus {
    /// Estado classificado; `Unknown` para palavras novas.
    pub state: TerminalStatus,
    /// Palavra exata enviada pelo programa.
    pub word: String,
    /// Classificação de bloqueio, quando presente.
    pub kind: Option<BlockedKind>,
    /// Mensagem do programa.
    pub msg: Option<String>,
    /// Aplicação que reportou.
    pub app: Option<String>,
    /// Progresso de 0 a 100, quando reportado.
    pub progress: Option<u8>,
    /// Título do registro.
    pub title: Option<String>,
}

/// Processo em foreground do terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForegroundProcess {
    /// PID do líder do grupo.
    pub pid: u32,
    /// Nome do processo.
    pub name: String,
    ///argv observado.
    pub argv: Vec<String>,
    /// Diretório atual resolvido pelo SO.
    pub cwd: String,
}

/// Registro completo de um terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalRecord {
    /// Referência durável.
    pub terminal: TerminalRef,
    /// Estado do registro.
    pub state: TerminalState,
    /// Palavra original de `state`, para forward compatibility.
    pub state_word: String,
    /// Status raiz OSC 7501.
    pub status: Option<ProgramStatus>,
    /// Outros registros OSC 7501 por ID.
    pub records: BTreeMap<String, ProgramStatus>,
    /// Se o programa já reportou algum status.
    pub reported: bool,
    /// Contador de turnos do Core.
    pub turn: u64,
    /// Pai, quando presente.
    pub parent: Option<TerminalRef>,
    /// Labels atuais; o mapa é completo.
    pub labels: BTreeMap<String, String>,
    /// Nome de UX, nunca identidade.
    pub name: Option<String>,
    /// Título atual.
    pub title: String,
    /// Motivo de fim, perda ou pendência.
    pub reason: Option<String>,
    /// Código de saída, quando disponível.
    pub exit_code: Option<i32>,
    /// Sinal Unix, quando disponível.
    pub signal: Option<i32>,
    /// PID do programa, quando vivo.
    pub pid: Option<u32>,
    /// Foreground observado.
    pub foreground: Option<ForegroundProcess>,
    /// Recupera com shell novo após perda; não retoma a tarefa.
    pub keep: bool,
    /// Dimensões atuais.
    pub cols: u16,
    /// Dimensões atuais.
    pub rows: u16,
    /// Criação em milissegundos desde a época.
    pub created_ms: u64,
    /// Fim em milissegundos desde a época.
    pub finished_ms: Option<u64>,
    /// Última mudança de status em milissegundos desde a época.
    pub status_ms: Option<u64>,
    /// `exact` ou `inexact` após crash do Core.
    pub screen: String,
    ///argv inicial.
    pub argv: Vec<String>,
    /// Diretório inicial.
    pub cwd: String,
}

impl TerminalRecord {
    /// Referência durável do registro.
    pub fn terminal_ref(&self) -> &TerminalRef {
        &self.terminal
    }

    /// Se o programa está vivo (inclusive recuperação pendente).
    pub fn is_live(&self) -> bool {
        self.state == TerminalState::Live
    }

    /// Se o spawn inicial ainda está pendente.
    pub fn is_spawn_pending(&self) -> bool {
        self.reason.as_deref() == Some("spawn_pending")
    }

    /// Se todos os labels do filtro estão presentes.
    pub fn matches_labels(&self, labels: &BTreeMap<String, String>) -> bool {
        labels
            .iter()
            .all(|(key, value)| self.labels.get(key) == Some(value))
    }
}

/// Tamanho inicial explícito e determinístico.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSize {
    /// Colunas, pelo menos 1.
    pub cols: u16,
    /// Linhas, pelo menos 1.
    pub rows: u16,
}

impl TerminalSize {
    /// Tamanho padrão do Sheeps, sem depender do default headless do Core.
    pub const DEFAULT: Self = Self {
        cols: 120,
        rows: 40,
    };

    /// Valida dimensões.
    pub fn validate(&self) -> Result<(), HerdrError> {
        if self.cols == 0 || self.rows == 0 {
            return Err(HerdrError::InvalidParams(
                "dimensões iniciais precisam ser maiores que zero".into(),
            ));
        }
        Ok(())
    }
}

impl Default for TerminalSize {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Filtro de listagem. O Core exige todas as labels.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TerminalFilter {
    /// Labels obrigatórias.
    pub labels: BTreeMap<String, String>,
    /// Incluir terminais finalizados.
    pub include_finished: bool,
}

impl TerminalFilter {
    /// Filtro canônico de terminais do Sheeps.
    pub fn sheeps(herd_id: &str) -> Self {
        Self {
            labels: BTreeMap::from([
                ("sheeps".into(), "true".into()),
                ("sheeps.herd".into(), herd_id.into()),
            ]),
            include_finished: false,
        }
    }
}

/// Vista de uma máquina remota.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineView {
    /// ID permanente do Core remoto.
    pub id: String,
    /// Alias atual, volátil.
    pub name: String,
    /// Hostname anunciado.
    pub host: String,
    /// Versão do `hc` quando visto.
    pub version: String,
    /// Estado da conexão.
    pub state: String,
    /// Alvo SSH ou comando `via`.
    pub target: String,
    /// Sessão remota.
    pub session: Option<String>,
    /// Marcador de máquina temporária; não a destrói.
    pub temporary: bool,
    /// Se `target` é um comando provedor.
    pub via: bool,
    /// Motivo de indisponibilidade.
    pub why: Option<String>,
    /// Desde quando está desconectada, em ms desde a época.
    pub since_ms: Option<u64>,
    /// Proteção contra logout, quando conhecida.
    pub keeps_running_after_logout: Option<bool>,
    /// Usuário de linger remoto.
    pub logout_linger_user: Option<String>,
}

/// Snapshot autoritativo de terminais.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSnapshot {
    /// Terminais retornados pelo Core.
    pub terminals: Vec<TerminalRecord>,
    /// Finalizados omitidos pelo filtro.
    pub hidden_finished: u64,
    /// Máquinas agregadas e seus aliases atuais.
    pub machines: Vec<MachineView>,
}

impl TerminalSnapshot {
    /// Substitui o mapa de aliases a partir deste snapshot.
    pub fn machine_aliases(&self) -> BTreeMap<String, String> {
        self.machines
            .iter()
            .map(|machine| (machine.id.clone(), machine.name.clone()))
            .collect()
    }
}

/// Pedido de criação de terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnRequest {
    /// Programa e argumentos explícitos; nunca `sh -c` por padrão.
    pub argv: Vec<String>,
    /// Diretório de trabalho.
    pub cwd: Option<std::path::PathBuf>,
    /// Overrides de ambiente do run.
    pub environment: BTreeMap<String, String>,
    /// Labels aplicadas atomicamente no `terminal.run`.
    pub labels: BTreeMap<String, String>,
    /// Pai explícito; `None` cria raiz sem pai.
    pub parent: Option<TerminalRef>,
    /// Manter shell de recuperação após perda.
    pub keep: bool,
    /// Tamanho inicial.
    pub size: TerminalSize,
    /// ID permanente da máquina alvo; `None` usa o Core local.
    pub machine_id: Option<String>,
    /// Nome de UX opcional.
    pub name: Option<String>,
    /// Filho pode sobreviver ao pai.
    pub outlive_parent: bool,
}

impl SpawnRequest {
    /// Cria um pedido raiz com tamanho determinístico.
    pub fn root(argv: Vec<String>, labels: BTreeMap<String, String>) -> Self {
        Self {
            argv,
            cwd: None,
            environment: BTreeMap::new(),
            labels,
            parent: None,
            keep: false,
            size: TerminalSize::DEFAULT,
            machine_id: None,
            name: None,
            outlive_parent: false,
        }
    }

    pub(crate) fn validate(&self) -> Result<(), HerdrError> {
        if self.argv.is_empty() || self.argv[0].trim().is_empty() {
            return Err(HerdrError::InvalidParams(
                "spawn exige argv não vazio".into(),
            ));
        }
        self.size.validate()?;
        LabelPatch::from(self.labels.clone()).validate()?;
        if let Some(parent) = &self.parent {
            parent.validate()?;
        }
        if let Some(machine_id) = &self.machine_id {
            if machine_id.trim().is_empty() {
                return Err(HerdrError::InvalidParams(
                    "machine_id não pode ser vazio".into(),
                ));
            }
        }
        if let Some(cwd) = &self.cwd {
            if cwd.to_str().is_none() {
                return Err(HerdrError::InvalidParams(
                    "cwd deve ser UTF-8 para JSON-RPC".into(),
                ));
            }
        }
        if let Some(name) = &self.name {
            let valid = !name.is_empty()
                && name.len() <= 32
                && name.bytes().all(|byte| {
                    byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_.".contains(&byte)
                });
            if !valid {
                return Err(HerdrError::InvalidParams(
                    "nome deve ter 1..32 caracteres a-z, 0-9, - _ .".into(),
                ));
            }
        }
        Ok(())
    }
}

/// Pedido de envio de input. `force` não é exposto.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendRequest {
    /// Terminal alvo.
    pub terminal: TerminalRef,
    /// Texto completo; o Core cola e envia Enter.
    pub text: String,
    /// Caller opaco e estável para correlacionar wait.
    pub caller: Option<String>,
    /// Só envia se o status exato for este.
    pub if_status: Option<TerminalStatus>,
}

/// Resultado de envio de input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendOutcome {
    /// Turno em que o texto entrou.
    pub turn: u64,
    /// Status exato no momento do envio.
    pub status: Option<String>,
    /// `Some(true/false)` quando observado; `None` não prova sucesso.
    pub started: Option<bool>,
}

/// Pedido de leitura.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadRequest {
    /// Terminal alvo.
    pub terminal: TerminalRef,
    /// Linhas de histórico acima da tela.
    pub lines: u64,
    /// Caller opaco para correlação.
    pub caller: Option<String>,
}

impl ReadRequest {
    /// Leitura da tela sem histórico.
    pub fn screen(terminal: TerminalRef) -> Self {
        Self {
            terminal,
            lines: 0,
            caller: None,
        }
    }
}

/// Leitura pode ser parcial; `text` não é transcrição autoritativa.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalRead {
    /// Texto observado.
    pub text: String,
    /// Se tudo o que foi pedido está presente.
    pub complete: bool,
    /// `screen`, `history` ou `stitched`.
    pub how: String,
    /// Por que apenas a tela foi lida.
    pub why: Option<String>,
}

/// Pedido de espera. Não há `after_turn` no protocolo do Core.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitRequest {
    /// Terminal alvo.
    pub terminal: TerminalRef,
    /// Caller estável, o mesmo usado no `send`.
    pub caller: String,
    /// Timeout de check-in do Core, em segundos.
    pub timeout: Duration,
    /// Texto de output que encerra a espera.
    pub output: Option<String>,
    /// Esperar filhos em vez do terminal.
    pub children: Option<ChildrenMode>,
    /// Turno esperado, validado pelo cliente quando presente.
    pub expected_turn: Option<u64>,
}

impl WaitRequest {
    /// Cria uma espera para o turno enviado.
    pub fn for_turn(terminal: TerminalRef, caller: String, turn: u64) -> Self {
        Self {
            terminal,
            caller,
            timeout: Duration::from_secs(180),
            output: None,
            children: None,
            expected_turn: Some(turn),
        }
    }
}

/// Modo de espera por filhos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChildrenMode {
    /// Próxima notícia.
    Any,
    /// Até nenhum filho estar trabalhando.
    All,
}

/// Resultado completo de `terminal.wait`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitOutcome {
    /// Terminal relatado pelo Core.
    pub terminal: TerminalRef,
    /// `false` em timeout é check-in, não conclusão.
    pub ended: bool,
    /// Motivo exato retornado pelo Core.
    pub reason: String,
    /// Turno correlacionado.
    pub turn: u64,
    /// Status exato no check-in.
    pub status: Option<String>,
    /// Código de saída.
    pub exit_code: Option<i32>,
    /// Sinal Unix.
    pub signal: Option<i32>,
    /// Remetente de uma mensagem; `None` significa pessoa.
    pub from: Option<String>,
    /// Resultados de filhos, quando pedidos.
    pub children: Vec<WaitOutcome>,
}

impl WaitOutcome {
    /// Timeout e mensagem são check-ins.
    pub fn is_check_in(&self) -> bool {
        !self.ended || matches!(self.reason.as_str(), "timeout" | "message" | "not_started")
    }
}

/// Patch de labels; valor vazio remove a chave.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LabelPatch(pub BTreeMap<String, String>);

impl From<BTreeMap<String, String>> for LabelPatch {
    fn from(value: BTreeMap<String, String>) -> Self {
        Self(value)
    }
}

impl LabelPatch {
    /// Valida chaves e valores sem aceitar segredos ou quebras de linha.
    pub fn validate(&self) -> Result<(), HerdrError> {
        for (key, value) in &self.0 {
            validate_label_key(key)?;
            if value.is_empty() {
                if is_ownership_key(key) {
                    return Err(HerdrError::InvalidParams(format!(
                        "label de ownership {key} não pode ser removida"
                    )));
                }
                continue;
            }
            validate_label_value(key, value)?;
        }
        Ok(())
    }

    /// Aplica o patch a um mapa completo.
    pub fn apply(&self, labels: &mut BTreeMap<String, String>) {
        for (key, value) in &self.0 {
            if value.is_empty() {
                labels.remove(key);
            } else {
                labels.insert(key.clone(), value.clone());
            }
        }
    }
}

/// Labels canônicas de ownership do Sheeps.
pub const SHEEPS_MARKER: &str = "sheeps";
pub const HERD_LABEL: &str = "sheeps.herd";
pub const BOT_LABEL: &str = "sheeps.bot_id";
pub const RUN_LABEL: &str = "sheeps.run_id";
pub const ATTEMPT_LABEL: &str = "sheeps.attempt";
pub const SPAWN_LABEL: &str = "sheeps.spawn_id";

const OWNERSHIP_KEYS: &[&str] = &[
    SHEEPS_MARKER,
    HERD_LABEL,
    BOT_LABEL,
    RUN_LABEL,
    ATTEMPT_LABEL,
    SPAWN_LABEL,
];

fn is_ownership_key(key: &str) -> bool {
    OWNERSHIP_KEYS.contains(&key)
}

fn validate_label_key(key: &str) -> Result<(), HerdrError> {
    let valid = !key.is_empty()
        && key.len() <= 64
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte));
    if valid {
        Ok(())
    } else {
        Err(HerdrError::InvalidParams(format!(
            "chave de label inválida: {key}"
        )))
    }
}

fn validate_label_value(key: &str, value: &str) -> Result<(), HerdrError> {
    if value.len() > 256 || value.chars().any(char::is_control) {
        return Err(HerdrError::InvalidParams(format!(
            "valor da label {key} excede o limite ou contém controle"
        )));
    }
    match key {
        SHEEPS_MARKER if value != "true" => {
            return Err(HerdrError::InvalidParams(
                "label sheeps deve ser true".into(),
            ));
        }
        BOT_LABEL | RUN_LABEL | SPAWN_LABEL => {
            ulid::Ulid::from_string(value)
                .map_err(|_| HerdrError::InvalidParams(format!("{key} deve ser um ULID")))?;
        }
        ATTEMPT_LABEL => {
            let attempt: u32 = value.parse().map_err(|_| {
                HerdrError::InvalidParams("sheeps.attempt deve ser inteiro positivo".into())
            })?;
            if attempt == 0 {
                return Err(HerdrError::InvalidParams(
                    "sheeps.attempt deve ser inteiro positivo".into(),
                ));
            }
        }
        _ => {}
    }
    Ok(())
}

/// Ownership completo de um run/tentativa.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunOwnership {
    /// Rebanho.
    pub herd_id: String,
    /// Bot ULID.
    pub bot_id: String,
    /// Run ULID.
    pub run_id: String,
    /// Tentativa positiva.
    pub attempt: u32,
    /// Token ULID de idempotência local do spawn.
    pub spawn_id: String,
}

impl RunOwnership {
    /// Valida e produz o mapa canônico de labels.
    pub fn labels(&self) -> Result<BTreeMap<String, String>, HerdrError> {
        if self.herd_id.trim().is_empty() || self.herd_id.len() > 128 {
            return Err(HerdrError::InvalidParams(
                "herd_id deve ter 1..128 caracteres".into(),
            ));
        }
        if self.herd_id.chars().any(char::is_control) {
            return Err(HerdrError::InvalidParams(
                "herd_id não pode conter controle".into(),
            ));
        }
        let labels = BTreeMap::from([
            (SHEEPS_MARKER.into(), "true".into()),
            (HERD_LABEL.into(), self.herd_id.clone()),
            (BOT_LABEL.into(), self.bot_id.clone()),
            (RUN_LABEL.into(), self.run_id.clone()),
            (ATTEMPT_LABEL.into(), self.attempt.to_string()),
            (SPAWN_LABEL.into(), self.spawn_id.clone()),
        ]);
        LabelPatch::from(labels.clone()).validate()?;
        Ok(labels)
    }

    /// Lê ownership somente se todas as labels canônicas existem.
    pub fn from_labels(labels: &BTreeMap<String, String>) -> Result<Option<Self>, HerdrError> {
        let required = [HERD_LABEL, BOT_LABEL, RUN_LABEL, ATTEMPT_LABEL, SPAWN_LABEL];
        if !required.iter().all(|key| labels.contains_key(*key)) {
            return Ok(None);
        }
        let ownership = Self {
            herd_id: labels[HERD_LABEL].clone(),
            bot_id: labels[BOT_LABEL].clone(),
            run_id: labels[RUN_LABEL].clone(),
            attempt: labels[ATTEMPT_LABEL]
                .parse()
                .map_err(|_| HerdrError::Conflict("attempt inválido".into()))?,
            spawn_id: labels[SPAWN_LABEL].clone(),
        };
        ownership.labels()?;
        Ok(Some(ownership))
    }

    /// Se o registro carrega exatamente este ownership.
    pub fn matches(&self, labels: &BTreeMap<String, String>) -> bool {
        labels.get(SHEEPS_MARKER).map(String::as_str) == Some("true")
            && labels.get(HERD_LABEL) == Some(&self.herd_id)
            && labels.get(BOT_LABEL) == Some(&self.bot_id)
            && labels.get(RUN_LABEL) == Some(&self.run_id)
            && labels.get(ATTEMPT_LABEL) == Some(&self.attempt.to_string())
            && labels.get(SPAWN_LABEL) == Some(&self.spawn_id)
    }
}

/// Impede sobrescrever ownership já estabelecido.
pub(crate) fn ensure_no_ownership_conflict(
    existing: &BTreeMap<String, String>,
    patch: &LabelPatch,
) -> Result<(), HerdrError> {
    for key in OWNERSHIP_KEYS {
        if let Some(next) = patch.0.get(*key) {
            if let Some(current) = existing.get(*key) {
                if current != next {
                    return Err(HerdrError::Conflict(format!(
                        "label de ownership {key} já pertence a outro run/spawn"
                    )));
                }
            }
        }
    }
    Ok(())
}

/// Filtro da subscrição de eventos.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EventFilter {
    /// Labels obrigatórias.
    pub labels: BTreeMap<String, String>,
    /// Terminal específico.
    pub terminal: Option<TerminalRef>,
    /// Filhos de um terminal.
    pub children_of: Option<TerminalRef>,
}

impl EventFilter {
    /// Filtro canônico de terminais do Sheeps.
    pub fn sheeps(herd_id: &str) -> Self {
        Self {
            labels: BTreeMap::from([
                (SHEEPS_MARKER.into(), "true".into()),
                (HERD_LABEL.into(), herd_id.into()),
            ]),
            terminal: None,
            children_of: None,
        }
    }

    pub(crate) fn validate(&self) -> Result<(), HerdrError> {
        LabelPatch::from(self.labels.clone()).validate()?;
        if let Some(terminal) = &self.terminal {
            terminal.validate()?;
        }
        if let Some(parent) = &self.children_of {
            parent.validate()?;
        }
        if self.terminal.is_some() && self.children_of.is_some() {
            return Err(HerdrError::InvalidParams(
                "event filter não aceita terminal e children_of juntos".into(),
            ));
        }
        Ok(())
    }
}

/// Efeito observado de `terminal.interrupt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InterruptEffect {
    /// Saiu de working ou voltou ao prompt.
    Stopped,
    /// Programa encerrou.
    Exited,
    /// Continuou trabalhando.
    StillWorking,
    /// Programa não reporta status ou palavra desconhecida.
    Unknown(String),
}

/// Resultado de interrupção, sem escalar para kill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterruptOutcome {
    /// Tecla enviada (`esc` ou `ctrl+c`).
    pub key: String,
    /// Efeito observado.
    pub outcome: InterruptEffect,
}

/// Política de cancelamento de uma árvore.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelPolicy {
    /// Tempo de observação após interromper folhas.
    pub interrupt_timeout: Duration,
    /// Prazo total do cancelamento.
    pub overall_timeout: Duration,
    /// Número máximo de passagens de listagem/kill.
    pub max_passes: u32,
}

impl Default for CancelPolicy {
    fn default() -> Self {
        Self {
            interrupt_timeout: Duration::from_secs(2),
            overall_timeout: Duration::from_secs(30),
            max_passes: 3,
        }
    }
}

impl CancelPolicy {
    pub(crate) fn validate(&self) -> Result<(), HerdrError> {
        if self.max_passes == 0 || self.overall_timeout.is_zero() {
            return Err(HerdrError::InvalidParams(
                "cancel policy exige max_passes > 0 e overall_timeout > 0".into(),
            ));
        }
        Ok(())
    }
}

/// Resultado do cancelamento.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelOutcome {
    /// Raiz pedida.
    pub root: TerminalRef,
    /// Terminais interrompidos.
    pub interrupted: Vec<TerminalRef>,
    /// Terminais finalizados por kill.
    pub killed: Vec<TerminalRef>,
    /// Terminais já finalizados.
    pub already_finished: Vec<TerminalRef>,
    /// Terminais ainda vivos ou pendentes.
    pub remaining: Vec<TerminalRef>,
    /// Se nenhum terminal observado restou.
    pub complete: bool,
    /// Processos destacados podem sobreviver mesmo com a árvore observada vazia.
    pub detached_processes_may_survive: bool,
    /// Falhas parciais observadas.
    pub errors: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ownership() -> RunOwnership {
        RunOwnership {
            herd_id: "herd-1".into(),
            bot_id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
            run_id: "01ARZ3NDEKTSV4RRFFQ69G5FAW".into(),
            attempt: 1,
            spawn_id: "01ARZ3NDEKTSV4RRFFQ69G5FAX".into(),
        }
    }

    #[test]
    fn status_default_e_unknown() {
        assert_eq!(TerminalStatus::default(), TerminalStatus::Unknown);
        assert_eq!(TerminalStatus::from_word("future"), TerminalStatus::Unknown);
        assert_eq!(TerminalStatus::from_word("done"), TerminalStatus::Done);
    }

    #[test]
    fn ownership_valida_ulids_e_attempt() {
        let owner = ownership();
        let labels = owner.labels().unwrap();
        assert_eq!(
            RunOwnership::from_labels(&labels).unwrap(),
            Some(owner.clone())
        );

        let mut invalid = owner.clone();
        invalid.attempt = 0;
        assert!(matches!(
            invalid.labels(),
            Err(HerdrError::InvalidParams(_))
        ));
    }

    #[test]
    fn patch_nao_sobrescreve_ownership() {
        let labels = ownership().labels().unwrap();
        let patch = LabelPatch(BTreeMap::from([(
            RUN_LABEL.into(),
            "01ARZ3NDEKTSV4RRFFQ69G5FAY".into(),
        )]));
        assert!(matches!(
            ensure_no_ownership_conflict(&labels, &patch),
            Err(HerdrError::Conflict(_))
        ));
    }

    #[test]
    fn label_rejeita_controle_e_segredo_longo() {
        let patch = LabelPatch(BTreeMap::from([("note".into(), "a\nb".into())]));
        assert!(patch.validate().is_err());
        let patch = LabelPatch(BTreeMap::from([("note".into(), "x".repeat(257))]));
        assert!(patch.validate().is_err());
    }

    #[test]
    fn wait_timeout_e_message_sao_check_in() {
        let mut outcome = WaitOutcome {
            terminal: TerminalRef::local("core", "t1"),
            ended: false,
            reason: "timeout".into(),
            turn: 2,
            status: Some("working".into()),
            exit_code: None,
            signal: None,
            from: None,
            children: vec![],
        };
        assert!(outcome.is_check_in());
        outcome.ended = true;
        outcome.reason = "message".into();
        assert!(outcome.is_check_in());
    }
}
