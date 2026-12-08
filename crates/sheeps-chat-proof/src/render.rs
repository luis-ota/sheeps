//! Ratatui rendering boundary — the only producer of `RenderCapability`.
//!
//! Everything in this module is behind the `render` feature, so the evidence
//! types stay usable without a UI dependency. `render_gate` draws the complete
//! gate and returns a capability only when every covered line fits on screen.
//! `RenderCapability` has private fields and no public constructor, so it
//! cannot be forged; consuming it is the sole path to `CommandEvidence`.
//!
//! This is not a sandbox boundary: any code in the same process can call this
//! function. What makes the proof meaningful is that only the `sheeps` binary's
//! in-process TUI render path is allowed to turn a capability into evidence and
//! mark the gate displayed in the store. Code drawing into a `TestBackend`
//! outside that path produces a capability whose nonce the store will refuse.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};
use sheeps_core::chat::SessionId;

use crate::gate::{GateView, RenderCapability, gate_command_lines};
use crate::policy::{PolicyRenderCapability, PolicyReview, policy_review_lines};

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

/// Draws the gate from exactly the lines the fit check uses and returns the
/// render capability only when all of them were drawn whole. The capability
/// carries the nonce of the displayed gate, minted by the coordinator.
pub fn render_gate(
    frame: &mut ratatui::Frame<'_>,
    area: ratatui::layout::Rect,
    session: SessionId,
    bot: &str,
    gate: &GateView,
    plain: bool,
) -> Option<RenderCapability> {
    let title = format!(
        " gate {} · {} · {} · {} of {} ",
        gate.id, bot, gate.risk, gate.index, gate.total
    );
    // The same exact lines are drawn and checked: argv, cwd, kind, risk,
    // expiry, reason, paths and env refs. Nothing covered is drawn elsewhere.
    let command_lines = gate_command_lines(gate);
    let mut lines: Vec<Line<'static>> = command_lines
        .iter()
        .enumerate()
        .map(|(index, text)| {
            if index == 1 {
                Line::from(Span::raw(text.clone()))
            } else {
                Line::from(text.clone())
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
    let total_lines = lines.len();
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
    let fits = total_lines <= inner_height
        && command_lines.iter().all(|text| {
            !text.chars().any(|c| c.is_control())
                && Line::from(text.as_str()).width() <= inner_width
        });
    fits.then(|| RenderCapability {
        approval_id: gate.id,
        command: gate.command.clone(),
        nonce: gate.nonce.clone(),
    })
}

/// Draws every policy field covered by the review and issues a sealed proof
/// only if no line was clipped. The caller must additionally mark the proof in
/// its trusted TUI/store path before accepting confirmation.
pub fn render_policy_review(
    frame: &mut ratatui::Frame<'_>,
    area: ratatui::layout::Rect,
    review: &PolicyReview,
    _plain: bool,
) -> Option<PolicyRenderCapability> {
    let lines = policy_review_lines(review);
    let title = " action policy review · human confirmation required ";
    let rendered = lines
        .iter()
        .map(|line| Line::from(line.as_str()))
        .collect::<Vec<_>>();
    frame.render_widget(
        Paragraph::new(rendered).block(
            Block::bordered()
                .title(title)
                .border_type(BorderType::Thick),
        ),
        area,
    );
    let inner_width = usize::from(area.width.saturating_sub(2));
    let inner_height = usize::from(area.height.saturating_sub(2));
    let fits = lines.len() <= inner_height
        && lines.iter().all(|line| {
            !line.chars().any(|character| character.is_control())
                && Line::from(line.as_str()).width() <= inner_width
        });
    fits.then(|| PolicyRenderCapability {
        fingerprint: review.fingerprint.clone(),
        nonce: review.nonce.clone(),
    })
}

#[cfg(all(test, feature = "render"))]
mod tests {
    use super::*;
    use crate::gate::CommandEvidence;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use sheeps_core::chat::{ActionCommand, ActionKind, ChatApprovalId, RiskClass};
    use sheeps_core::time::Timestamp;
    use ulid::Ulid;

    fn policy_review() -> PolicyReview {
        PolicyReview {
            workspace_id: "flock_test".into(),
            sheep_id: "mimosa".into(),
            version: "v7".into(),
            fingerprint: "hash_policy".into(),
            rules: vec!["exec [\"/usr/bin/ls\", \"-a\"]".into()],
            nonce: "nonce_policy".into(),
        }
    }

    fn gate(nonce: &str) -> GateView {
        let mut command = ActionCommand::new(
            ActionKind::Exec,
            vec!["/usr/bin/cat".into(), "file".into()],
            "/repo",
            vec!["file:inside/a".into()],
        )
        .unwrap();
        command.env_refs.push("DEPLOY_ENV".into());
        GateView {
            id: ChatApprovalId::from_ulid(Ulid::new()),
            command,
            risk: RiskClass::Execute.word().to_owned(),
            reason: Some("because".into()),
            expires_in: "1m".into(),
            index: 1,
            total: 1,
            nonce: nonce.to_owned(),
        }
    }

    fn render(gate: &GateView) -> (Option<CommandEvidence>, String) {
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut evidence = None;
        terminal
            .draw(|frame| {
                // The binary TUI is the only place that converts a capability
                // into evidence; this test mimics that in-process conversion.
                evidence = render_gate(
                    frame,
                    frame.area(),
                    SessionId::from_ulid(Ulid::new()),
                    "mimosa",
                    gate,
                    true,
                )
                .map(RenderCapability::into_evidence);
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
    fn exact_render_covers_all_fields_and_requires_a_real_draw() {
        let source = include_str!("render.rs");
        assert!(source.contains("fn render_gate("));
        // The render capability is created only here, from a drawn frame.
        assert!(source.contains("fits.then(|| RenderCapability {"));

        let (evidence, text) = render(&gate("shown_test"));
        assert!(text.contains("env: DEPLOY_ENV"));
        assert!(text.contains("touches: file:inside/a"));
        assert!(text.contains("kind: exec"));
        assert!(evidence.is_some());
        assert_eq!(evidence.unwrap().nonce(), "shown_test");
    }

    #[test]
    fn a_test_backend_draw_cannot_forge_a_store_accepted_proof() {
        // Drawing outside the binary TUI path can still produce an evidence
        // value, but its nonce is not recorded by the store. The store refuses
        // it unless the nonce belongs to a pending gate marked displayed.
        let (evidence, _) = render(&gate("forged_nonce"));
        let evidence = evidence.expect("a TestBackend draw can build a capability");
        assert_eq!(evidence.nonce(), "forged_nonce");
        // The store-side refusal is proven in sheeps-store/tests/chat.rs.
    }

    #[test]
    fn long_covered_lines_leave_no_evidence() {
        for mutate in [
            |g: &mut GateView| g.command.argv = vec!["x".repeat(120)],
            |g: &mut GateView| g.command.paths = vec![format!("file:{}", "p".repeat(120))],
            |g: &mut GateView| g.command.env_refs = vec!["E".repeat(120)],
            |g: &mut GateView| g.command.cwd = "/".repeat(60),
        ] {
            let mut gate = gate("shown_test");
            mutate(&mut gate);
            let (evidence, _) = render(&gate);
            assert!(
                evidence.is_none(),
                "a covered line that does not fit must leave no evidence"
            );
        }
    }

    #[test]
    fn complete_policy_review_render_is_the_only_capability_source() {
        let review = policy_review();
        let backend = TestBackend::new(120, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut evidence = None;
        terminal
            .draw(|frame| {
                evidence = render_policy_review(frame, frame.area(), &review, true)
                    .map(PolicyRenderCapability::into_evidence);
            })
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("Fingerprint: hash_policy"));
        assert!(text.contains("/usr/bin/ls"));
        assert!(text.contains("Nonce: nonce_policy"));
        let evidence = evidence.expect("complete trusted render issues policy evidence");
        assert_eq!(evidence.fingerprint(), "hash_policy");
        assert_eq!(evidence.nonce(), "nonce_policy");
    }

    #[test]
    fn clipped_policy_review_issues_no_capability() {
        let review = policy_review();
        let backend = TestBackend::new(30, 4);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut evidence = None;
        terminal
            .draw(|frame| {
                evidence = render_policy_review(frame, frame.area(), &review, true);
            })
            .unwrap();
        assert!(evidence.is_none());
    }

    #[test]
    fn changing_a_covered_field_invalidates_the_proof() {
        let gate = gate("shown_test");
        let (evidence, _) = render(&gate);
        let evidence = evidence.unwrap();
        let mut changed = gate.command.clone();
        changed.env_refs.push("OTHER_ENV".into());
        let approval = sheeps_core::chat::ChatApproval::request(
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

    #[test]
    fn clipped_footer_lines_issue_no_capability() {
        let gate = gate("footer_clip_test");
        let command_len = gate_command_lines(&gate).len();
        let draw_at_height = |height: u16| -> (Option<CommandEvidence>, String) {
            let backend = TestBackend::new(80, height);
            let mut terminal = Terminal::new(backend).unwrap();
            let mut evidence = None;
            terminal
                .draw(|frame| {
                    evidence = render_gate(
                        frame,
                        frame.area(),
                        SessionId::from_ulid(Ulid::new()),
                        "mimosa",
                        &gate,
                        true,
                    )
                    .map(RenderCapability::into_evidence);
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
        };

        // Inner height fits all command lines, but clips the 3 footer lines.
        let clipped_height = u16::try_from(command_len + 2).unwrap();
        let (clipped_evidence, _) = draw_at_height(clipped_height);
        assert!(
            clipped_evidence.is_none(),
            "clipped footer lines must prevent issuing RenderCapability"
        );

        // Inner height fits both command lines and the 3 footer lines.
        let full_height = u16::try_from(command_len + 5).unwrap();
        let (full_evidence, full_text) = draw_at_height(full_height);
        assert!(full_evidence.is_some());
        assert!(full_text.contains("trusted local session, not a sandbox"));
    }
}
