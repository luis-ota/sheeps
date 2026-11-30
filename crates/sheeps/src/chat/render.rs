//! Chat rendering in ratatui. It only reads the view model.

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};

use super::keys::Mode;
use super::view::{ActiveView, ChatSnapshot, PaletteEntry, PartStyle, SessionSummary};
use crate::text_editor::{DEFAULT_MAX_VISIBLE_ROWS, TextEditor, VisualLine};

/// Ephemeral UI state that does not belong to the domain.
pub struct UiState {
    pub composer: TextEditor,
    pub mode: Mode,
    pub sidebar: bool,
    pub scroll_from_bottom: usize,
    pub palette_query: String,
    pub palette_selected: usize,
    pub notice: Option<String>,
    pub plain: bool,
    pub diag: String,
}

/// Screen regions computed during the most recent chat frame for mouse hit-testing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ChatLayout {
    pub timeline_area: Rect,
    pub composer_box_area: Rect,
    pub composer_text_area: Rect,
    pub wrap_width: usize,
    pub composer_visible_rows: usize,
}

fn base(plain: bool) -> Style {
    if plain {
        Style::default()
    } else {
        Style::default().fg(Color::Reset)
    }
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

fn state_style(state: &str, plain: bool) -> Style {
    if plain {
        return Style::default();
    }
    match state {
        "ready" => Style::default().fg(Color::Green),
        "working" => Style::default().fg(Color::Cyan),
        "gate" => Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD),
        "queued" => Style::default().fg(Color::Blue),
        "paused" => Style::default().fg(Color::Magenta),
        "disconnected" => Style::default().fg(Color::Red),
        "unknown" => Style::default().fg(Color::Yellow),
        "archived" => Style::default().fg(Color::DarkGray),
        _ => Style::default(),
    }
}

fn part_style(style: PartStyle, plain: bool) -> Style {
    if plain {
        return Style::default();
    }
    match style {
        PartStyle::Text => Style::default(),
        PartStyle::System => Style::default().fg(Color::DarkGray),
        PartStyle::ActionOk => Style::default().fg(Color::Green),
        PartStyle::ActionFailed => Style::default().fg(Color::Red),
        PartStyle::ActionUnknown => Style::default().fg(Color::Yellow),
        PartStyle::ActionRunning => Style::default().fg(Color::Cyan),
        PartStyle::Artifact => Style::default().fg(Color::Blue),
    }
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut used = 0;
    for character in text.chars() {
        if character == '\n' {
            lines.push(std::mem::take(&mut current));
            used = 0;
            continue;
        }
        if used == width {
            lines.push(std::mem::take(&mut current));
            used = 0;
        }
        current.push(character);
        used += 1;
    }
    lines.push(current);
    lines
}

fn session_row(session: &SessionSummary, plain: bool) -> Line<'static> {
    let marker = if session.active { "▸" } else { " " };
    let mut text = format!("{marker} {:<10} {}", session.bot, session.state.word());
    if session.gate_count > 0 {
        text.push_str(&format!(" · gate {}", session.gate_count));
    }
    if session.queue_depth > 0 {
        text.push_str(&format!(" · q{}", session.queue_depth));
    }
    Line::from(Span::styled(text, state_style(session.state.word(), plain)))
}

fn accent_bar(plain: bool) -> &'static str {
    if plain { "|" } else { "┃" }
}

fn composer_surface(plain: bool) -> Style {
    if plain {
        Style::default()
    } else {
        Style::default().bg(Color::Indexed(236)).fg(Color::White)
    }
}

fn composer_selection_style(plain: bool) -> Style {
    if plain {
        Style::default().add_modifier(Modifier::REVERSED)
    } else {
        Style::default().bg(Color::Cyan).fg(Color::Black)
    }
}

fn render_composer_line(
    line: &VisualLine,
    selection: Option<(usize, usize)>,
    surface: Style,
    sel_style: Style,
    bar: &'static str,
    bar_style: Style,
) -> Line<'static> {
    let mut spans = vec![Span::styled(format!("{bar} "), bar_style)];
    let Some((sel_start, sel_end)) = selection else {
        spans.push(Span::styled(line.text.clone(), surface));
        return Line::from(spans);
    };
    let overlap_start = sel_start.max(line.start);
    let overlap_end = sel_end.min(line.end);
    if overlap_start >= overlap_end {
        spans.push(Span::styled(line.text.clone(), surface));
        return Line::from(spans);
    }

    let chars: Vec<char> = line.text.chars().collect();
    let rel_start = overlap_start - line.start;
    let rel_end = (overlap_end - line.start).min(chars.len());
    if rel_start > 0 {
        let before: String = chars[..rel_start].iter().collect();
        spans.push(Span::styled(before, surface));
    }
    if rel_start < rel_end {
        let selected: String = chars[rel_start..rel_end].iter().collect();
        spans.push(Span::styled(selected, sel_style));
    }
    if rel_end < chars.len() {
        let after: String = chars[rel_end..].iter().collect();
        spans.push(Span::styled(after, surface));
    }
    Line::from(spans)
}

fn timeline_lines(active: &ActiveView, plain: bool, width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let bar = accent_bar(plain);
    let content_width = width.saturating_sub(2).max(1);
    for message in &active.timeline {
        if message.is_human {
            let bar_style = accent(plain, Color::Cyan);
            lines.push(Line::from(vec![
                Span::styled(format!("{bar} "), bar_style),
                Span::styled(
                    message.author.to_lowercase(),
                    bar_style.add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!(" · {}", message.time), muted(plain)),
            ]));
            for part in &message.parts {
                for line in &part.lines {
                    for wrapped in wrap(line, content_width) {
                        lines.push(Line::from(vec![
                            Span::styled(format!("{bar} "), bar_style),
                            Span::styled(wrapped, part_style(part.style, plain)),
                        ]));
                    }
                }
            }
        } else {
            let author_style = accent(plain, Color::Green).add_modifier(Modifier::BOLD);
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(message.author.to_lowercase(), author_style),
                Span::styled(format!(" · {}", message.time), muted(plain)),
            ]));
            for part in &message.parts {
                for line in &part.lines {
                    for wrapped in wrap(line, content_width) {
                        lines.push(Line::from(Span::styled(
                            format!("  {wrapped}"),
                            part_style(part.style, plain),
                        )));
                    }
                }
            }
        }
        lines.push(Line::from(""));
    }
    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            "no messages yet; type below",
            muted(plain),
        )));
    }
    lines
}

fn header_line(active: &ActiveView, plain: bool, compact: bool) -> Line<'static> {
    let mut text = format!("{} · {}", active.bot, active.role);
    if !compact {
        text.push_str(&format!(
            "        gate {} · queue {} · {}",
            active.gate_count,
            active.queue_depth,
            active.turn_elapsed.display()
        ));
        text.push_str(&format!(" · tokens {}", active.tokens.display()));
        text.push_str(&format!(" · cost {}", active.cost.display()));
    }
    Line::from(Span::styled(text, accent(plain, Color::White)))
}

fn overlay_rect(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    }
}

fn filtered_palette(entries: &[PaletteEntry], query: &str) -> Vec<PaletteEntry> {
    let needle = query.trim().to_ascii_lowercase();
    entries
        .iter()
        .filter(|entry| {
            needle.is_empty()
                || entry.title.to_ascii_lowercase().contains(&needle)
                || entry.id.contains(needle.as_str())
        })
        .cloned()
        .collect()
}

fn draw_palette(frame: &mut Frame, area: Rect, ui: &UiState, entries: &[PaletteEntry]) {
    let rect = overlay_rect(area, area.width.saturating_sub(2).min(72), 16);
    frame.render_widget(Clear, rect);
    let filtered = filtered_palette(entries, &ui.palette_query);
    let mut lines = Vec::new();
    lines.push(Line::from(format!("> {}", ui.palette_query)));
    for (index, entry) in filtered.iter().enumerate().take(12) {
        let marker = if index == ui.palette_selected {
            "▸"
        } else {
            " "
        };
        let suffix = if entry.enabled {
            entry.shortcut.to_owned()
        } else {
            format!("{}  ({})", entry.shortcut, entry.reason)
        };
        let style = if entry.enabled {
            Style::default()
        } else {
            muted(ui.plain)
        };
        let style = if index == ui.palette_selected {
            style.add_modifier(Modifier::REVERSED)
        } else {
            style
        };
        lines.push(Line::from(Span::styled(
            format!("{marker} {:<26} {suffix}", entry.title),
            style,
        )));
    }
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .title(" palette ")
                .border_type(BorderType::Plain),
        ),
        rect,
    );
}

fn draw_help(frame: &mut Frame, area: Rect, plain: bool) {
    let rect = overlay_rect(area, area.width.saturating_sub(2).min(70), 16);
    frame.render_widget(Clear, rect);
    let lines = vec![
        Line::from("enter send · ctrl+enter queue · shift+enter newline"),
        Line::from("ctrl+a select all · ctrl+v paste · ctrl+c clear / quit"),
        Line::from("esc esc cancel turn · ctrl+p palette · ctrl+b sidebar"),
        Line::from("a approve once · t this turn · f this flock · d deny"),
        Line::from("y copy last reply · drag selects & copies · ctrl+q quit"),
        Line::from(""),
        Line::from(Span::styled(
            "gate decisions require the exact command to be visible",
            muted(plain),
        )),
        Line::from(Span::styled(
            "enter alone never approves; unknown is a visible outcome",
            muted(plain),
        )),
    ];
    frame.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(" help ")),
        rect,
    );
}

fn draw_queue(frame: &mut Frame, area: Rect, active: &ActiveView, plain: bool) {
    let rect = overlay_rect(area, area.width.saturating_sub(2).min(80), 16);
    frame.render_widget(Clear, rect);
    let mut lines = Vec::new();
    if active.queue.is_empty() {
        lines.push(Line::from(Span::styled("queue is empty", muted(plain))));
    }
    for row in &active.queue {
        let retry = row
            .retry_of
            .map(|seq| format!(" · resend of #{seq}"))
            .unwrap_or_default();
        lines.push(Line::from(Span::styled(
            format!(
                "#{:<4} {:<10} {:<6} {}{}",
                row.seq,
                row.state.label(),
                row.age,
                row.preview,
                retry
            ),
            state_style(row.state.label(), plain),
        )));
    }
    frame.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(" queue · esc closes ")),
        rect,
    );
}

fn draw_diag(frame: &mut Frame, area: Rect, ui: &UiState) {
    let rect = overlay_rect(area, area.width.saturating_sub(2).min(88), 18);
    frame.render_widget(Clear, rect);
    let lines: Vec<Line> = ui
        .diag
        .lines()
        .map(|line| Line::from(line.to_owned()))
        .collect();
    frame.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(" diagnostics · esc closes ")),
        rect,
    );
}

/// Draws the chat and returns the proof of the gate whose complete command was
/// visible on screen.
pub fn draw(
    snapshot: &ChatSnapshot,
    ui: &UiState,
    frame: &mut Frame,
) -> Option<sheeps_chat_proof::CommandEvidence> {
    draw_with_layout(snapshot, ui, frame).0
}

/// Draws the chat and returns both the gate proof (if fully visible) and the
/// screen layout used for mouse hit-testing.
pub fn draw_with_layout(
    snapshot: &ChatSnapshot,
    ui: &UiState,
    frame: &mut Frame,
) -> (Option<sheeps_chat_proof::CommandEvidence>, ChatLayout) {
    let area = frame.area();
    frame.render_widget(Block::default().style(base(ui.plain)), area);
    let wide = ui.sidebar && area.width >= 100;
    let (sidebar_area, main_area, strip_area) = if wide {
        let chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length((area.width / 3).clamp(18, 28)),
                Constraint::Min(40),
            ])
            .split(area);
        (Some(chunks[0]), chunks[1], None)
    } else if ui.sidebar {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(10)])
            .split(area);
        (None, chunks[1], Some(chunks[0]))
    } else {
        (None, area, None)
    };

    if let Some(sidebar_area) = sidebar_area {
        let rows: Vec<Line> = snapshot
            .sessions
            .iter()
            .map(|session| session_row(session, ui.plain))
            .collect();
        frame.render_widget(
            Paragraph::new(rows).block(Block::bordered().title(" flock ")),
            sidebar_area,
        );
    }
    if let Some(strip_area) = strip_area {
        let text = snapshot
            .sessions
            .iter()
            .map(|session| {
                format!(
                    "{}{} {}",
                    if session.active { "▸ " } else { "" },
                    session.bot,
                    session.state.word()
                )
            })
            .collect::<Vec<_>>()
            .join(" · ");
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(text, muted(ui.plain)))),
            strip_area,
        );
    }

    let compact = main_area.width < 100;
    let gate_height = snapshot
        .active
        .gate
        .as_ref()
        .map_or(0, sheeps_chat_proof::gate_height);
    let composer_wrap_width = main_area.width.saturating_sub(3).max(1) as usize;
    let composer_visible_rows = ui
        .composer
        .desired_height(composer_wrap_width, DEFAULT_MAX_VISIBLE_ROWS);
    let composer_height = if gate_height > 0 {
        8
    } else if snapshot.active.auto_continue_prompt.is_some() {
        4
    } else {
        (composer_visible_rows as u16 + 2).max(3)
    };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(gate_height.max(composer_height)),
            Constraint::Length(1),
        ])
        .split(main_area);
    let header_area = chunks[0];
    let timeline_area = chunks[1];
    let input_area = chunks[2];
    let hint_area = chunks[3];

    let mut layout = ChatLayout {
        timeline_area,
        composer_box_area: Rect::default(),
        composer_text_area: Rect::default(),
        wrap_width: composer_wrap_width,
        composer_visible_rows,
    };

    frame.render_widget(
        Paragraph::new(header_line(&snapshot.active, ui.plain, compact)),
        header_area,
    );

    let width = timeline_area.width.saturating_sub(2) as usize;
    let lines = timeline_lines(&snapshot.active, ui.plain, width);
    let viewport = timeline_area.height.saturating_sub(2) as usize;
    let max_scroll = lines.len().saturating_sub(viewport);
    let scroll = ui.scroll_from_bottom.min(max_scroll);
    let offset = max_scroll.saturating_sub(scroll);
    let visible: Vec<Line> = lines
        .into_iter()
        .skip(offset)
        .take(viewport.max(1))
        .collect();
    frame.render_widget(
        Paragraph::new(visible).block(Block::bordered().title(" timeline ")),
        timeline_area,
    );

    let mut visible_gate = None;
    if let Some(gate) = &snapshot.active.gate {
        let rendered = sheeps_chat_proof::render_gate(
            frame,
            input_area,
            snapshot.active.id,
            &snapshot.active.bot,
            gate,
            ui.plain,
        );
        visible_gate = if ui.mode == Mode::Gate {
            rendered.map(|capability| capability.into_evidence())
        } else {
            None
        };
        if let Some(notice) = &ui.notice {
            let notice_area = Rect {
                x: hint_area.x,
                y: hint_area.y,
                width: hint_area.width,
                height: 1,
            };
            frame.render_widget(Paragraph::new(notice.clone()), notice_area);
        }
    } else if let Some(prompt) = &snapshot.active.auto_continue_prompt {
        let inner_width = input_area.width.saturating_sub(2) as usize;
        let prompt_lines: Vec<Line> = wrap(&prompt.prompt_line(), inner_width)
            .into_iter()
            .map(|line| Line::from(Span::styled(line, accent(ui.plain, Color::Yellow))))
            .collect();
        frame.render_widget(
            Paragraph::new(prompt_lines).block(Block::bordered().title(" limit ")),
            input_area,
        );
    } else {
        let surface = composer_surface(ui.plain);
        let sel_style = composer_selection_style(ui.plain);
        let bar = accent_bar(ui.plain);
        let bar_bg = if ui.plain {
            Style::default()
        } else {
            Style::default().bg(Color::Indexed(236))
        };
        let bar_style = accent(ui.plain, Color::Cyan).patch(bar_bg);
        let muted_on_surface = muted(ui.plain).patch(bar_bg);

        let inner_rows = input_area.height.saturating_sub(2).max(1) as usize;
        let wrap_width = input_area.width.saturating_sub(3).max(1) as usize;
        let visual_lines = ui.composer.visual_lines(wrap_width);
        let total_lines = visual_lines.len();
        let max_scroll = total_lines.saturating_sub(inner_rows);
        let scroll = ui.composer.scroll_offset().min(max_scroll);
        let selection = ui.composer.selected_range();

        let header_label = if total_lines > inner_rows {
            let first = scroll + 1;
            let last = (scroll + inner_rows).min(total_lines);
            format!("compose · {first}-{last}/{total_lines}")
        } else {
            "compose".to_owned()
        };

        let mut rendered_lines = Vec::with_capacity(input_area.height as usize);
        rendered_lines.push(Line::from(vec![
            Span::styled(format!("{bar} "), bar_style),
            Span::styled(header_label, muted_on_surface),
        ]));

        for row_idx in 0..inner_rows {
            if ui.composer.is_empty() && row_idx == 0 {
                rendered_lines.push(Line::from(vec![
                    Span::styled(format!("{bar} "), bar_style),
                    Span::styled("type a message...", muted_on_surface),
                ]));
            } else if let Some(vline) = visual_lines.get(scroll + row_idx) {
                rendered_lines.push(render_composer_line(
                    vline, selection, surface, sel_style, bar, bar_style,
                ));
            } else {
                rendered_lines.push(Line::from(Span::styled(format!("{bar} "), bar_style)));
            }
        }

        if input_area.height >= 3 {
            let footer_text = if total_lines > inner_rows {
                "scroll wheel · shift+enter newline"
            } else {
                ""
            };
            rendered_lines.push(Line::from(vec![
                Span::styled(format!("{bar} "), bar_style),
                Span::styled(footer_text, muted_on_surface),
            ]));
        }

        frame.render_widget(Block::default().style(surface), input_area);
        frame.render_widget(Paragraph::new(rendered_lines).style(surface), input_area);

        let composer_text_area = Rect {
            x: input_area.x.saturating_add(2),
            y: input_area.y.saturating_add(1),
            width: wrap_width as u16,
            height: inner_rows as u16,
        };
        layout.composer_box_area = input_area;
        layout.composer_text_area = composer_text_area;
        layout.wrap_width = wrap_width;
        layout.composer_visible_rows = inner_rows;

        if ui.mode == Mode::Composer {
            let (cursor_row, cursor_col) = ui.composer.cursor_visual_pos(wrap_width);
            if cursor_row >= scroll && cursor_row < scroll + inner_rows {
                let cursor_x = composer_text_area
                    .x
                    .saturating_add(cursor_col as u16)
                    .min(input_area.right().saturating_sub(1));
                let cursor_y = composer_text_area
                    .y
                    .saturating_add((cursor_row - scroll) as u16)
                    .min(input_area.bottom().saturating_sub(1));
                frame.set_cursor_position(Position::new(cursor_x, cursor_y));
            }
        }
    }

    let hint = match ui.mode {
        Mode::Gate => "a approve once · t this turn · f this flock · d deny · esc focus",
        Mode::AutoContinuePrompt => "1 this time · 2 always · 3 / esc keep manual",
        Mode::Palette => "type to filter · enter run · esc close",
        Mode::Help | Mode::Queue | Mode::Diag | Mode::PolicyReview => "esc closes",
        Mode::Composer => {
            if ui.notice.is_some() {
                ""
            } else {
                "enter send · ctrl+enter queue · esc esc cancel · ctrl+p palette"
            }
        }
    };
    let hint_text = ui
        .notice
        .clone()
        .filter(|_| ui.mode == Mode::Composer)
        .unwrap_or_else(|| hint.to_owned());
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(hint_text, muted(ui.plain)))),
        hint_area,
    );

    match ui.mode {
        Mode::Palette => draw_palette(frame, area, ui, &snapshot.active.palette),
        Mode::Help => draw_help(frame, area, ui.plain),
        Mode::Queue => draw_queue(frame, area, &snapshot.active, ui.plain),
        Mode::Diag => draw_diag(frame, area, ui),
        Mode::Composer | Mode::Gate | Mode::AutoContinuePrompt | Mode::PolicyReview => {}
    }
    (visible_gate, layout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::view::{ActiveView, GateView, Metric, QueueRow, RenderMessage, RenderPart};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use sheeps_core::chat::{ActionCommand, ActionKind, ChatApprovalId};

    fn snapshot() -> ChatSnapshot {
        let active = ActiveView {
            id: sheeps_core::chat::SessionId::from_ulid(ulid::Ulid::new()),
            bot: "mimosa".into(),
            role: "implementer".into(),
            title: "fix retry".into(),
            state: sheeps_core::chat::SessionState::Ready,
            state_reason: None,
            gate_count: 0,
            queue_depth: 0,
            turn_elapsed: Metric::unreported("no turn running"),
            tokens: Metric::unreported("adapter does not report"),
            cost: Metric::unreported("adapter does not report"),
            adapter_id: "opencode".into(),
            unconfirmed_note: None,
            timeline: vec![RenderMessage {
                author: "you".into(),
                time: "14:02".into(),
                parts: vec![RenderPart {
                    style: PartStyle::Text,
                    lines: vec!["fix the retry in the client and run the tests".into()],
                }],
                is_human: true,
            }],
            gate: None,
            auto_continue_prompt: None,
            queue: Vec::new(),
            draft_body: String::new(),
            draft_cursor: 0,
            palette: crate::chat::view::palette_for(
                false,
                sheeps_core::chat::SessionState::Ready,
                false,
                false,
            ),
        };
        ChatSnapshot {
            flock_id: "local".into(),
            sessions: vec![SessionSummary {
                id: active.id,
                bot: active.bot.clone(),
                role: active.role.clone(),
                state: active.state,
                gate_count: 0,
                queue_depth: 0,
                active: true,
            }],
            active,
        }
    }

    fn test_command(argv: Vec<String>, cwd: &str, paths: Vec<String>) -> ActionCommand {
        ActionCommand::new(ActionKind::Exec, argv, cwd, paths).unwrap()
    }

    fn ui(mode: Mode) -> UiState {
        UiState {
            composer: TextEditor::new(),
            mode,
            sidebar: true,
            scroll_from_bottom: 0,
            palette_query: String::new(),
            palette_selected: 0,
            notice: None,
            plain: true,
            diag: String::new(),
        }
    }

    fn render_at(width: u16, height: u16, state: &UiState, snapshot: &ChatSnapshot) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                draw(snapshot, state, frame);
            })
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn draws_at_80x24_without_panic() {
        let text = render_at(80, 24, &ui(Mode::Composer), &snapshot());
        assert!(text.contains("mimosa"));
        assert!(text.contains("enter send"));
        assert!(text.contains("compose"));
    }

    #[test]
    fn gate_replaces_composer() {
        let mut snap = snapshot();
        snap.active.gate_count = 1;
        snap.active.state = sheeps_core::chat::SessionState::Gate;
        snap.active.gate = Some(GateView {
            id: ChatApprovalId::from_ulid(ulid::Ulid::new()),
            command: test_command(
                vec!["git".into(), "push".into(), "origin".into()],
                "/dev/sheeps",
                vec!["branch:fix/retry".into()],
            ),
            risk: "network".into(),
            reason: Some("tests passed".into()),
            expires_in: "8m".into(),
            index: 1,
            total: 1,
            nonce: "shown_test".into(),
        });
        let text = render_at(80, 24, &ui(Mode::Gate), &snap);
        assert!(text.contains(&format!("gate {}", snap.active.gate.as_ref().unwrap().id)));
        assert!(text.contains("approve once"));
        assert!(!text.contains("compose"));
    }

    #[test]
    fn gate_decision_requires_a_fully_visible_command() {
        let mut snap = snapshot();
        snap.active.gate = Some(GateView {
            id: ChatApprovalId::from_ulid(ulid::Ulid::new()),
            command: test_command(vec!["x".repeat(100)], "/repo", Vec::new()),
            risk: "execute".into(),
            reason: None,
            expires_in: "1m".into(),
            index: 1,
            total: 1,
            nonce: "shown_test".into(),
        });
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut visible = None;
        terminal
            .draw(|frame| visible = draw(&snap, &ui(Mode::Gate), frame))
            .unwrap();
        assert_eq!(visible, None);
        snap.active.gate.as_mut().unwrap().command =
            test_command(vec!["git".into(), "status".into()], "/repo", Vec::new());
        terminal
            .draw(|frame| visible = draw(&snap, &ui(Mode::Gate), frame))
            .unwrap();
        assert!(visible.is_some());
        terminal
            .draw(|frame| visible = draw(&snap, &ui(Mode::Help), frame))
            .unwrap();
        assert_eq!(visible, None);
    }

    #[test]
    fn gate_evidence_requires_the_cwd_and_paths_lines_to_fit() {
        let mut snap = snapshot();
        snap.active.gate = Some(GateView {
            id: ChatApprovalId::from_ulid(ulid::Ulid::new()),
            command: test_command(
                vec!["git".into(), "push".into()],
                "/repo",
                vec![format!("file:{}", "p".repeat(120))],
            ),
            risk: "execute".into(),
            reason: None,
            expires_in: "1m".into(),
            index: 1,
            total: 1,
            nonce: "shown_test".into(),
        });
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut visible = None;
        terminal
            .draw(|frame| visible = draw(&snap, &ui(Mode::Gate), frame))
            .unwrap();
        assert_eq!(
            visible, None,
            "a paths line that does not fit leaves the command unseen"
        );

        snap.active.gate.as_mut().unwrap().command =
            test_command(vec!["git".into(), "push".into()], "/repo", Vec::new());
        terminal
            .draw(|frame| visible = draw(&snap, &ui(Mode::Gate), frame))
            .unwrap();
        assert!(visible.is_some());
    }

    #[test]
    fn gate_shows_env_refs_and_requires_them_to_fit() {
        let mut snap = snapshot();
        let mut command = test_command(vec!["deploy".into()], "/repo", Vec::new());
        command.env_refs.push("DEPLOY_ENV".into());
        snap.active.gate = Some(GateView {
            id: ChatApprovalId::from_ulid(ulid::Ulid::new()),
            command,
            risk: "execute".into(),
            reason: None,
            expires_in: "1m".into(),
            index: 1,
            total: 1,
            nonce: "shown_test".into(),
        });
        let text = render_at(80, 24, &ui(Mode::Gate), &snap);
        assert!(text.contains("env: DEPLOY_ENV"));

        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut visible = None;
        terminal
            .draw(|frame| visible = draw(&snap, &ui(Mode::Gate), frame))
            .unwrap();
        assert!(visible.is_some());
        assert_eq!(
            visible.as_ref().unwrap().command().env_refs,
            vec!["DEPLOY_ENV".to_owned()]
        );

        snap.active.gate.as_mut().unwrap().command.env_refs = vec!["E".repeat(120)];
        terminal
            .draw(|frame| visible = draw(&snap, &ui(Mode::Gate), frame))
            .unwrap();
        assert_eq!(
            visible, None,
            "an env-ref line that does not fit leaves the command unseen"
        );
    }

    #[test]
    fn unknown_has_no_success_style() {
        assert_ne!(state_style("unknown", false), state_style("ready", false));
        assert_eq!(state_style("unknown", true), Style::default());
    }

    #[test]
    fn queue_overlay_fits_80x24() {
        let mut snap = snapshot();
        snap.active.queue.push(QueueRow {
            seq: 7,
            state: sheeps_core::chat::QueueState::Queued,
            age: "2m".into(),
            preview: "run the tests again".into(),
            retry_of: None,
        });
        let text = render_at(80, 24, &ui(Mode::Queue), &snap);
        assert!(text.contains("queue"));
        assert!(text.contains("run the tests"));
    }

    #[test]
    fn auto_continue_prompt_renders_inline_lowercase() {
        let mut snap = snapshot();
        snap.active.auto_continue_prompt = Some(crate::chat::view::AutoContinuePromptView {
            bot: "Mimosa".into(),
            limit: "5h Limit".into(),
        });
        let text = render_at(140, 24, &ui(Mode::AutoContinuePrompt), &snap);
        assert!(
            text.contains(
                "mimosa: hit 5h limit. auto-continue when it resets? [1] this time · [2] always · [3] keep manual"
            ),
            "{text}"
        );
        assert!(text.contains("1 this time · 2 always · 3 / esc keep manual"));
    }

    #[test]
    fn composer_auto_grows_one_to_five_and_scrolls() {
        let snap = snapshot();
        let mut state = ui(Mode::Composer);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();

        let mut layout = ChatLayout::default();
        terminal
            .draw(|frame| layout = draw_with_layout(&snap, &state, frame).1)
            .unwrap();
        assert_eq!(layout.composer_visible_rows, 1);

        state.composer.set_text("l1\nl2\nl3");
        terminal
            .draw(|frame| layout = draw_with_layout(&snap, &state, frame).1)
            .unwrap();
        assert_eq!(layout.composer_visible_rows, 3);

        state.composer.set_text("l1\nl2\nl3\nl4\nl5\nl6\nl7");
        state
            .composer
            .ensure_cursor_visible(layout.wrap_width, DEFAULT_MAX_VISIBLE_ROWS);
        terminal
            .draw(|frame| layout = draw_with_layout(&snap, &state, frame).1)
            .unwrap();
        assert_eq!(layout.composer_visible_rows, 5);
        assert_eq!(state.composer.scroll_offset(), 2);

        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("l7"));
        assert!(rendered.contains("3-7/7"));
    }

    #[test]
    fn composer_click_to_cursor_and_accent_bar_render() {
        let snap = snapshot();
        let mut state = ui(Mode::Composer);
        state.plain = false;
        state.composer.set_text("first line\nsecond line");

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let mut layout = ChatLayout::default();
        terminal
            .draw(|frame| layout = draw_with_layout(&snap, &state, frame).1)
            .unwrap();

        state.composer.click_at(1, 3, layout.wrap_width);
        assert_eq!(state.composer.cursor_char_index(), 14); // 'o' in "second"

        state.composer.drag_to(1, 6, layout.wrap_width);
        assert_eq!(state.composer.selected_text().as_deref(), Some("ond"));

        terminal
            .draw(|frame| layout = draw_with_layout(&snap, &state, frame).1)
            .unwrap();

        let buf = terminal.backend().buffer();
        let rendered: String = buf.content().iter().map(|cell| cell.symbol()).collect();
        assert!(rendered.contains("┃"));

        let sel_y = layout.composer_text_area.y + 1;
        let sel_x = layout.composer_text_area.x + 3;
        assert_eq!(buf[(sel_x, sel_y)].bg, Color::Cyan);
        assert_eq!(buf[(sel_x, sel_y)].fg, Color::Black);
    }
}
