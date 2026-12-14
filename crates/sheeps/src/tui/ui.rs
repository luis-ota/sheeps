//! Ratatui rendering of the TUI: pastures, header, VT terminal and overlays.

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Clear, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState,
    StatefulWidget, Widget,
};

use super::App;
use super::animation::Fx;
use super::input::{HitArea, HitLayer, HitTarget};
use super::sheep::SheepFace;
use super::state::{
    self, Accessory, BotId, BotStatus, BotView, ConnectionState, SidebarSection, ThreadKind,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarRow {
    Section { section: SidebarSection },
    Workspace { index: usize },
    Thread { workspace: usize, thread: usize },
    Bot { id: String },
    PrivateChat { id: String },
}

impl SidebarRow {
    pub fn stable_id(&self) -> String {
        match self {
            Self::Section { section } => format!("section:{section:?}"),
            Self::Workspace { index } => format!("workspace:{index}"),
            Self::Thread { workspace, thread } => format!("thread:{workspace}:{thread}"),
            Self::Bot { id } => format!("bot:{id}"),
            Self::PrivateChat { id } => format!("dm:{id}"),
        }
    }

    pub fn target(&self) -> HitTarget {
        match self {
            Self::Section { section } => HitTarget::Section {
                id: format!("{section:?}"),
            },
            Self::Workspace { index } => HitTarget::Workspace {
                id: index.to_string(),
            },
            Self::Thread { workspace, thread } => HitTarget::Thread {
                id: format!("{workspace}:{thread}"),
            },
            Self::Bot { id } => HitTarget::Bot { id: id.clone() },
            Self::PrivateChat { id } => HitTarget::Bot {
                id: format!("dm:{id}"),
            },
        }
    }
}

pub const SIDEBAR_VISIBLE_MIN: u16 = 80;
pub const SIDEBAR_MIN_WIDTH: u16 = 18;
pub const SIDEBAR_MAX_WIDTH: u16 = 40;
pub const SIDEBAR_DEFAULT_WIDTH: u16 = 28;
const SIDEBAR_MAIN_MIN: u16 = 48;

/// Effective sidebar width. `0` means hidden; below 80 columns the
/// navigation still works by keyboard/palette, but the sidebar takes no space.
pub fn sidebar_width_for(area_width: u16, preferred: u16, visible: bool) -> u16 {
    if !visible || area_width < SIDEBAR_VISIBLE_MIN {
        return 0;
    }
    let max = SIDEBAR_MAX_WIDTH
        .min(area_width.saturating_sub(SIDEBAR_MAIN_MIN))
        .max(SIDEBAR_MIN_WIDTH);
    preferred.clamp(SIDEBAR_MIN_WIDTH, max)
}

pub fn sidebar_rows(app: &App) -> Vec<SidebarRow> {
    let mut rows = vec![SidebarRow::Section {
        section: SidebarSection::Workspaces,
    }];
    if !app.search_query.is_empty() {
        let mut rows = vec![SidebarRow::Section {
            section: SidebarSection::Workspaces,
        }];
        rows.extend(
            app.snapshot
                .bots
                .iter()
                .filter(|bot| app.matches(bot))
                .map(|bot| SidebarRow::Bot {
                    id: bot.id.to_string(),
                }),
        );
        return rows;
    }
    for (wi, workspace) in app.snapshot.workspaces.iter().enumerate() {
        rows.push(SidebarRow::Workspace { index: wi });
        if !workspace.expanded {
            continue;
        }
        for (ti, thread) in workspace.threads.iter().enumerate() {
            rows.push(SidebarRow::Thread {
                workspace: wi,
                thread: ti,
            });
            if thread.expanded {
                for id in &thread.bot_ids {
                    rows.push(SidebarRow::Bot { id: id.to_string() });
                }
            }
        }
    }
    let private_ids: Vec<_> = app
        .snapshot
        .bots
        .iter()
        .filter(|bot| {
            !app.snapshot
                .workspaces
                .iter()
                .flat_map(|workspace| &workspace.threads)
                .any(|thread| thread.bot_ids.contains(&bot.id))
        })
        .map(|bot| bot.id.to_string())
        .collect();
    rows.push(SidebarRow::Section {
        section: SidebarSection::Private,
    });
    for id in private_ids {
        if BotId::parse(&id).is_ok() {
            rows.push(SidebarRow::PrivateChat { id });
        }
    }
    rows
}

#[derive(Default)]
pub struct Rendered {
    pub terminal_inner: Rect,
    pub terminal_origin: Rect,
    pub cursor: Option<Position>,
}

pub fn draw(app: &mut App, frame: &mut Frame<'_>) -> Rendered {
    let area = frame.area();
    let palette = app.palette;
    Block::new()
        .style(palette.base())
        .render(area, frame.buffer_mut());
    let [top, body, status] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(area);
    let mut hits = Vec::new();
    draw_top(app, top, frame.buffer_mut(), &mut hits);
    draw_status(app, status, frame.buffer_mut());

    let sidebar_width = sidebar_width_for(body.width, app.sidebar_width, app.sidebar_visible);
    let sidebar_visible = sidebar_width > 0;
    app.last_body_width = body.width;
    let [sidebar, main] = if sidebar_visible {
        Layout::horizontal([Constraint::Length(sidebar_width), Constraint::Min(1)]).areas(body)
    } else {
        let [main] = Layout::horizontal([Constraint::Min(1)]).areas(body);
        [Rect::default(), main]
    };
    if sidebar_visible {
        draw_sidebar(app, sidebar, frame.buffer_mut(), &mut hits);
        app.last_sidebar_width = sidebar.width;
        let divider = Rect::new(
            sidebar.right().saturating_sub(1),
            sidebar.y,
            1,
            sidebar.height,
        );
        draw_sidebar_divider(app, divider, frame.buffer_mut());
        hits.push(HitArea {
            rect: divider,
            target: HitTarget::SidebarDivider,
            layer: HitLayer::Main,
        });
    }
    let terminal = draw_main(app, main, frame.buffer_mut(), &mut hits);
    draw_overlay(app, area, frame.buffer_mut(), &mut hits);
    app.hits.publish(hits);
    app.last_buffer = Some(frame.buffer_mut().clone());
    if app.screen_selection.has_drag() {
        let (bg, fg) =
            if app.options.plain || app.options.color_level == super::theme::ColorLevel::NoColor {
                (ratatui::style::Color::White, ratatui::style::Color::Black)
            } else {
                (app.palette.mint, app.palette.pasture)
            };
        app.screen_selection.highlight(frame.buffer_mut(), bg, fg);
    }
    terminal
}

fn draw_top(app: &App, area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>) {
    let p = app.palette;
    let mode = match app.mode {
        super::state::Mode::Navigate => "navigate",
        super::state::Mode::Observe => "observe",
        super::state::Mode::Attach => "attach",
    };
    let menu_label = if app.options.unicode {
        " ☰ menu "
    } else {
        " [menu] "
    };
    let left = Line::from(vec![
        Span::styled(
            if app.options.unicode {
                " ♥ sheeps "
            } else {
                " * sheeps "
            },
            p.selected(p.mint),
        ),
        Span::raw("  "),
        Span::styled(menu_label, p.selected(p.mint)),
        Span::raw("  "),
        Span::styled(mode, p.muted()),
    ]);
    Paragraph::new(left).render(area, buf);
    hits.push(HitArea {
        rect: Rect::new(
            area.x.saturating_add(12),
            area.y,
            menu_label.chars().count() as u16,
            1,
        ),
        target: HitTarget::AppMenu,
        layer: HitLayer::Main,
    });
    let connection_color = match app.snapshot.connection {
        ConnectionState::Connected => p.mint,
        ConnectionState::Reconnecting => p.honey,
        ConnectionState::LostEvents => p.coral,
        ConnectionState::Unavailable => p.coral,
    };
    let separator = if app.options.unicode { " · " } else { " - " };
    let connection = if app.options.unicode {
        app.snapshot.connection.label().to_owned()
    } else {
        app.snapshot.connection.label().replace('·', "-")
    };
    let right = Line::from(vec![
        Span::styled(connection, Style::new().fg(connection_color)),
        Span::raw(separator),
        Span::styled("[ctrl+k]", p.muted()),
    ]);
    let width = right.width().min(area.width.saturating_sub(14) as usize) as u16;
    let rect = Rect::new(area.right().saturating_sub(width), area.y, width, 1);
    Paragraph::new(right).render(rect, buf);
    let palette_hit = Rect::new(
        rect.right().saturating_sub(8).max(rect.x),
        rect.y,
        8.min(rect.width),
        1,
    );
    hits.push(HitArea {
        rect: palette_hit,
        target: HitTarget::Palette,
        layer: HitLayer::Main,
    });
}

fn draw_status(app: &App, area: Rect, buf: &mut Buffer) {
    let p = app.palette;
    let message = if let Some(message) = &app.toast {
        message.to_owned()
    } else if app.mode == super::state::Mode::Attach {
        "{leader} commands · esc/q go to cli · {leader} esc detaches".to_owned()
    } else if app.runtime_error.is_some() {
        "runtime unavailable · r retry · the tui does not invent data".to_owned()
    } else if app.snapshot.connection != ConnectionState::Connected {
        "unstable connection · r retry · unknown states are not success".to_owned()
    } else {
        "↑↓ move · enter open · a attach · / search · f10 menu · {leader} commands · ? help"
            .to_owned()
    };
    let message = app.with_leader(&message);
    let message = if app.options.unicode {
        message.to_lowercase()
    } else {
        message
            .replace('↑', "^")
            .replace('↓', "v")
            .replace('·', "-")
            .replace('…', "...")
            .to_lowercase()
    };
    let line = Line::from(vec![
        Span::styled(" ", p.base()),
        Span::styled(message, p.muted()),
    ]);
    Paragraph::new(line).render(area, buf);
}

fn draw_sidebar_divider(app: &App, area: Rect, buf: &mut Buffer) {
    let p = app.palette;
    let color = if app.sidebar_resizing || app.hover == Some(HitTarget::SidebarDivider) {
        p.mint
    } else {
        p.border
    };
    let style = Style::new().fg(color).bg(p.panel);
    for y in area.y..area.bottom() {
        if let Some(cell) = buf.cell_mut(Position::new(area.x, y)) {
            cell.set_style(style);
        }
    }
}

fn draw_sidebar(app: &mut App, area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>) {
    let p = app.palette;
    let block = Block::default()
        .borders(Borders::RIGHT)
        .border_type(BorderType::Plain)
        .border_style(Style::new().fg(p.border))
        .style(p.panel());
    block.render(area, buf);
    let inner = Block::default().borders(Borders::RIGHT).inner(area);
    if inner.is_empty() {
        return;
    }
    let [search, bento_slot, list] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
    ])
    .areas(inner);
    let search_style = if app.overlay == super::state::Overlay::Search {
        p.selected(p.mint)
    } else {
        p.muted()
    };
    let prompt = if app.search_query.is_empty() {
        "/ search sheep".to_owned()
    } else {
        format!("/ {}", app.search_query.to_lowercase())
    };
    Paragraph::new(Line::from(Span::styled(prompt, search_style))).render(search, buf);
    hits.push(HitArea {
        rect: search,
        target: HitTarget::Search,
        layer: HitLayer::Main,
    });
    let bento_style = if app.overlay == super::state::Overlay::Capataz {
        p.selected(p.mint)
    } else {
        Style::new().fg(p.mint)
    };
    let bento_sep = if app.options.unicode { "·" } else { "-" };
    let bento_label = truncate(
        &format!("@ bento {bento_sep} {} [c]", app.capataz.gate_class.code()),
        bento_slot.width as usize,
    );
    Paragraph::new(Line::from(Span::styled(bento_label, bento_style))).render(bento_slot, buf);
    hits.push(HitArea {
        rect: bento_slot,
        target: HitTarget::CapatazSlot,
        layer: HitLayer::Main,
    });
    if app.snapshot.bots.is_empty() {
        Paragraph::new(Line::from(Span::styled("  waiting for runtime", p.muted())))
            .render(list, buf);
        return;
    }
    let rows = sidebar_rows(app);
    if app.selected_row_id.is_none() {
        if let Some(row) = rows
            .iter()
            .find(|row| matches!(row, SidebarRow::Bot { .. }))
        {
            app.activate_row(row, false);
        }
    }
    let selected_index = app
        .selected_row_id
        .as_ref()
        .and_then(|id| rows.iter().position(|row| &row.stable_id() == id));
    let visible = list.height as usize;
    if selected_index.is_some_and(|index| index < app.sidebar_scroll) {
        app.sidebar_scroll = selected_index.unwrap();
    } else if selected_index
        .is_some_and(|index| index >= app.sidebar_scroll.saturating_add(visible))
    {
        app.sidebar_scroll = selected_index
            .unwrap()
            .saturating_sub(visible.saturating_sub(1));
    }
    let start = app.sidebar_scroll.min(rows.len().saturating_sub(visible));
    for (slot, (index, row)) in rows
        .iter()
        .enumerate()
        .skip(start)
        .take(visible)
        .enumerate()
    {
        let rect = Rect::new(list.x, list.y + slot as u16, list.width, 1);
        let selected = selected_index == Some(index);
        let hovered = app
            .hover
            .as_ref()
            .is_some_and(|target| target == &row.target());
        let style = if selected {
            p.selected(
                app.selected_bot()
                    .map_or(p.mint, |bot| p.status_color(bot.status)),
            )
        } else if hovered {
            Style::new().fg(p.ink).bg(p.panel)
        } else {
            p.panel()
        };
        Block::new().style(style).render(rect, buf);
        let line = sidebar_line(app, row, selected);
        Paragraph::new(line).render(rect, buf);
        hits.push(HitArea {
            rect,
            target: row.target(),
            layer: HitLayer::Main,
        });
    }
    if rows.len() > visible {
        let mut scroll_state = ScrollbarState::new(rows.len())
            .position(start)
            .viewport_content_length(visible);
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .render(list, buf, &mut scroll_state);
    }
}

fn sidebar_line(app: &App, row: &SidebarRow, selected: bool) -> Line<'static> {
    let p = app.palette;
    let unicode = app.options.unicode;
    let arrow = |expanded: bool| {
        if expanded {
            if unicode { "▾" } else { "v" }
        } else {
            if unicode { "▸" } else { ">" }
        }
    };
    match row {
        SidebarRow::PrivateChat { id } => {
            let Some(bot) = app
                .snapshot
                .bots
                .iter()
                .find(|bot| bot.id.to_string() == *id)
            else {
                return Line::raw("");
            };
            Line::from(vec![
                Span::raw("  "),
                Span::styled(
                    if unicode { "▣" } else { "@" },
                    Style::new().fg(p.status_color(bot.status)),
                ),
                Span::raw(" "),
                Span::styled(truncate(&lower(&bot.name), 14), Style::new().fg(p.ink)),
                Span::raw(if bot.unread && !bot.seen {
                    if unicode { " •" } else { " *" }
                } else {
                    "  "
                }),
                Span::raw(if selected {
                    if app.options.unicode { " ↵" } else { " >" }
                } else {
                    ""
                }),
            ])
        }
        SidebarRow::Section { section } => Line::from(Span::styled(
            match section {
                SidebarSection::Workspaces => {
                    if unicode {
                        "  pastures"
                    } else {
                        "  workspaces"
                    }
                }
                SidebarSection::Private => "  private",
            },
            p.muted().add_modifier(Modifier::BOLD),
        )),
        SidebarRow::Workspace { index } => {
            let workspace = &app.snapshot.workspaces[*index];
            let status = state::workspace_status(&app.snapshot, workspace);
            Line::from(vec![
                Span::styled(
                    format!(
                        "{} {} ",
                        arrow(workspace.expanded),
                        if unicode { "◈" } else { "*" }
                    ),
                    Style::new().fg(p.status_color(status)),
                ),
                Span::styled(
                    truncate(&lower(&workspace.name), 18),
                    Style::new().fg(p.ink).add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(truncate(&lower(&workspace.path), 10), p.muted()),
            ])
        }
        SidebarRow::Thread { workspace, thread } => {
            let value = &app.snapshot.workspaces[*workspace].threads[*thread];
            let prefix = if value.kind == ThreadKind::Private {
                if unicode { "▣" } else { "@" }
            } else {
                "#"
            };
            let mut spans = vec![
                Span::raw("  "),
                Span::styled(
                    format!("{} {prefix} {} ", arrow(value.expanded), lower(&value.name)),
                    Style::new().fg(if value.unread > 0 { p.honey } else { p.muted }),
                ),
            ];
            if value.unread > 0 {
                spans.push(Span::styled(
                    format!(" {}", value.unread),
                    Style::new().fg(p.honey).add_modifier(Modifier::BOLD),
                ));
            }
            Line::from(spans)
        }
        SidebarRow::Bot { id } => {
            let raw_id = id.strip_prefix("dm:").unwrap_or(id);
            let Some(bot) = app
                .snapshot
                .bots
                .iter()
                .find(|bot| bot.id.to_string() == raw_id)
            else {
                return Line::raw("");
            };
            let marker = bot.status.marker(unicode);
            let name_width = area_name_width(app);
            Line::from(vec![
                Span::raw("    "),
                Span::styled(marker, Style::new().fg(p.status_color(bot.status))),
                Span::raw(" "),
                Span::styled(
                    truncate(&lower(&bot.name), name_width),
                    Style::new().fg(p.ink),
                ),
                Span::raw(if bot.unread && !bot.seen {
                    if unicode { " •" } else { " *" }
                } else {
                    "  "
                }),
                Span::styled(truncate(&lower(&bot.task), 10), p.muted()),
                Span::raw(if selected {
                    if app.options.unicode { " ↵" } else { " >" }
                } else {
                    ""
                }),
            ])
        }
    }
}

fn area_name_width(app: &App) -> usize {
    if app.last_sidebar_width >= 34 { 16 } else { 11 }
}

fn draw_main(app: &mut App, area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>) -> Rendered {
    let area = if let Some(banner) = app.waiting_capacity.clone() {
        if area.height >= 4 {
            let [banner_area, rest] =
                Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(area);
            super::state::panels::draw_waiting_capacity_banner(
                app,
                &banner,
                banner_area,
                buf,
                hits,
            );
            rest
        } else {
            area
        }
    } else {
        area
    };
    if let Some(bot) = app.selected_bot().cloned() {
        let face_height = if bot.accessory == Accessory::None {
            3
        } else {
            4
        };
        let header_height = if area.height >= 20 { 7 } else { 6 };
        let header_height = header_height
            .max(face_height + 3)
            .min(area.height.saturating_sub(4));
        let action_height = if area.height >= 20 { 1 } else { 0 };
        let [header, terminal, actions] = Layout::vertical([
            Constraint::Length(header_height),
            Constraint::Min(0),
            Constraint::Length(action_height),
        ])
        .areas(area);
        draw_bot_header(app, &bot, header, buf, hits);
        let terminal = draw_terminal(app, &bot, terminal, buf, hits);
        if action_height > 0 {
            draw_actions(app, &bot, actions, buf, hits);
        }
        terminal
    } else {
        draw_empty_state(app, area, buf)
    }
}

fn draw_empty_state(app: &App, area: Rect, buf: &mut Buffer) -> Rendered {
    let p = app.palette;
    let (detail, next) = match &app.runtime_error {
        Some(error) => (
            format!("runtime unavailable: {}", lower(error)),
            "the runtime connection failed; no bot, terminal or approval is simulated.".to_owned(),
        ),
        None => (
            "connected to herdr-core; no sheeps terminals.".to_owned(),
            "start a run with sheeps.* labels to see bots, status and the real cli here."
                .to_owned(),
        ),
    };
    let mut y = area.y;
    let mascot_rows = 8;
    if area.height >= mascot_rows + 4 && area.width >= 32 {
        let pose = app.animation.pose(None);
        let (left, right) = mascot_sparkles(app.options.unicode, pose.fx);
        let sparkles = Style::new().fg(p.honey);
        Paragraph::new(Line::from(vec![
            Span::raw("   "),
            Span::styled(left.to_string(), sparkles),
            Span::raw("      "),
            Span::styled(right.to_string(), sparkles),
        ]))
        .render(Rect::new(area.x, y, area.width, 1), buf);
        y += 1;
        SheepFace::new(p, Accessory::None, app.options.unicode)
            .pose(pose)
            .render(Rect::new(area.x + 3, y, 9, 4), buf);
        y += 4;
        Paragraph::new(Line::from(Span::styled("  ~~~  ~~~", p.muted())))
            .render(Rect::new(area.x, y, area.width, 1), buf);
        y += 1;
        Paragraph::new(Line::from(vec![
            Span::raw("  "),
            Span::styled(
                if app.options.unicode {
                    format!("{} · foreman", state::DEFAULT_FOREMAN_NAME)
                } else {
                    format!("{} - foreman", state::DEFAULT_FOREMAN_NAME)
                },
                p.selected(p.mint),
            ),
        ]))
        .render(Rect::new(area.x, y, area.width, 1), buf);
        y += 2;
    }
    let text = Rect::new(
        area.x + 2,
        y,
        area.width.saturating_sub(4),
        area.bottom().saturating_sub(y),
    );
    Paragraph::new(vec![
        Line::from(Span::styled("no bots connected", p.selected(p.mint))),
        Line::from(""),
        Line::from(Span::styled(detail, Style::new().fg(p.honey))),
        Line::from(Span::styled(next, p.muted())),
    ])
    .render(text, buf);
    Rendered {
        terminal_inner: Rect::default(),
        terminal_origin: Rect::default(),
        cursor: None,
    }
}

fn mascot_sparkles(unicode: bool, fx: Fx) -> (char, char) {
    let phase = match fx {
        Fx::Sparkle(phase) => usize::from(phase % 4),
        _ => 0,
    };
    if unicode {
        let glyphs = ['·', '✦', '+', '✧'];
        (glyphs[phase], glyphs[(phase + 2) % 4])
    } else {
        let glyphs = ['.', '*', '+', '*'];
        (glyphs[phase], glyphs[(phase + 2) % 4])
    }
}

fn draw_bot_header(
    app: &App,
    bot: &BotView,
    area: Rect,
    buf: &mut Buffer,
    hits: &mut Vec<HitArea>,
) {
    let p = app.palette;
    let title = if app.options.unicode {
        format!(" {} · {} ", lower(&bot.name), lower(&bot.provider))
    } else {
        format!(" {} - {} ", lower(&bot.name), lower(&bot.provider))
    };
    let border_type = BorderType::Plain;
    Block::default()
        .borders(Borders::ALL)
        .border_type(border_type)
        .border_style(Style::new().fg(p.status_color(bot.status)))
        .title(Span::styled(
            title,
            Style::new().fg(p.ink).add_modifier(Modifier::BOLD),
        ))
        .style(p.panel())
        .render(area, buf);
    let inner = Block::default().borders(Borders::ALL).inner(area);
    if inner.width < 16 || inner.height < 4 {
        return;
    }
    let [face, text] =
        Layout::horizontal([Constraint::Length(10), Constraint::Min(1)]).areas(inner);
    let face_widget = SheepFace::new(p, bot.accessory, app.options.unicode)
        .pose(app.animation.pose(Some(bot.status)));
    let face_height = face_widget.animated_height();
    face_widget.render(
        Rect::new(
            face.x + 1,
            face.y,
            face.width.saturating_sub(1).min(9),
            face_height.min(inner.height),
        ),
        buf,
    );
    let greeting = state::greeting(app.options.hour.unwrap_or_else(state::local_hour));
    let badge = format!(
        "{} {}",
        bot.status.marker(app.options.unicode),
        bot.status.label()
    );
    let hours = bot.elapsed.as_secs() / 3600;
    let minutes = (bot.elapsed.as_secs() % 3600) / 60;
    let seconds = bot.elapsed.as_secs() % 60;
    let duration = if hours > 0 {
        format!("{hours}h{minutes:02}")
    } else if minutes > 0 {
        format!("{minutes}m{seconds:02}")
    } else {
        format!("{seconds}s")
    };
    let run = bot.run_id.map(|id| id.to_string()).unwrap_or_else(|| {
        if app.options.unicode {
            "—".into()
        } else {
            "-".into()
        }
    });
    let metadata = if app.options.unicode {
        format!(
            "{} · {} · run {} · {duration} · ${:.2}",
            lower(&bot.provider),
            lower(&bot.workspace),
            run.to_lowercase(),
            bot.cost_usd
        )
    } else {
        format!(
            "{} - {} - run {} - {duration} - ${:.2}",
            lower(&bot.provider),
            lower(&bot.workspace),
            run.to_lowercase(),
            bot.cost_usd
        )
    };
    let metadata = truncate(&metadata, text.width as usize);
    let message = if app.options.unicode {
        bot.status.header_message(&bot.name)
    } else {
        bot.status.header_message(&bot.name).replace('…', "...")
    };
    let separator = if app.options.unicode { " · " } else { " - " };
    let lines = vec![
        Line::from(vec![Span::styled(
            format!("{greeting}, {}.", lower(&bot.name)),
            Style::new().fg(p.ink).add_modifier(Modifier::BOLD),
        )]),
        Line::from(vec![
            Span::styled(
                badge,
                Style::new()
                    .fg(p.status_color(bot.status))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(separator),
            Span::styled(
                truncate(&lower(&bot.task), inner.width.saturating_sub(24) as usize),
                p.muted(),
            ),
        ]),
        Line::from(Span::styled(metadata, p.muted())),
        Line::from(Span::styled(
            message,
            Style::new().fg(p.status_color(bot.status)),
        )),
    ];
    Paragraph::new(lines).render(text, buf);
    if bot.approval.is_some() {
        let rect = Rect::new(area.right().saturating_sub(12), area.y, 11, 1);
        let button = if app.overlay == super::state::Overlay::Approval {
            p.selected(p.honey)
        } else {
            Style::new().fg(p.honey).add_modifier(Modifier::BOLD)
        };
        Paragraph::new(Line::from(Span::styled(" [ approve ] ", button))).render(rect, buf);
        hits.push(HitArea {
            rect,
            target: HitTarget::ApproveButton,
            layer: HitLayer::Main,
        });
    }
}

fn draw_terminal(
    app: &mut App,
    bot: &BotView,
    area: Rect,
    buf: &mut Buffer,
    hits: &mut Vec<HitArea>,
) -> Rendered {
    let p = app.palette;
    if area.height < 3 || area.width < 10 {
        Paragraph::new(Line::from(Span::styled(
            "terminal has no room — resize the window.",
            p.muted(),
        )))
        .render(area, buf);
        return Rendered {
            terminal_inner: Rect::default(),
            terminal_origin: area,
            cursor: None,
        };
    }
    let mode_label = match app.mode {
        super::state::Mode::Attach => "attached",
        super::state::Mode::Observe => "observe",
        super::state::Mode::Navigate => "cli",
    };
    let title = if app.options.unicode {
        format!(" {} · {mode_label} ", lower(&bot.name))
    } else {
        format!(" {} - {mode_label} ", lower(&bot.name))
    };
    let border_style = if app.mode == super::state::Mode::Attach {
        Style::new().fg(p.mint)
    } else {
        Style::new().fg(p.border)
    };
    let border_type = BorderType::Plain;
    Block::default()
        .borders(Borders::ALL)
        .border_type(border_type)
        .border_style(border_style)
        .title(Span::styled(title, p.muted()))
        .style(p.panel())
        .render(area, buf);
    let inner = Block::default().borders(Borders::ALL).inner(area);
    hits.push(HitArea {
        rect: inner,
        target: HitTarget::Terminal,
        layer: HitLayer::Main,
    });
    let Some(session) = app.terminals.get_mut(&bot.id) else {
        Paragraph::new(vec![
            Line::from(""),
            Line::from(Span::styled("no active terminal", p.selected(p.mint))),
            Line::from(Span::styled(
                "press enter or “attach” to open the run terminal.",
                p.muted(),
            )),
        ])
        .render(inner, buf);
        return Rendered {
            terminal_inner: inner,
            terminal_origin: area,
            cursor: None,
        };
    };
    let screen = session.screen();
    let (rows, cols) = screen.size();
    let (rows, cols) = (rows.get(), cols.get());
    app.terminal_size = (rows, cols);
    if app.terminal_size != app.last_resize_sent && app.resize_pending.is_none() {
        app.resize_pending = Some((bot.id, std::time::Instant::now()));
    }
    let viewport_rows = inner.height;
    let total_rows = rows + screen.scrollback_len() as u16;
    app.terminal_content_rows = total_rows;
    let max_scroll = screen.scrollback_len();
    if app.terminal_follow {
        app.terminal_scroll = 0;
    } else {
        app.terminal_scroll = app.terminal_scroll.min(max_scroll);
    }
    session.set_scrollback(app.terminal_scroll);
    let screen = session.screen();
    let mut cursor = None;
    // Default style resolved once; most VT cells are "default".
    let default_style = Style::new().fg(p.ink).bg(p.panel);
    for y in 0..viewport_rows {
        for x in 0..inner.width.min(cols) {
            let Some(cell) = screen.cell(y, x) else {
                continue;
            };
            // A continuation cell of a wide character inherits the symbol of the
            // start; writing only " " keeps the alignment without duplicating.
            if cell.is_wide_continuation() {
                if let Some(target_cell) = buf.cell_mut(Position::new(inner.x + x, inner.y + y)) {
                    target_cell.set_symbol(" ");
                    target_cell.set_style(default_style);
                }
                continue;
            }
            let mut style = default_style;
            if !matches!(cell.fgcolor(), vt100::Color::Default) {
                style = style.fg(p.vt_color(cell.fgcolor(), p.ink));
            }
            if !matches!(cell.bgcolor(), vt100::Color::Default) {
                style = style.bg(p.vt_color(cell.bgcolor(), p.panel));
            }
            if cell.bold() {
                style = style.add_modifier(Modifier::BOLD);
            }
            if cell.dim() {
                style = style.add_modifier(Modifier::DIM);
            }
            if cell.italic() {
                style = style.add_modifier(Modifier::ITALIC);
            }
            if cell.underline() {
                style = style.add_modifier(Modifier::UNDERLINED);
            }
            if cell.inverse() {
                style = style.add_modifier(Modifier::REVERSED);
            }
            let symbol = cell.contents();
            let target = Position::new(inner.x + x, inner.y + y);
            if let Some(target_cell) = buf.cell_mut(target) {
                if symbol.is_empty() {
                    target_cell.set_symbol(" ");
                } else {
                    target_cell.set_symbol(symbol);
                }
                target_cell.set_style(style);
            }
        }
    }
    if app.terminal_scroll == 0 && !screen.hide_cursor() {
        let (cursor_row, cursor_col) = screen.cursor_position();
        if cursor_row < viewport_rows {
            cursor = Some(Position::new(
                inner.x + cursor_col.min(inner.width.saturating_sub(1)),
                inner.y + cursor_row,
            ));
            if let Some(cell) = cursor.and_then(|position| buf.cell_mut(position)) {
                if app.mode == super::state::Mode::Attach {
                    cell.set_style(cell.style().add_modifier(Modifier::REVERSED));
                }
            }
        }
    }
    if app.terminal_scroll > 0 {
        let label = if app.options.unicode {
            format!(" ↓ {} new ", app.terminal_scroll)
        } else {
            format!(" v {} new ", app.terminal_scroll)
        };
        let rect = Rect::new(
            inner.right().saturating_sub(label.len() as u16 + 1),
            inner.y,
            label.len() as u16 + 1,
            1,
        );
        Paragraph::new(Line::from(Span::styled(label, p.selected(p.honey)))).render(rect, buf);
    }
    if max_scroll > 0 {
        let mut scrollbar =
            ScrollbarState::new(max_scroll + viewport_rows as usize).position(app.terminal_scroll);
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(if app.options.unicode {
                Some("↑")
            } else {
                Some("^")
            })
            .end_symbol(if app.options.unicode {
                Some("↓")
            } else {
                Some("v")
            })
            .render(area, buf, &mut scrollbar);
    }
    Rendered {
        terminal_inner: inner,
        terminal_origin: area,
        cursor,
    }
}

fn draw_actions(app: &App, bot: &BotView, area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>) {
    let p = app.palette;
    let attached = app.mode == super::state::Mode::Attach;
    let items = if bot.approval.is_some() {
        vec![
            (" [approve] ", HitTarget::ApproveButton, p.honey),
            (" [reject] ", HitTarget::RejectButton, p.coral),
            (" [observe] ", HitTarget::ObserveButton, p.mint),
        ]
    } else {
        vec![
            (" [observe] ", HitTarget::ObserveButton, p.mint),
            (
                if attached { " [detach] " } else { " [attach] " },
                if attached {
                    HitTarget::ObserveButton
                } else {
                    HitTarget::AttachButton
                },
                p.mint,
            ),
        ]
    };
    let mut x = area.x;
    for (label, target, color) in items {
        let width = label.len() as u16;
        if x + width > area.right() {
            break;
        }
        let rect = Rect::new(x, area.y, width, 1);
        Paragraph::new(Line::from(Span::styled(
            label,
            Style::new().fg(color).add_modifier(Modifier::BOLD),
        )))
        .render(rect, buf);
        hits.push(HitArea {
            rect,
            target,
            layer: HitLayer::Main,
        });
        x += width + 1;
    }
}

fn draw_overlay(app: &mut App, area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>) {
    use super::state::Overlay;
    let p = app.palette;
    app.overlay_hit_targets.clear();
    let overlay = app.overlay;
    if overlay == Overlay::None {
        return;
    }
    // Menus are cards drawn over the live frame, like Herdr: the background is
    // never dimmed or cleared. The full-screen backdrop only captures clicks
    // outside the card so they close it.
    if overlay == Overlay::Canvas {
        // The canvas owns the whole overlay area and registers its own hits.
        let look = super::canvas::Look {
            palette: app.palette,
            unicode: app.options.unicode,
            motion: app.options.animation,
            now: std::time::Instant::now(),
        };
        super::canvas::draw(
            &mut app.canvas,
            &app.snapshot,
            look,
            app.hover.as_ref(),
            area,
            buf,
            hits,
        );
        return;
    }
    let card_only = matches!(overlay, Overlay::Menu | Overlay::AppMenu);
    hits.push(HitArea {
        rect: area,
        target: HitTarget::OverlayBackdrop,
        layer: HitLayer::Overlay,
    });
    if !card_only {
        Clear.render(area, buf);
        Block::new()
            .style(Style::new().bg(p.pasture))
            .render(area, buf);
    }
    let rect = match overlay {
        Overlay::Menu => menu_rect(app, area),
        Overlay::AppMenu => app_menu_rect(area),
        _ => {
            let width = if area.width >= 100 {
                76
            } else {
                area.width.saturating_sub(4)
            };
            let height = match overlay {
                Overlay::Help => 20.min(area.height.saturating_sub(2)),
                Overlay::Approval => 14.min(area.height.saturating_sub(2)),
                Overlay::Quit => 10.min(area.height.saturating_sub(2)),
                Overlay::Settings => 13.min(area.height.saturating_sub(2)),
                Overlay::About => 11.min(area.height.saturating_sub(2)),
                Overlay::Integrations => 22.min(area.height.saturating_sub(2)),
                _ => 18.min(area.height.saturating_sub(2)),
            };
            Rect::new(
                (area.width.saturating_sub(width)) / 2,
                (area.height.saturating_sub(height)) / 2,
                width,
                height,
            )
        }
    };
    let (title, accent) = match overlay {
        Overlay::AppMenu => ("menu", p.mint),
        Overlay::Palette => ("command palette", p.mint),
        Overlay::Search => ("search sheep", p.mint),
        Overlay::Goto => ("go to sheep", p.mint),
        Overlay::Help => (
            if app.options.unicode {
                "help · keyboard and mouse"
            } else {
                "help - keyboard and mouse"
            },
            p.lavender,
        ),
        Overlay::Menu => (app.context_menu_title(), p.lavender),
        Overlay::Approval => ("approval required", p.honey),
        Overlay::Quit => ("quit sheeps?", p.honey),
        Overlay::Settings => ("settings", p.lavender),
        Overlay::About => ("about", p.lavender),
        Overlay::Integrations => ("integrations", p.mint),
        Overlay::Canvas => ("canvas", p.mint),
        Overlay::Capataz => ("capataz · bento", p.mint),
        Overlay::Accounts => ("accounts & pools", p.lavender),
        Overlay::Memory => ("memory & review", p.lavender),
        Overlay::None => ("", p.mint),
    };
    if card_only {
        Clear.render(rect, buf);
    }
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::new().fg(accent))
        .title(Span::styled(
            format!(" {title} "),
            Style::new().fg(accent).add_modifier(Modifier::BOLD),
        ))
        .style(p.panel())
        .render(rect, buf);
    let inner = Block::default().borders(Borders::ALL).inner(rect);
    if inner.is_empty() {
        return;
    }
    match overlay {
        Overlay::Palette | Overlay::Search | Overlay::Goto => {
            draw_filter_overlay(app, inner, buf, hits, overlay)
        }
        Overlay::Help => draw_help(app, inner, buf),
        Overlay::Menu => draw_menu(app, inner, buf, hits),
        Overlay::AppMenu => draw_app_menu(app, inner, buf, hits),
        Overlay::Approval => draw_approval(app, inner, buf, hits),
        Overlay::Quit => draw_quit(app, inner, buf, hits),
        Overlay::Settings => draw_settings(app, inner, buf, hits),
        Overlay::About => draw_about(app, inner, buf, hits),
        Overlay::Integrations => super::integration_view::draw(app, inner, buf, hits),
        Overlay::Capataz => super::state::panels::draw_capataz(app, inner, buf, hits),
        Overlay::Accounts => super::state::panels::draw_accounts(app, inner, buf, hits),
        Overlay::Memory => super::state::panels::draw_memory(app, inner, buf, hits),
        Overlay::Canvas => {}
        Overlay::None => {}
    }
}

fn draw_filter_overlay(
    app: &mut App,
    area: Rect,
    buf: &mut Buffer,
    hits: &mut Vec<HitArea>,
    overlay: super::state::Overlay,
) {
    let p = app.palette;
    let query = match overlay {
        super::state::Overlay::Palette => &app.palette_query,
        super::state::Overlay::Search => &app.search_query,
        super::state::Overlay::Goto => &app.goto_query,
        _ => "",
    };
    let query_lower = query.to_lowercase();
    let (prompt, accent) = if app.options.plain {
        (format!("/ {query_lower}_"), p.mint)
    } else {
        (format!("› {query_lower}▌"), p.mint)
    };
    Paragraph::new(Line::from(Span::styled(prompt, p.selected(accent))))
        .render(Rect::new(area.x, area.y, area.width, 1), buf);
    let entries: Vec<(String, String)> = match overlay {
        super::state::Overlay::Palette => super::commands::COMMANDS
            .iter()
            .filter(|entry| entry.label.contains(&query_lower))
            .map(|entry| (entry.label.to_owned(), app.with_leader(entry.shortcut)))
            .collect(),
        super::state::Overlay::Goto => app
            .snapshot
            .bots
            .iter()
            .filter(|bot| bot.name.to_lowercase().contains(&query_lower))
            .map(|bot| (lower(&bot.name), bot.status.label().to_owned()))
            .collect(),
        super::state::Overlay::Search => app
            .snapshot
            .bots
            .iter()
            .filter(|bot| app.matches(bot))
            .map(|bot| (lower(&bot.name), lower(&bot.task)))
            .collect(),
        _ => Vec::new(),
    };
    app.overlay_entries = entries.len();
    app.overlay_selected = app
        .overlay_selected
        .min(app.overlay_entries.saturating_sub(1));
    let start = app.overlay_scroll.min(
        entries
            .len()
            .saturating_sub(area.height.saturating_sub(3) as usize),
    );
    for (slot, (label, hint)) in entries
        .iter()
        .skip(start)
        .take(area.height.saturating_sub(3) as usize)
        .enumerate()
    {
        let rect = Rect::new(area.x, area.y + 2 + slot as u16, area.width, 1);
        let selected = start + slot == app.overlay_selected;
        let style = if selected {
            p.selected(p.mint)
        } else {
            p.panel()
        };
        Block::new().style(style).render(rect, buf);
        let hint_width = (hint.len() + 2).min(area.width.saturating_sub(4) as usize) as u16;
        Paragraph::new(Line::from(Span::styled(label, style))).render(
            Rect::new(
                rect.x + 1,
                rect.y,
                rect.width.saturating_sub(hint_width + 1),
                1,
            ),
            buf,
        );
        Paragraph::new(Line::from(Span::styled(
            truncate(hint, hint_width.saturating_sub(1) as usize),
            p.muted(),
        )))
        .render(
            Rect::new(
                rect.right().saturating_sub(hint_width),
                rect.y,
                hint_width,
                1,
            ),
            buf,
        );
        let target = HitTarget::OverlayEntry {
            index: start + slot,
        };
        hits.push(HitArea {
            rect,
            target: target.clone(),
            layer: HitLayer::Overlay,
        });
        app.overlay_hit_targets.push(target);
    }
    let footer = match overlay {
        super::state::Overlay::Palette => "^/v select · enter run · esc close",
        super::state::Overlay::Search => "^/v select · enter open · esc close",
        _ => "^/v select · enter open · esc close",
    };
    let footer = if app.options.plain {
        footer.replace('·', "-")
    } else {
        footer.to_owned()
    };
    Paragraph::new(Line::from(Span::styled(footer, p.muted()))).render(
        Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1),
        buf,
    );
}

fn draw_help(app: &App, area: Rect, buf: &mut Buffer) {
    let p = app.palette;
    let header = Line::from(Span::styled(
        "navigation and commands",
        Style::new().fg(p.mint).add_modifier(Modifier::BOLD),
    ));
    Paragraph::new(header).render(Rect::new(area.x, area.y, area.width, 1), buf);

    let footer_rows = 2u16.min(area.height.saturating_sub(1));
    let body_rows = area.height.saturating_sub(1 + footer_rows).max(1) as usize;
    let columns = if area.width >= 64 { 2usize } else { 1usize };
    let column_width = area.width / columns as u16;
    for (index, entry) in super::commands::COMMANDS
        .iter()
        .take(body_rows * columns)
        .enumerate()
    {
        let column = index / body_rows;
        let row = index % body_rows;
        let label_width = column_width.saturating_sub(14) as usize;
        let label = truncate(entry.label, label_width);
        let shortcut = app
            .with_leader(entry.shortcut)
            .replace('↑', "^")
            .replace('↓', "v")
            .replace('·', "-");
        let rect = Rect::new(
            area.x + column as u16 * column_width,
            area.y + 1 + row as u16,
            column_width,
            1,
        );
        Paragraph::new(Line::from(vec![
            Span::styled(format!(" {label:<label_width$}"), p.panel()),
            Span::styled(shortcut, p.muted()),
        ]))
        .render(rect, buf);
    }

    let footer = vec![
        Line::from(Span::styled(
            "attached: esc/q and other keys go to the cli.",
            Style::new().fg(p.honey),
        )),
        Line::from(Span::styled(
            app.with_leader("global leader: {leader}. mouse and keyboard have parity."),
            p.muted(),
        )),
    ];
    Paragraph::new(footer).render(
        Rect::new(
            area.x,
            area.bottom().saturating_sub(footer_rows),
            area.width,
            footer_rows,
        ),
        buf,
    );
}

fn menu_rect(app: &App, area: Rect) -> Rect {
    let width = 46
        .min(area.width.saturating_sub(2))
        .max(1)
        .min(area.width.max(1));
    let height = (app.menu_commands.len() as u16 + 3)
        .min(area.height.saturating_sub(2))
        .max(1);
    let (x, y) = match app.menu_anchor {
        Some(anchor) => (
            anchor
                .x
                .saturating_add(1)
                .max(area.x)
                .min(area.right().saturating_sub(width)),
            anchor
                .y
                .saturating_add(1)
                .max(area.y)
                .min(area.bottom().saturating_sub(height)),
        ),
        None => (
            area.x + area.width.saturating_sub(width) / 2,
            area.y + area.height.saturating_sub(height) / 2,
        ),
    };
    Rect::new(x, y, width, height)
}

fn draw_menu(app: &mut App, area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>) {
    let p = app.palette;
    let commands = app.menu_commands.clone();
    let capacity = area.height.saturating_sub(1) as usize;
    let visible = commands.len().min(capacity);
    app.overlay_entries = visible;
    app.overlay_selected = app.overlay_selected.min(visible.saturating_sub(1));
    for (index, id) in commands.iter().take(visible).enumerate() {
        let entry = super::commands::command(*id);
        let rect = Rect::new(area.x, area.y + index as u16, area.width, 1);
        let style = if index == app.overlay_selected {
            p.selected(p.lavender)
        } else {
            p.panel()
        };
        let shortcut = app.with_leader(entry.shortcut);
        Paragraph::new(Line::from(vec![
            Span::styled(format!("  {}", entry.label), style),
            Span::raw("  "),
            Span::styled(shortcut, p.muted()),
        ]))
        .style(style)
        .render(rect, buf);
        let target = HitTarget::OverlayEntry { index };
        hits.push(HitArea {
            rect,
            target: target.clone(),
            layer: HitLayer::Overlay,
        });
        app.overlay_hit_targets.push(target);
    }
    Paragraph::new(Line::from(Span::styled(
        "esc closes · click or enter runs",
        p.muted(),
    )))
    .render(
        Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1),
        buf,
    );
}

fn app_menu_rect(area: Rect) -> Rect {
    let height = (super::commands::APP_MENU_COMMANDS.len() as u16 + 3)
        .min(area.height.saturating_sub(2))
        .max(1);
    let width = 44
        .min(area.width.saturating_sub(2))
        .max(1)
        .min(area.width.max(1));
    let x = 12.min(area.right().saturating_sub(width)).max(area.x);
    let y = area
        .y
        .saturating_add(1)
        .min(area.bottom().saturating_sub(height));
    Rect::new(x, y, width, height)
}

fn draw_app_menu(app: &mut App, area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>) {
    let p = app.palette;
    let entries = super::commands::APP_MENU_COMMANDS;
    let capacity = area.height.saturating_sub(1) as usize;
    let visible = entries.len().min(capacity);
    app.overlay_entries = visible;
    app.overlay_selected = app.overlay_selected.min(visible.saturating_sub(1));
    for (index, id) in entries.iter().take(visible).enumerate() {
        let entry = super::commands::command(*id);
        let rect = Rect::new(area.x, area.y + index as u16, area.width, 1);
        let primary = index == 0;
        let style = if index == app.overlay_selected {
            p.selected(if primary { p.mint } else { p.lavender })
        } else if primary {
            Style::new().fg(p.mint).add_modifier(Modifier::BOLD)
        } else {
            p.panel()
        };
        let marker = if app.options.unicode {
            if primary { "›" } else { " " }
        } else if primary {
            ">"
        } else {
            " "
        };
        let shortcut = app.with_leader(entry.shortcut);
        Paragraph::new(Line::from(vec![
            Span::styled(format!(" {marker} {}", entry.label), style),
            Span::raw("  "),
            Span::styled(shortcut, p.muted()),
        ]))
        .style(style)
        .render(rect, buf);
        let target = HitTarget::OverlayEntry { index };
        hits.push(HitArea {
            rect,
            target: target.clone(),
            layer: HitLayer::Overlay,
        });
        app.overlay_hit_targets.push(target);
    }
    let footer = if app.options.unicode {
        "^/v move · enter run · esc close"
    } else {
        "^/v move - enter run - esc close"
    };
    Paragraph::new(Line::from(Span::styled(footer, p.muted()))).render(
        Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1),
        buf,
    );
}

fn draw_close_hint(area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>, style: Style) {
    let label = " [esc close] ";
    let rect = Rect::new(
        area.x,
        area.bottom().saturating_sub(1),
        label.len() as u16,
        1,
    );
    Paragraph::new(Line::from(Span::styled(label, style))).render(rect, buf);
    hits.push(HitArea {
        rect,
        target: HitTarget::OverlayBackdrop,
        layer: HitLayer::Overlay,
    });
}

fn draw_settings(app: &mut App, area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>) {
    let p = app.palette;
    let config = app
        .settings_config_path
        .as_ref()
        .map(|path| path.display().to_string())
        .or_else(|| {
            crate::paths::config_dir().map(|dir| dir.join("config.toml").display().to_string())
        })
        .unwrap_or_else(|| "config directory unavailable".to_owned())
        .to_lowercase();
    let toggle_value = if app.auto_continue_on_limits {
        "on"
    } else {
        "off"
    };
    let toggle_color = if app.auto_continue_on_limits {
        p.mint
    } else {
        p.muted
    };
    let toggle_rect = Rect::new(area.x, area.y, area.width, 1);
    let target = HitTarget::OverlayEntry { index: 0 };
    app.overlay_hit_targets.push(target.clone());
    hits.push(HitArea {
        rect: toggle_rect,
        target,
        layer: HitLayer::Overlay,
    });
    let feedback = app.settings_feedback.clone().unwrap_or_else(|| {
        "enter or space toggles auto-continue and saves immediately.".to_owned()
    });
    let lines = vec![
        Line::from(vec![
            Span::styled(
                "▸ auto-continue on limits: ",
                Style::new().fg(p.ink).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                toggle_value,
                Style::new().fg(toggle_color).add_modifier(Modifier::BOLD),
            ),
            Span::styled("  [enter/space]", p.muted()),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("leader:      ", p.muted()),
            Span::styled(
                app.leader_label().to_owned(),
                Style::new().fg(p.mint).add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::styled("override:    ", p.muted()),
            Span::styled("SHEEPS_LEADER or [ui] leader", p.panel()),
        ]),
        Line::from(vec![
            Span::styled("config file: ", p.muted()),
            Span::styled(
                truncate(&config, area.width.saturating_sub(13) as usize),
                p.panel(),
            ),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            truncate(&feedback, area.width as usize),
            p.muted(),
        )),
    ];
    Paragraph::new(lines).render(
        Rect::new(area.x, area.y, area.width, area.height.saturating_sub(1)),
        buf,
    );
    draw_close_hint(area, buf, hits, p.muted());
}

fn draw_about(app: &App, area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>) {
    let p = app.palette;
    let lines = vec![
        Line::from(Span::styled(
            format!("sheeps {}", env!("CARGO_PKG_VERSION")),
            Style::new().fg(p.mint).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "a calm tui for watching and steering your herd.",
            p.panel(),
        )),
        Line::from(Span::styled(
            "runtime, terminal and store stay in separate crates.",
            p.muted(),
        )),
        Line::from(Span::styled("mouse and keyboard have parity.", p.muted())),
        Line::from(Span::styled(
            "docs: crates/sheeps/src/tui/README.md",
            p.muted(),
        )),
    ];
    Paragraph::new(lines).render(
        Rect::new(area.x, area.y, area.width, area.height.saturating_sub(1)),
        buf,
    );
    draw_close_hint(area, buf, hits, p.muted());
}

fn draw_approval(app: &App, area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>) {
    let p = app.palette;
    let approval = app.selected_bot().and_then(|bot| bot.approval.clone());
    let Some(approval) = approval else {
        Paragraph::new(Line::from(Span::styled("no pending approval.", p.muted())))
            .render(area, buf);
        return;
    };
    let lines = vec![
        Line::from(vec![
            Span::styled("action:      ", p.muted()),
            Span::styled(lower(&approval.action), p.panel()),
        ]),
        Line::from(vec![
            Span::styled("destination:   ", p.muted()),
            Span::styled(lower(&approval.destination), p.panel()),
        ]),
        Line::from(vec![
            Span::styled("payload:   ", p.muted()),
            Span::styled(
                truncate(
                    &lower(&approval.payload),
                    area.width.saturating_sub(12) as usize,
                ),
                p.panel(),
            ),
        ]),
        Line::from(vec![
            Span::styled("expires in: ", p.muted()),
            Span::styled(
                format!("{}s", approval.expires_in.as_secs()),
                Style::new().fg(p.honey),
            ),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "the cli screen is not the authority to approve. confirm the structured action above.",
            p.muted(),
        )),
    ];
    Paragraph::new(lines).render(
        Rect::new(area.x, area.y, area.width, area.height.saturating_sub(3)),
        buf,
    );
    let y = area.bottom().saturating_sub(2);
    for (x, label, target, color) in [
        (area.x, " [a approve] ", HitTarget::ApproveButton, p.honey),
        (
            area.x + 15,
            " [d reject] ",
            HitTarget::RejectButton,
            p.coral,
        ),
    ] {
        let rect = Rect::new(x, y, label.len() as u16, 1);
        Paragraph::new(Line::from(Span::styled(
            label,
            Style::new().fg(color).add_modifier(Modifier::BOLD),
        )))
        .render(rect, buf);
        hits.push(HitArea {
            rect,
            target,
            layer: HitLayer::Overlay,
        });
    }
}

fn draw_quit(app: &App, area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>) {
    let p = app.palette;
    let active = app
        .snapshot
        .bots
        .iter()
        .filter(|bot| {
            matches!(
                bot.status,
                BotStatus::Working | BotStatus::Blocked | BotStatus::Preparing
            )
        })
        .count();
    Paragraph::new(vec![
        Line::from(Span::styled(
            format!("{active} sheep have active work."),
            p.panel(),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "detach closes only this tui; the runtime and agents keep running.",
            p.muted(),
        )),
        Line::from(Span::styled(
            "quit stops the runtime and its agents. this cannot be undone.",
            Style::new().fg(p.honey),
        )),
    ])
    .render(
        Rect::new(area.x, area.y, area.width, area.height.saturating_sub(2)),
        buf,
    );
    let y = area.bottom().saturating_sub(1);
    let mut x = area.x;
    for (label, target, style) in [
        (" [d detach] ", HitTarget::Detach, p.selected(p.mint)),
        (
            " [q quit] ",
            HitTarget::Quit,
            Style::new().fg(p.honey).add_modifier(Modifier::BOLD),
        ),
        (" [esc continue] ", HitTarget::OverlayBackdrop, p.muted()),
    ] {
        let width = label.chars().count() as u16;
        let rect = Rect::new(x, y, width, 1);
        Paragraph::new(Line::from(Span::styled(label, style))).render(rect, buf);
        hits.push(HitArea {
            rect,
            target,
            layer: HitLayer::Overlay,
        });
        x = x.saturating_add(width).saturating_add(1);
    }
}

fn lower(value: &str) -> String {
    value.to_lowercase()
}

pub(super) fn truncate(value: &str, width: usize) -> String {
    if value.chars().count() <= width {
        return value.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut result: String = value
        .chars()
        .take(width.saturating_sub(3).min(width))
        .collect();
    let dots = width.saturating_sub(result.chars().count()).min(3);
    result.extend(std::iter::repeat_n('.', dots));
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::UnavailableRuntime;
    use crate::tui::app::TuiOptions;
    use crate::tui::commands::CommandId;
    use crate::tui::input::InputEvent;
    use crate::tui::runtime::MockRuntime;
    use crate::tui::state::{Mode, Overlay};
    use crate::tui::theme::ColorLevel;
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::{Terminal, backend::TestBackend};
    use std::time::{Duration, Instant};

    fn options() -> TuiOptions {
        TuiOptions {
            plain: true,
            unicode: false,
            animation: false,
            hour: Some(9),
            color_level: ColorLevel::NoColor,
        }
    }

    fn render(
        width: u16,
        height: u16,
        status: BotStatus,
        options: TuiOptions,
    ) -> (Terminal<TestBackend>, App) {
        let mut app = App::new(Box::new(MockRuntime::new()), options);
        let mut snapshot = app.snapshot.clone();
        snapshot.bots[0].status = status;
        snapshot.bots[0].seen = status != BotStatus::Done;
        snapshot.bots[0].approval =
            (status == BotStatus::Blocked).then(|| crate::tui::runtime::Approval {
                id: "apr_fixture_deploy".into(),
                action: "publish image sheeps:latest (fixture)".into(),
                destination: "ghcr.io / test environment".into(),
                payload: "{\"tag\":\"latest\",\"dry_run\":true}".into(),
                expires_in: Duration::from_secs(184),
            });
        app.snapshot = snapshot;
        app.select_first();
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                draw(&mut app, frame);
            })
            .unwrap();
        (terminal, app)
    }

    #[test]
    fn snapshots_cover_sizes_and_states() {
        for (width, height) in [(80, 24), (120, 32), (160, 40)] {
            for status in [
                BotStatus::Working,
                BotStatus::Blocked,
                BotStatus::Done,
                BotStatus::Idle,
                BotStatus::Unknown,
            ] {
                let options = TuiOptions {
                    plain: true,
                    unicode: false,
                    animation: false,
                    hour: Some(9),
                    color_level: ColorLevel::NoColor,
                };
                let (terminal, app) = render(width, height, status, options);
                let text = buffer_text(terminal.backend().buffer());
                assert!(text.contains("workspaces"));
                assert!(text.contains(status.label()));
                assert!(text.contains("good morning, mimosa"));
                assert!(text.contains("test terminal"));
                assert_eq!(app.mode, Mode::Navigate);
                assert_eq!(
                    sidebar_rows(&app)
                        .iter()
                        .filter(|row| matches!(
                            row,
                            SidebarRow::Bot { .. } | SidebarRow::PrivateChat { .. }
                        ))
                        .count(),
                    6
                );
                assert!(text.contains("private"));
            }
        }
        let options = TuiOptions {
            plain: true,
            unicode: false,
            animation: false,
            hour: Some(9),
            color_level: ColorLevel::NoColor,
        };
        let (terminal, _) = render(79, 24, BotStatus::Working, options);
        let text = buffer_text(terminal.backend().buffer());
        assert!(
            !text.contains("private"),
            "sidebar must be hidden below 80 columns"
        );
    }

    #[test]
    fn header_does_not_compress_terminal_at_80x24() {
        let options = TuiOptions {
            plain: true,
            unicode: false,
            animation: false,
            hour: Some(9),
            color_level: ColorLevel::NoColor,
        };
        let (_, app) = render(80, 24, BotStatus::Working, options);
        assert!(
            app.terminal_size.0 >= 12,
            "terminal had {} lines",
            app.terminal_size.0
        );
    }

    #[test]
    fn terminal_preserves_ansi_cursor_and_scrollback() {
        let options = TuiOptions {
            plain: true,
            unicode: false,
            animation: false,
            hour: Some(9),
            color_level: ColorLevel::NoColor,
        };
        let (mut terminal, mut app) = render(120, 32, BotStatus::Working, options);
        let bot_id = app.selected_bot_id.unwrap();
        let _ = app.runtime.send_input(
            bot_id,
            b"\x1b[31mRED\x1b[0m\r\n\x1b[?1049l\x1b[2J\x1b[HALT\r\nline2".to_vec(),
        );
        app.poll_runtime();
        for _ in 0..30 {
            app.runtime
                .send_input(bot_id, b"\r\nscroll".to_vec())
                .unwrap();
        }
        app.poll_runtime();
        app.execute(CommandId::ScrollUp);
        terminal
            .draw(|frame| {
                draw(&mut app, frame);
            })
            .unwrap();
        let text = buffer_text(terminal.backend().buffer());
        assert!(text.contains("scroll"));
        assert!(text.contains("new"));
    }
    #[test]
    fn blocked_exposes_action_and_payload_in_overlay() {
        let options = TuiOptions {
            plain: true,
            unicode: false,
            animation: false,
            hour: Some(9),
            color_level: ColorLevel::NoColor,
        };
        let (mut terminal, mut app) = render(120, 32, BotStatus::Blocked, options);
        app.open_overlay(Overlay::Approval);
        terminal
            .draw(|frame| {
                draw(&mut app, frame);
            })
            .unwrap();
        let text = buffer_text(terminal.backend().buffer());
        assert!(text.contains("publish image"));
        assert!(text.contains("dry_run"));
        assert!(text.contains("expires in"));
    }

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn hit_center(rect: Rect) -> Position {
        Position::new(rect.x + rect.width / 2, rect.y + rect.height / 2)
    }

    #[test]
    fn mouse_click_selects_sheep_from_drawn_hit_map() {
        let (_, mut app) = render(120, 32, BotStatus::Working, options());
        let selected = app.selected_bot_id;
        let (id, position) = app
            .hits
            .areas()
            .iter()
            .find_map(|area| match &area.target {
                HitTarget::Bot { id } => {
                    let raw = id.strip_prefix("dm:").unwrap_or(id);
                    let is_selected = selected.is_some_and(|selected| selected.to_string() == raw);
                    (!is_selected).then(|| (raw.to_owned(), hit_center(area.rect)))
                }
                _ => None,
            })
            .expect("another sheep row is visible");
        app.handle_event(
            InputEvent::Mouse(mouse(
                MouseEventKind::Down(MouseButton::Left),
                position.x,
                position.y,
            )),
            Instant::now(),
        );
        assert_eq!(app.selected_bot().map(|bot| bot.id.to_string()), Some(id));
        assert_eq!(app.mode, Mode::Navigate);
    }

    #[test]
    fn right_click_opens_context_menu_for_every_visible_kind() {
        let (_, mut app) = render(120, 32, BotStatus::Blocked, options());
        let wanted: [fn(&HitTarget) -> bool; 4] = [
            |target| matches!(target, HitTarget::Workspace { .. }),
            |target| matches!(target, HitTarget::Thread { .. }),
            |target| matches!(target, HitTarget::Bot { .. }),
            |target| matches!(target, HitTarget::Terminal),
        ];
        for matcher in wanted {
            let (target, position) = app
                .hits
                .areas()
                .iter()
                .find_map(|area| {
                    matcher(&area.target).then(|| (area.target.clone(), hit_center(area.rect)))
                })
                .expect("visible target");
            app.handle_event(
                InputEvent::Mouse(mouse(
                    MouseEventKind::Down(MouseButton::Right),
                    position.x,
                    position.y,
                )),
                Instant::now(),
            );
            assert_eq!(app.overlay, Overlay::Menu);
            assert!(!app.menu_commands.is_empty());
            assert_eq!(app.menu_anchor, Some(position));
            assert!(app.menu_commands.iter().any(|id| match target {
                HitTarget::Workspace { .. } => *id == CommandId::ToggleWorkspace,
                HitTarget::Thread { .. } => *id == CommandId::ToggleThread,
                HitTarget::Bot { .. } => *id == CommandId::Open,
                HitTarget::Terminal => *id == CommandId::ScrollUp,
                _ => false,
            }));
            app.close_overlay();
        }
    }

    #[test]
    fn context_menu_keeps_the_frame_behind_visible() {
        let (mut terminal, mut app) = render(120, 32, BotStatus::Working, options());
        let before = buffer_text(terminal.backend().buffer());
        assert!(before.contains("sheeps"));
        let terminal_position = app
            .hits
            .areas()
            .iter()
            .find(|area| area.target == HitTarget::Terminal)
            .map(|area| hit_center(area.rect))
            .expect("terminal area");
        app.open_context_menu(Some(HitTarget::Terminal), terminal_position);
        terminal
            .draw(|frame| {
                draw(&mut app, frame);
            })
            .unwrap();
        let after = buffer_text(terminal.backend().buffer());
        assert!(after.contains("terminal menu"));
        assert!(
            after.contains("sheeps"),
            "the header stays visible behind the menu card"
        );
    }

    #[test]
    fn context_menu_entries_are_clickable() {
        let (mut terminal, mut app) = render(120, 32, BotStatus::Working, options());
        let terminal_position = app
            .hits
            .areas()
            .iter()
            .find(|area| area.target == HitTarget::Terminal)
            .map(|area| hit_center(area.rect))
            .expect("terminal area");
        app.handle_event(
            InputEvent::Mouse(mouse(
                MouseEventKind::Down(MouseButton::Right),
                terminal_position.x,
                terminal_position.y,
            )),
            Instant::now(),
        );
        terminal
            .draw(|frame| {
                draw(&mut app, frame);
            })
            .unwrap();
        let entry = app
            .hits
            .areas()
            .iter()
            .find(|area| matches!(&area.target, HitTarget::OverlayEntry { index: 0 }))
            .map(|area| hit_center(area.rect))
            .expect("first menu entry is a hit area");
        app.handle_event(
            InputEvent::Mouse(mouse(
                MouseEventKind::Down(MouseButton::Left),
                entry.x,
                entry.y,
            )),
            Instant::now(),
        );
        assert_eq!(app.overlay, Overlay::None);
        assert_eq!(app.mode, Mode::Attach);
    }

    #[test]
    fn top_menu_button_opens_a_clickable_app_menu() {
        let (mut terminal, mut app) = render(120, 32, BotStatus::Working, options());
        let button = app
            .hits
            .areas()
            .iter()
            .find(|area| area.target == HitTarget::AppMenu)
            .map(|area| hit_center(area.rect))
            .expect("the top menu button is a hit area");
        app.handle_event(
            InputEvent::Mouse(mouse(
                MouseEventKind::Down(MouseButton::Left),
                button.x,
                button.y,
            )),
            Instant::now(),
        );
        assert_eq!(app.overlay, Overlay::AppMenu);
        terminal
            .draw(|frame| {
                draw(&mut app, frame);
            })
            .unwrap();
        let first = app
            .hits
            .areas()
            .iter()
            .find(|area| matches!(&area.target, HitTarget::OverlayEntry { index: 0 }))
            .map(|area| hit_center(area.rect))
            .expect("the first menu entry is a hit area");
        app.handle_event(
            InputEvent::Mouse(mouse(
                MouseEventKind::Down(MouseButton::Left),
                first.x,
                first.y,
            )),
            Instant::now(),
        );
        assert_eq!(
            app.exit,
            Some(crate::tui::state::ExitAction::Detach),
            "the first entry detaches without stopping the runtime"
        );
    }

    #[test]
    fn divider_drags_with_pointer_and_sidebar_controls_are_hit_areas() {
        let (_, mut app) = render(120, 32, BotStatus::Working, options());
        let targets: Vec<_> = app
            .hits
            .areas()
            .iter()
            .map(|area| area.target.clone())
            .collect();
        assert!(targets.contains(&HitTarget::Palette));
        assert!(targets.contains(&HitTarget::Search));
        assert!(targets.contains(&HitTarget::SidebarDivider));
        assert!(targets.contains(&HitTarget::AttachButton));
        let divider = app
            .hits
            .areas()
            .iter()
            .find(|area| area.target == HitTarget::SidebarDivider)
            .map(|area| area.rect)
            .expect("divider area");
        let before = app.sidebar_width;
        let position = hit_center(divider);
        app.handle_event(
            InputEvent::Mouse(mouse(
                MouseEventKind::Down(MouseButton::Left),
                position.x,
                position.y,
            )),
            Instant::now(),
        );
        app.handle_event(
            InputEvent::Mouse(mouse(
                MouseEventKind::Drag(MouseButton::Left),
                position.x + 4,
                position.y,
            )),
            Instant::now(),
        );
        assert!(app.sidebar_width > before);
    }

    #[test]
    fn right_click_on_empty_state_opens_background_menu() {
        let mut app = App::new(
            Box::new(UnavailableRuntime::new(
                "sheeps-herdr adapter not connected yet",
            )),
            options(),
        );
        app.handle_event(
            InputEvent::Mouse(mouse(MouseEventKind::Down(MouseButton::Right), 60, 20)),
            Instant::now(),
        );
        assert_eq!(app.overlay, Overlay::Menu);
        assert!(app.menu_commands.contains(&CommandId::Help));
    }

    #[test]
    fn help_and_status_render_the_configured_leader() {
        let mut app = App::new(Box::new(MockRuntime::new()), options());
        app.leader = crate::tui::leader::Leader::parse("ctrl+b").expect("valid leader");
        app.open_overlay(Overlay::Help);
        let mut terminal = Terminal::new(TestBackend::new(120, 32)).unwrap();
        terminal
            .draw(|frame| {
                draw(&mut app, frame);
            })
            .unwrap();
        let text = buffer_text(terminal.backend().buffer());
        assert!(text.contains("ctrl+b"));
        assert!(!text.contains("ctrl+space"));
    }

    #[test]
    fn every_visible_tui_text_stays_lowercase() {
        for unicode in [false, true] {
            let options = TuiOptions {
                plain: !unicode,
                unicode,
                animation: false,
                hour: Some(9),
                color_level: ColorLevel::NoColor,
            };
            for status in [
                BotStatus::Working,
                BotStatus::Blocked,
                BotStatus::Done,
                BotStatus::Idle,
                BotStatus::Failed,
                BotStatus::Preparing,
                BotStatus::Unknown,
            ] {
                let (mut terminal, mut app) = render(120, 32, status, options.clone());
                for overlay in [
                    Overlay::None,
                    Overlay::Palette,
                    Overlay::Search,
                    Overlay::Goto,
                    Overlay::Help,
                    Overlay::Menu,
                    Overlay::AppMenu,
                    Overlay::Approval,
                    Overlay::Quit,
                    Overlay::Settings,
                    Overlay::About,
                    Overlay::Integrations,
                ] {
                    if overlay == Overlay::None {
                        app.close_overlay();
                    } else {
                        app.open_overlay(overlay);
                    }
                    let mut rendered = Rendered::default();
                    terminal
                        .draw(|frame| {
                            rendered = draw(&mut app, frame);
                        })
                        .unwrap();
                    let text = chrome_text(terminal.backend().buffer(), rendered.terminal_inner);
                    assert_no_uppercase(
                        &text,
                        &format!("state {status:?} with overlay {overlay:?}"),
                    );
                }
            }
        }

        let mut app = App::new(
            Box::new(UnavailableRuntime::new(
                "sheeps-herdr adapter not connected yet",
            )),
            options(),
        );
        let mut terminal = Terminal::new(TestBackend::new(120, 32)).unwrap();
        terminal
            .draw(|frame| {
                draw(&mut app, frame);
            })
            .unwrap();
        let text = buffer_text(terminal.backend().buffer());
        assert_no_uppercase(&text, "empty state");
        assert!(text.contains("bento"), "default mascot must be bento");
        assert!(text.contains("foreman"));
    }

    #[test]
    fn plain_removes_unicode_ornaments() {
        let options = TuiOptions {
            plain: true,
            unicode: false,
            animation: false,
            hour: Some(9),
            color_level: ColorLevel::NoColor,
        };
        let (terminal, _) = render(120, 32, BotStatus::Unknown, options);
        let text = buffer_text(terminal.backend().buffer());
        assert!(!text.chars().any(|ch| matches!(
            ch,
            '●' | '✓'
                | '×'
                | '◌'
                | '▾'
                | '▸'
                | '◈'
                | '▣'
                | '·'
                | '…'
                | '↵'
                | '↑'
                | '↓'
                | '╭'
                | '╮'
                | '╰'
                | '╯'
        )));
    }

    #[test]
    fn panels_and_overlays_use_square_borders() {
        for unicode in [false, true] {
            let options = TuiOptions {
                plain: !unicode,
                unicode,
                animation: false,
                hour: Some(9),
                color_level: ColorLevel::NoColor,
            };
            let (mut terminal, mut app) = render(120, 32, BotStatus::Working, options);
            app.open_overlay(Overlay::Help);
            terminal
                .draw(|frame| {
                    draw(&mut app, frame);
                })
                .unwrap();
            let text = buffer_text(terminal.backend().buffer());
            for corner in ['╭', '╮', '╰', '╯'] {
                assert!(
                    !text.contains(corner),
                    "rounded border must not appear (unicode={unicode})"
                );
            }
            assert!(
                text.contains('┌'),
                "panels must use square corners (unicode={unicode})"
            );
        }
    }

    #[test]
    fn no_color_does_not_use_rgb() {
        let options = TuiOptions {
            plain: true,
            unicode: false,
            animation: false,
            hour: Some(9),
            color_level: ColorLevel::NoColor,
        };
        let (terminal, _) = render(120, 32, BotStatus::Working, options);
        for cell in terminal.backend().buffer().content.iter() {
            let _ = cell;
            assert!(!matches!(cell.fg, ratatui::style::Color::Rgb(..)));
            assert!(!matches!(cell.bg, ratatui::style::Color::Rgb(..)));
        }
    }

    #[test]
    fn empty_state_does_not_expose_demo_data() {
        let mut app = App::new(
            Box::new(UnavailableRuntime::new(
                "sheeps-herdr adapter not connected yet",
            )),
            options(),
        );
        assert!(app.snapshot.bots.is_empty());
        assert_eq!(app.snapshot.connection, ConnectionState::Unavailable);
        assert!(app.selected_bot_id.is_none());
        assert_eq!(
            sidebar_rows(&app)
                .iter()
                .filter(|row| matches!(row, SidebarRow::Bot { .. }))
                .count(),
            0
        );
        let mut terminal = Terminal::new(TestBackend::new(120, 32)).unwrap();
        terminal
            .draw(|frame| {
                draw(&mut app, frame);
            })
            .unwrap();
        let text = buffer_text(terminal.backend().buffer());
        assert!(text.contains("no bots connected"));
        assert!(text.contains("sheeps-herdr adapter not connected yet"));
        for fake in [
            "Mimosa",
            "Pudim",
            "cargo test",
            "terminal mock",
            "test terminal",
            "working",
        ] {
            assert!(
                !text.contains(fake),
                "empty state must not contain fictitious data: {fake}"
            );
        }
    }

    #[test]
    fn sidebar_respects_limits_and_responsive_fallback() {
        assert_eq!(sidebar_width_for(79, 28, true), 0);
        assert_eq!(sidebar_width_for(80, 28, true), 28);
        // At 80 columns the main area keeps at least 48 columns.
        assert_eq!(sidebar_width_for(80, 99, true), 32);
        assert_eq!(sidebar_width_for(120, 1, true), SIDEBAR_MIN_WIDTH);
        assert_eq!(sidebar_width_for(120, 999, true), SIDEBAR_MAX_WIDTH);
        assert_eq!(sidebar_width_for(120, 28, false), 0);
    }

    #[test]
    fn divider_adjusts_width_and_republishes_hit_area() {
        fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
            MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            }
        }

        let (mut terminal, mut app) = render(120, 32, BotStatus::Working, options());
        let divider = app
            .hits
            .areas()
            .iter()
            .find(|area| area.target == HitTarget::SidebarDivider)
            .expect("divider published")
            .rect;
        assert_eq!(divider.x, app.sidebar_width - 1);
        let row = divider.y + 1;
        let start = Instant::now();
        app.handle_event(
            InputEvent::Mouse(mouse(
                MouseEventKind::Down(MouseButton::Left),
                divider.x,
                row,
            )),
            start,
        );
        app.handle_event(
            InputEvent::Mouse(mouse(MouseEventKind::Drag(MouseButton::Left), 35, row)),
            start + Duration::from_millis(20),
        );
        assert_eq!(app.sidebar_width, 36);
        terminal
            .draw(|frame| {
                draw(&mut app, frame);
            })
            .unwrap();
        let moved = app
            .hits
            .areas()
            .iter()
            .find(|area| area.target == HitTarget::SidebarDivider)
            .expect("divider republished")
            .rect;
        assert_eq!(moved.x, 35);

        app.handle_event(
            InputEvent::Mouse(mouse(MouseEventKind::Down(MouseButton::Left), 35, row)),
            start,
        );
        app.handle_event(
            InputEvent::Mouse(mouse(MouseEventKind::Drag(MouseButton::Left), 200, row)),
            start + Duration::from_millis(20),
        );
        assert_eq!(app.sidebar_width, SIDEBAR_MAX_WIDTH);

        terminal
            .draw(|frame| {
                draw(&mut app, frame);
            })
            .unwrap();
        app.handle_event(
            InputEvent::Mouse(mouse(
                MouseEventKind::Down(MouseButton::Left),
                SIDEBAR_MAX_WIDTH - 1,
                row,
            )),
            start,
        );
        app.handle_event(
            InputEvent::Mouse(mouse(MouseEventKind::Drag(MouseButton::Left), 1, row)),
            start + Duration::from_millis(20),
        );
        assert_eq!(app.sidebar_width, SIDEBAR_MIN_WIDTH);
    }

    #[test]
    fn resize_recalcula_hit_areas() {
        let (_, mut app) = render(120, 32, BotStatus::Working, options());
        assert!(
            app.hits
                .areas()
                .iter()
                .any(|area| area.target == HitTarget::SidebarDivider)
        );
        app.handle_event(InputEvent::Resize, Instant::now());
        let mut small = Terminal::new(TestBackend::new(79, 24)).unwrap();
        small
            .draw(|frame| {
                draw(&mut app, frame);
            })
            .unwrap();
        assert_eq!(app.last_body_width, 79);
        assert!(
            app.hits
                .areas()
                .iter()
                .all(|area| area.target != HitTarget::SidebarDivider),
            "hidden sidebar must not leave an old hit area"
        );
    }

    fn buffer_text(buffer: &Buffer) -> String {
        buffer
            .content
            .chunks(buffer.area.width as usize)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Frame text, without the embedded terminal content: the output of a
    /// real CLI is not part of the TUI's lowercase contract.
    fn chrome_text(buffer: &Buffer, terminal: Rect) -> String {
        let mut text = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                let position = Position::new(x, y);
                if terminal.width > 0 && terminal.contains(position) {
                    text.push(' ');
                } else {
                    text.push_str(buffer[(x, y)].symbol());
                }
            }
            text.push('\n');
        }
        text
    }

    fn assert_no_uppercase(text: &str, context: &str) {
        let offending = text
            .lines()
            .find(|line| line.chars().any(char::is_uppercase));
        assert!(
            offending.is_none(),
            "{context}: visible text must be lowercase; found {offending:?}"
        );
    }
}
