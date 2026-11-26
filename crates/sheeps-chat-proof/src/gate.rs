use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};
use sheeps_core::chat::{ActionCommand, ChatApprovalId, SessionId};

/// Proof that the exact command of one approval was fully rendered to the
/// human. The private constructor is reachable only from [`draw_gate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandEvidence {
    approval_id: ChatApprovalId,
    command: ActionCommand,
}

/// Non-forgeable capability created only after a complete render. It never
/// leaves the trusted boundary except consumed into `CommandEvidence`.
struct RenderCapability {
    approval_id: ChatApprovalId,
    command: ActionCommand,
}

impl CommandEvidence {
    fn from_capability(capability: RenderCapability) -> Self {
        Self {
            approval_id: capability.approval_id,
            command: capability.command,
        }
    }

    /// Whether this proof is about exactly this approval and command.
    pub fn matches(&self, approval: &sheeps_core::chat::ChatApproval) -> bool {
        self.approval_id == approval.id && self.command == approval.command
    }

    /// The exact command the human saw.
    pub fn command(&self) -> &ActionCommand {
        &self.command
    }
}

/// Visible gate: replaces the composer and carries no proof by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateView {
    pub id: ChatApprovalId,
    pub command: ActionCommand,
    pub risk: String,
    pub reason: Option<String>,
    pub expires_in: String,
    pub index: u32,
    pub total: u32,
}

fn gate_command_lines(gate: &GateView) -> Vec<String> {
    let mut lines = vec![
        format!("$ {}", gate.command.display()),
        format!(
            "{} · risk: {} · expires in {}",
            gate.command.cwd, gate.risk, gate.expires_in
        ),
    ];
    if let Some(reason) = &gate.reason {
        lines.push(format!("reason: {reason}"));
    }
    if !gate.command.paths.is_empty() {
        lines.push(format!("touches: {}", gate.command.paths.join(", ")));
    }
    if !gate.command.env_refs.is_empty() {
        lines.push(format!("env: {}", gate.command.env_refs.join(", ")));
    }
    lines
}

fn accent(plain: bool, color: Color) -> Style {
    if plain {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(color)
    }
}

fn muted(plain: bool) -> Style {
    if plain {
        Style::default().add_modifier(Modifier::DIM)
    } else {
        Style::default().fg(Color::DarkGray)
    }
}

fn gate_lines(session: SessionId, gate: &GateView, plain: bool) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = gate_command_lines(gate)
        .into_iter()
        .enumerate()
        .map(|(index, text)| {
            if index == 1 {
                Line::from(Span::styled(text, muted(plain)))
            } else {
                Line::from(text)
            }
        })
        .collect();
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "[a] approve once   [t] this turn   [f] this flock   [d] deny",
        accent(plain, Color::Yellow),
    )));
    lines.push(Line::from(Span::styled(
        format!("{session} · trusted local session, not a sandbox"),
        muted(plain),
    )));
    lines
}

/// Height required by the complete gate, including its border.
pub fn gate_height(gate: &GateView) -> u16 {
    (gate_command_lines(gate).len() as u16).saturating_add(5)
}

/// Renders the gate and returns evidence only after every command line was
/// drawn whole. This is the only production path that constructs evidence.
#[cfg(feature = "render")]
pub fn draw_gate(
    frame: &mut ratatui::Frame<'_>,
    area: ratatui::layout::Rect,
    session: SessionId,
    bot: &str,
    gate: &GateView,
    plain: bool,
) -> Option<CommandEvidence> {
    let title = format!(
        " gate {} · {} · {} · {} of {} ",
        gate.id, bot, gate.risk, gate.index, gate.total
    );
    let lines = gate_lines(session, gate, plain);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .title(title)
                .border_type(BorderType::Thick),
        ),
        area,
    );

    let inner_width = usize::from(area.width.saturating_sub(2));
    let inner_height = usize::from(area.height.saturating_sub(2));
    let command_lines = gate_command_lines(gate);
    let fits = command_lines.len() <= inner_height
        && command_lines.iter().all(|text| {
            !text.chars().any(char::is_control) && Line::from(text.as_str()).width() <= inner_width
        });
    fits.then(|| {
        CommandEvidence::from_capability(RenderCapability {
            approval_id: gate.id,
            command: gate.command.clone(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use sheeps_core::chat::{ActionKind, ChatApproval, RiskClass};
    use sheeps_core::time::Timestamp;
    use ulid::Ulid;

    fn gate() -> GateView {
        let mut command = ActionCommand::new(
            ActionKind::Exec,
            vec!["/usr/bin/cat".into(), "file".into()],
            "/repo",
            Vec::new(),
        )
        .unwrap();
        command.env_refs.push("DEPLOY_ENV".into());
        GateView {
            id: ChatApprovalId::from_ulid(Ulid::new()),
            command,
            risk: "execute".into(),
            reason: None,
            expires_in: "1m".into(),
            index: 1,
            total: 1,
        }
    }

    fn render(gate: &GateView) -> (Option<CommandEvidence>, String) {
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut evidence = None;
        terminal
            .draw(|frame| {
                evidence = draw_gate(
                    frame,
                    frame.area(),
                    SessionId::from_ulid(Ulid::new()),
                    "mimosa",
                    gate,
                    true,
                );
            })
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        (evidence, text)
    }

    #[test]
    fn constructor_is_private_and_evidence_requires_a_real_render() {
        let source = include_str!("gate.rs");
        assert!(source.contains("    fn from_capability("));
        assert!(!source.contains("\n    pub fn from_capability("));
        assert!(!source.contains("\n    pub fn shown_by_view"));
        assert!(!source.contains("\n    pub fn for_test"));

        let (evidence, text) = render(&gate());
        assert!(text.contains("env: DEPLOY_ENV"));
        assert!(evidence.is_some());
    }

    #[test]
    fn long_env_refs_leave_no_evidence() {
        let mut gate = gate();
        gate.command.env_refs = vec!["E".repeat(120)];
        let (evidence, _) = render(&gate);
        assert!(evidence.is_none());
    }

    #[test]
    fn changing_only_env_refs_invalidates_the_proof() {
        let gate = gate();
        let (evidence, _) = render(&gate);
        let evidence = evidence.unwrap();
        let mut changed = gate.command.clone();
        changed.env_refs.push("OTHER_ENV".into());
        let approval = ChatApproval::request(
            gate.id,
            SessionId::from_ulid(Ulid::new()),
            None,
            changed,
            RiskClass::Execute,
            None,
            "policy-1",
            Timestamp::from_millis(1),
            60_000,
        )
        .unwrap();
        assert!(!evidence.matches(&approval));
    }
}
