//! Typed timeline: mandatory authorship, typed parts and action cards.
//!
//! Nothing here infers success from silence, bytes or an exit code. `unknown`
//! is a first-class state with its own word and style.

use serde::{Deserialize, Serialize};

use crate::time::Timestamp;

/// Who wrote the message. Confusing this is a product bug.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "origin", content = "data")]
pub enum Origin {
    /// The local human.
    Human,
    /// A sheep of the flock.
    Sheep,
    /// Sheeps itself.
    System,
    /// One sheep talking to another; never counts as human speech.
    SheepToSheep {
        /// Sender sheep.
        from: String,
        /// Receiver sheep.
        to: String,
    },
}

impl Origin {
    /// Textual author label, never relying on color.
    pub fn label(&self, author_id: Option<&str>) -> String {
        match self {
            Self::Human => "you".to_owned(),
            Self::Sheep => author_id.unwrap_or("sheep").to_owned(),
            Self::System => "system".to_owned(),
            Self::SheepToSheep { from, to } => format!("{from} → {to}"),
        }
    }

    /// A sheep never answers a gate nor approves anything.
    pub const fn is_human(&self) -> bool {
        matches!(self, Self::Human)
    }

    /// Canonical word stored in the `origin` column.
    pub const fn word(&self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Sheep => "sheep",
            Self::System => "system",
            Self::SheepToSheep { .. } => "sheep_to_sheep",
        }
    }
}

/// State of an action card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionStatus {
    /// Still running.
    Running,
    /// Finished with success declared by the adapter.
    Ok,
    /// Finished with declared failure.
    Failed,
    /// Cancelled.
    Cancelled,
    /// The adapter cannot confirm the result.
    Unknown,
}

impl ActionStatus {
    /// Canonical stored word; also the serde representation.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Ok => "ok",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Unknown => "unknown",
        }
    }

    /// Parses the canonical stored word.
    pub fn from_word(raw: &str) -> Option<Self> {
        match raw {
            "running" => Some(Self::Running),
            "ok" => Some(Self::Ok),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }

    /// Whether the action finished.
    pub const fn is_terminal(self) -> bool {
        !matches!(self, Self::Running)
    }
}

/// Action card: command, directory, status, duration and truncated output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionCard {
    /// Family declared by the adapter (`exec`, `push`, ...).
    pub kind: String,
    /// Exact command as requested.
    pub command: String,
    /// Working directory, when declared.
    pub cwd: Option<String>,
    /// Current status.
    pub status: ActionStatus,
    /// Observed start.
    pub started_at: Option<Timestamp>,
    /// Observed end.
    pub ended_at: Option<Timestamp>,
    /// Exit code, when the adapter reported it.
    pub exit_code: Option<i32>,
    /// Captured output, already truncated by the adapter.
    pub output: Option<String>,
    /// How many lines were omitted from the capture.
    pub omitted_lines: u32,
}

impl ActionCard {
    /// Creates a minimal card.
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

    /// Duration only exists when both ends were observed.
    pub fn duration_ms(&self) -> Option<u64> {
        let (Some(start), Some(end)) = (self.started_at, self.ended_at) else {
            return None;
        };
        end.duration_since(start)
    }

    /// First line of the card: what ran and how it ended.
    pub fn headline(&self) -> String {
        let mut line = format!("{}  {}", self.command, self.status.word());
        if let Some(duration) = self.duration_ms() {
            line.push_str(&format!(" · {:.1}s", duration as f64 / 1000.0));
        }
        line
    }

    /// Output excerpt, at most `lines` lines, with a truncation notice.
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

/// Reviewable artifact reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactRef {
    /// `diff_turn`, `diff_working`, `diff_branch`, `log`, `checks`, `export`.
    #[serde(rename = "artifact_kind")]
    pub kind: String,
    /// Short label shown in the chip.
    pub label: String,
    /// Relative path, when it exists.
    pub path: Option<String>,
}

/// Part of a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Part {
    /// Text, optionally markdown.
    Text {
        /// Content.
        text: String,
        /// Whether the adapter declares markdown.
        markdown: bool,
    },
    /// Action card.
    Action(ActionCard),
    /// Artifact chip.
    Artifact(ArtifactRef),
    /// System state line.
    System {
        /// Short text.
        text: String,
    },
    /// Reasoning, only when the adapter exposes it.
    Reasoning {
        /// Collapsible content.
        text: String,
        /// Whether it is expanded in the current view.
        expanded: bool,
    },
}

impl Part {
    /// Canonical word stored in the `kind` column.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorship_is_textual_even_without_color() {
        assert_eq!(Origin::Human.label(Some("luis")), "you");
        assert_eq!(Origin::System.label(None), "system");
        assert_eq!(Origin::Sheep.label(Some("mimosa")), "mimosa");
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

    #[test]
    fn artifact_part_serde_round_trip() {
        let part = Part::Artifact(ArtifactRef {
            kind: "diff_turn".into(),
            label: "Turn diff".into(),
            path: Some("diffs/turn-1.patch".into()),
        });
        let json = serde_json::to_string(&part).expect("serialize Part::Artifact");
        let value: serde_json::Value = serde_json::from_str(&json).expect("parse JSON value");
        assert_eq!(value["kind"], "artifact");
        assert_eq!(value["artifact_kind"], "diff_turn");
        let decoded: Part = serde_json::from_str(&json).expect("deserialize Part::Artifact");
        assert_eq!(decoded, part);
    }
}
