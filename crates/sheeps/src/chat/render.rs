//! Chat rendering in ratatui. It only reads the view model.

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};

use super::keys::Mode;
use super::view::{
    ActiveView, ChatSnapshot, PaletteEntry, PaletteGroup, PartStyle, SessionSummary,
    help_lines_from_palette,
};
use crate::text_editor::{DEFAULT_MAX_VISIBLE_ROWS, TextEditor, VisualLine};

/// Ephemeral UI state that does not belong to the domain.
pub struct UiState {
    pub composer: TextEditor,
    pub mode: Mode,
    pub sidebar: bool,
    pub scroll_from_bottom: usize,
    pub palette_query: String,
    pub palette_selected: usize,
    pub queue_selected: usize,
    pub sessions_selected: usize,
    pub diag_selected: usize,
    pub artifact_title: String,
    pub artifact_body: String,
    pub artifact_scroll: usize,
    pub quit_prompt: Option<String>,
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
    if active.limited_adapter {
        text.push_str(" · [limited adapter]");
    }
    if active.ungated {
        text.push_str(" · [ungated]");
    }
    if !compact {
        text.push_str(&format!(
            "        gate {} · queue {} · {}",
            active.gate_count,
            active.queue_depth,
            active.turn_elapsed.display()
        ));
        text.push_str(&format!(" · tokens {}", active.tokens.display()));
        text.push_str(&format!(" · cost {}", active.cost.display()));
        if active.context.value.is_some() {
            text.push_str(&format!(" · ctx {}", active.context.display()));
        }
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
    let rect = overlay_rect(area, area.width.saturating_sub(2).min(76), 20);
    frame.render_widget(Clear, rect);
    let filtered = filtered_palette(entries, &ui.palette_query);
    let mut lines = Vec::new();
    lines.push(Line::from(format!("> {}", ui.palette_query)));
    let mut last_group: Option<PaletteGroup> = None;
    for (index, entry) in filtered.iter().enumerate().take(14) {
        if last_group != Some(entry.group) {
            lines.push(Line::from(Span::styled(
                format!("  [{}]", entry.group.label()),
                muted(ui.plain),
            )));
            last_group = Some(entry.group);
        }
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

fn draw_help(frame: &mut Frame, area: Rect, entries: &[PaletteEntry], plain: bool) {
    let rect = overlay_rect(area, area.width.saturating_sub(2).min(74), 22);
    frame.render_widget(Clear, rect);
    let mut lines: Vec<Line> = help_lines_from_palette(entries)
        .into_iter()
        .map(Line::from)
        .collect();
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "gate decisions require the exact command to be visible; enter alone never approves",
        muted(plain),
    )));
    frame.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(" help · esc closes ")),
        rect,
    );
}

fn draw_queue(frame: &mut Frame, area: Rect, ui: &UiState, active: &ActiveView, plain: bool) {
    let rect = overlay_rect(area, area.width.saturating_sub(2).min(84), 18);
    frame.render_widget(Clear, rect);
    let mut lines = Vec::new();
    if active.queue.is_empty() {
        lines.push(Line::from(Span::styled("queue is empty", muted(plain))));
    }
    for (idx, row) in active.queue.iter().enumerate() {
        let marker = if idx == ui.queue_selected { "▸" } else { " " };
        let retry = row
            .retry_of
            .map(|seq| format!(" · resend of #{seq}"))
            .unwrap_or_default();
        let mut style = state_style(row.state.label(), plain);
        if idx == ui.queue_selected {
            style = style.add_modifier(Modifier::REVERSED);
        }
        lines.push(Line::from(Span::styled(
            format!(
                "{marker} #{:<4} {:<10} {:<6} {}{}",
                row.seq,
                row.state.label(),
                row.age,
                row.preview,
                retry
            ),
            style,
        )));
    }
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered().title(" queue · c cancel · r resend · m delivered · esc close "),
        ),
        rect,
    );
}

fn draw_diag(frame: &mut Frame, area: Rect, ui: &UiState) {
    let rect = overlay_rect(area, area.width.saturating_sub(2).min(88), 20);
    frame.render_widget(Clear, rect);
    let lines: Vec<Line> = ui
        .diag
        .lines()
        .map(|line| Line::from(line.to_owned()))
        .collect();
    frame.render_widget(
        Paragraph::new(lines)
            .block(Block::bordered().title(" diagnostics · x revoke grant · esc close ")),
        rect,
    );
}

fn draw_sessions(
    frame: &mut Frame,
    area: Rect,
    ui: &UiState,
    sessions: &[SessionSummary],
    plain: bool,
) {
    let rect = overlay_rect(area, area.width.saturating_sub(2).min(80), 18);
    frame.render_widget(Clear, rect);
    let mut lines = Vec::new();
    if sessions.is_empty() {
        lines.push(Line::from(Span::styled("no sessions", muted(plain))));
    }
    for (idx, s) in sessions.iter().enumerate() {
        let marker = if idx == ui.sessions_selected {
            "▸"
        } else {
            " "
        };
        let active_tag = if s.active { " [active]" } else { "" };
        let arch_tag = if s.archived { " [archived]" } else { "" };
        let mut style = state_style(s.state.word(), plain);
        if idx == ui.sessions_selected {
            style = style.add_modifier(Modifier::REVERSED);
        }
        lines.push(Line::from(Span::styled(
            format!(
                "{marker} {} ({}) · {}{}{}",
                s.bot,
                s.id,
                s.state.word(),
                active_tag,
                arch_tag
            ),
            style,
        )));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .block(Block::bordered().title(" sessions · enter switch · a archive · n new · esc ")),
        rect,
    );
}

fn draw_artifact(frame: &mut Frame, area: Rect, ui: &UiState) {
    let rect = overlay_rect(area, area.width.saturating_sub(2).min(96), 22);
    frame.render_widget(Clear, rect);
    let inner_height = rect.height.saturating_sub(2) as usize;
    let lines: Vec<Line> = ui
        .artifact_body
        .lines()
        .skip(ui.artifact_scroll)
        .take(inner_height.max(1))
        .map(|line| Line::from(line.to_owned()))
        .collect();
    let title = format!(" {} · ↑/↓ scroll · esc close ", ui.artifact_title);
    frame.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(title)),
        rect,
    );
}

fn draw_quit_confirm(frame: &mut Frame, area: Rect, prompt: &str, plain: bool) {
    let rect = overlay_rect(area, area.width.saturating_sub(2).min(68), 5);
    frame.render_widget(Clear, rect);
    let lines = vec![Line::from(Span::styled(prompt.to_owned(), base(plain)))];
    frame.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(" confirm quit · y / n ")),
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
        Mode::Help | Mode::PolicyReview | Mode::Artifact => "esc closes",
        Mode::Queue => "↑/↓ select · c cancel · r resend · m mark delivered · esc close",
        Mode::Diag => "x revoke grant · esc close",
        Mode::Sessions => "↑/↓ select · enter switch · a archive · n new · esc close",
        Mode::QuitConfirm => "y quit anyway · n / esc cancel",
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
        Mode::Help => draw_help(frame, area, &snapshot.active.palette, ui.plain),
        Mode::Queue => draw_queue(frame, area, ui, &snapshot.active, ui.plain),
        Mode::Diag => draw_diag(frame, area, ui),
        Mode::Sessions => draw_sessions(frame, area, ui, &snapshot.sessions, ui.plain),
        Mode::Artifact => draw_artifact(frame, area, ui),
        Mode::QuitConfirm => draw_quit_confirm(
            frame,
            area,
            ui.quit_prompt
                .as_deref()
                .unwrap_or("active work in progress; quit anyway?"),
            ui.plain,
        ),
        Mode::Composer | Mode::Gate | Mode::AutoContinuePrompt | Mode::PolicyReview => {}
    }
    (visible_gate, layout)
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
