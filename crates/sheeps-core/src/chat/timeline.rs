//! Timeline tipada: autoria obrigatória, partes por tipo e cartões de ação.
//!
//! Nada aqui deriva sucesso de silêncio, bytes ou código de saída. `unknown` é
//! um estado de primeira classe e tem palavra e estilo próprios.

use serde::{Deserialize, Serialize};

use crate::chat::ids::{MessageId, TurnId};
use crate::time::Timestamp;

/// Quem escreveu a mensagem. Confundir isso é um bug de produto.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "origin", content = "data")]
pub enum Origin {
    /// O humano local.
    Human,
    /// Um sheep do flock.
    Sheep,
    /// O próprio Sheeps.
    System,
    /// Um sheep falando com outro; nunca conta como fala humana.
    SheepToSheep {
        /// Sheep remetente.
        from: String,
        /// Sheep destinatário.
        to: String,
    },
}

impl Origin {
    /// Rótulo textual do autor, sem depender de cor.
    pub fn label(&self, author_id: Option<&str>) -> String {
        match self {
            Self::Human => "you".to_owned(),
            Self::Sheep => author_id.unwrap_or("sheep").to_owned(),
            Self::System => "system".to_owned(),
            Self::SheepToSheep { from, to } => format!("{from} → {to}"),
        }
    }

    /// Um sheep nunca responde um gate nem aprova nada.
    pub const fn is_human(&self) -> bool {
        matches!(self, Self::Human)
    }

    /// Palavra persistida na coluna `origin`.
    pub const fn word(&self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Sheep => "sheep",
            Self::System => "system",
            Self::SheepToSheep { .. } => "sheep_to_sheep",
        }
    }
}

/// Estado de um cartão de ação.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionStatus {
    /// Ainda em execução.
    Running,
    /// Terminou com sucesso declarado pelo adaptador.
    Ok,
    /// Terminou com falha declarada.
    Failed,
    /// Cancelada.
    Cancelled,
    /// O adaptador não confirma o resultado.
    Unknown,
}

impl ActionStatus {
    /// Palavra do cartão; `unknown` nunca usa o estilo de sucesso.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Ok => "ok",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Unknown => "unknown",
        }
    }

    /// Se a ação terminou.
    pub const fn is_terminal(self) -> bool {
        !matches!(self, Self::Running)
    }
}

/// Cartão de ação: comando, diretório, status, duração e saída truncada.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionCard {
    /// Família declarada pelo adaptador (`exec`, `push`, ...).
    pub kind: String,
    /// Comando exato como foi solicitado.
    pub command: String,
    /// Diretório de trabalho, quando declarado.
    pub cwd: Option<String>,
    /// Status atual.
    pub status: ActionStatus,
    /// Início observado.
    pub started_at: Option<Timestamp>,
    /// Fim observado.
    pub ended_at: Option<Timestamp>,
    /// Código de saída, quando o adaptador reportou.
    pub exit_code: Option<i32>,
    /// Saída capturada, já truncada pelo adaptador.
    pub output: Option<String>,
    /// Quantas linhas foram omitidas da captura.
    pub omitted_lines: u32,
}

impl ActionCard {
    /// Cria um cartão mínimo.
    pub fn new(kind: impl Into<String>, command: impl Into<String>, status: ActionStatus) -> Self {
        Self {
            kind: kind.into(),
            command: command.into(),
            cwd: None,
            status,
            started_at: None,
            ended_at: None,
            exit_code: None,
            output: None,
            omitted_lines: 0,
        }
    }

    /// Duração só existe quando início e fim foram observados.
    pub fn duration_ms(&self) -> Option<u64> {
        let (Some(start), Some(end)) = (self.started_at, self.ended_at) else {
            return None;
        };
        end.duration_since(start)
    }

    /// Primeira linha do cartão: o que rodou e como terminou.
    pub fn headline(&self) -> String {
        let mut line = format!("{}  {}", self.command, self.status.word());
        if let Some(duration) = self.duration_ms() {
            line.push_str(&format!(" · {:.1}s", duration as f64 / 1000.0));
        }
        line
    }

    /// Saída resumida, no máximo `lines` linhas, com aviso de truncamento.
    pub fn output_excerpt(&self, lines: usize) -> Vec<String> {
        let Some(output) = &self.output else {
            return Vec::new();
        };
        let mut excerpt: Vec<String> = output.lines().take(lines).map(str::to_owned).collect();
        let total = output.lines().count();
        if total > lines {
            excerpt.push(format!("… {} more lines", total - lines));
        }
        excerpt
    }
}

/// Referência a um artefato revisável.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactRef {
    /// `diff_turn`, `diff_working`, `diff_branch`, `log`, `checks`, `export`.
    pub kind: String,
    /// Rótulo curto exibido no chip.
    pub label: String,
    /// Caminho relativo, quando existe.
    pub path: Option<String>,
}

/// Parte de uma mensagem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Part {
    /// Texto, opcionalmente markdown.
    Text {
        /// Conteúdo.
        text: String,
        /// Se o adaptador declara markdown.
        markdown: bool,
    },
    /// Cartão de ação.
    Action(ActionCard),
    /// Chip de artefato.
    Artifact(ArtifactRef),
    /// Linha de estado do sistema.
    System {
        /// Texto curto.
        text: String,
    },
    /// Raciocínio, apenas quando o adaptador expõe.
    Reasoning {
        /// Conteúdo colapsável.
        text: String,
        /// Se está expandido na visão atual.
        expanded: bool,
    },
}

impl Part {
    /// Palavra persistida na coluna `kind`.
    pub const fn kind_word(&self) -> &'static str {
        match self {
            Self::Text { .. } => "text",
            Self::Action(_) => "action",
            Self::Artifact(_) => "artifact",
            Self::System { .. } => "system",
            Self::Reasoning { .. } => "reasoning",
        }
    }
}

/// Uma mensagem completa da timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineMessage {
    /// Id durável.
    pub id: MessageId,
    /// Sequência monotônica por sessão.
    pub seq: u64,
    /// Turno ao qual pertence, quando aplicável.
    pub turn_id: Option<TurnId>,
    /// Autoria.
    pub origin: Origin,
    /// Id do autor (sheep ou humano), quando existe.
    pub author_id: Option<String>,
    /// Mensagem respondida.
    pub reply_to: Option<MessageId>,
    /// Momento de criação.
    pub created_at: Timestamp,
    /// Partes em ordem.
    pub parts: Vec<Part>,
}

impl TimelineMessage {
    /// Autor textual, sem cor.
    pub fn author_label(&self) -> String {
        self.origin.label(self.author_id.as_deref())
    }
    /// Texto concatenado das partes textuais.
    pub fn text(&self) -> String {
        self.parts
            .iter()
            .filter_map(|part| match part {
                Part::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Separador de turno mostrado entre mensagens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnSeparator {
    /// Turno iniciado.
    pub turn_id: TurnId,
    /// Número visível do turno.
    pub number: u32,
    /// Itens atrás deste turno.
    pub queued: u32,
}

/// Página de timeline; a UI nunca carrega a sessão inteira.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TimelinePage {
    /// Mensagens da página, em ordem crescente de `seq`.
    pub messages: Vec<TimelineMessage>,
    /// Há mais mensagens depois desta página.
    pub has_more: bool,
    /// Maior `seq` desta página, para paginar.
    pub last_seq: u64,
}

/// Uma party só é renderizada se tiver conteúdo útil.
pub fn renderable(part: &Part) -> bool {
    match part {
        Part::Text { text, .. } | Part::System { text } | Part::Reasoning { text, .. } => {
            !text.trim().is_empty()
        }
        Part::Action(_) | Part::Artifact(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulid::Ulid;

    fn message(origin: Origin, text: &str) -> TimelineMessage {
        TimelineMessage {
            id: MessageId::from_ulid(Ulid::new()),
            seq: 1,
            turn_id: None,
            origin,
            author_id: Some("mimosa".into()),
            reply_to: None,
            created_at: Timestamp::from_millis(1),
            parts: vec![Part::Text {
                text: text.into(),
                markdown: false,
            }],
        }
    }

    #[test]
    fn authorship_is_textual_even_without_color() {
        assert_eq!(message(Origin::Human, "hi").author_label(), "you");
        assert_eq!(message(Origin::System, "hi").author_label(), "system");
        assert_eq!(
            Origin::SheepToSheep {
                from: "mimosa".into(),
                to: "pudim".into()
            }
            .label(None),
            "mimosa → pudim"
        );
        assert!(
            !Origin::SheepToSheep {
                from: "a".into(),
                to: "b".into()
            }
            .is_human()
        );
    }

    #[test]
    fn duration_requires_start_and_end() {
        let mut card = ActionCard::new("exec", "cargo test", ActionStatus::Ok);
        assert_eq!(card.duration_ms(), None);
        card.started_at = Some(Timestamp::from_millis(1_000));
        assert_eq!(card.duration_ms(), None);
        card.ended_at = Some(Timestamp::from_millis(13_400));
        assert_eq!(card.duration_ms(), Some(12_400));
        assert!(card.headline().contains("12.4s"));
        assert!(card.headline().starts_with("cargo test  ok"));
    }

    #[test]
    fn unknown_is_not_success() {
        assert_eq!(ActionStatus::Unknown.word(), "unknown");
        assert!(!ActionStatus::Unknown.word().contains("ok"));
    }

    #[test]
    fn excerpt_marks_truncation() {
        let mut card = ActionCard::new("exec", "x", ActionStatus::Failed);
        card.output = Some(
            (0..5)
                .map(|n| format!("line {n}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        let excerpt = card.output_excerpt(2);
        assert_eq!(excerpt.len(), 3);
        assert_eq!(excerpt[0], "line 0");
        assert!(excerpt[2].contains("3 more lines"));
    }
}
