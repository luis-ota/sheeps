//! Renderização Ratatui da TUI: pastos, header, terminal VT e sobreposições.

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
    draw_top(app, top, frame.buffer_mut());
    draw_status(app, status, frame.buffer_mut());

    let sidebar_visible = area.width >= 80 && app.sidebar_visible;
    let sidebar_width = if area.width >= 140 { 34 } else { 28 };
    let [sidebar, main] = if sidebar_visible {
        Layout::horizontal([Constraint::Length(sidebar_width), Constraint::Min(1)]).areas(body)
    } else {
        let [main] = Layout::horizontal([Constraint::Min(1)]).areas(body);
        [Rect::default(), main]
    };
    let mut hits = Vec::new();
    if sidebar_visible {
        draw_sidebar(app, sidebar, frame.buffer_mut(), &mut hits);
        app.last_sidebar_width = sidebar.width;
    }
    let terminal = draw_main(app, main, frame.buffer_mut(), &mut hits);
    draw_overlay(app, area, frame.buffer_mut(), &mut hits);
    app.hits.publish(hits);
    terminal
}

fn draw_top(app: &App, area: Rect, buf: &mut Buffer) {
    let p = app.palette;
    let mode = match app.mode {
        super::state::Mode::Navigate => "navegar",
        super::state::Mode::Observe => "observar",
        super::state::Mode::Attach => "anexar",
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
        Span::styled(mode, p.muted()),
    ]);
    Paragraph::new(left).render(area, buf);
    let connection_color = match app.snapshot.connection {
        ConnectionState::Connected => p.mint,
        ConnectionState::Reconnecting => p.honey,
        ConnectionState::LostEvents => p.coral,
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
        Span::styled("[Ctrl+K]", p.muted()),
    ]);
    let width = right.width().min(area.width.saturating_sub(14) as usize) as u16;
    Paragraph::new(right).render(
        Rect::new(area.right().saturating_sub(width), area.y, width, 1),
        buf,
    );
}

fn draw_status(app: &App, area: Rect, buf: &mut Buffer) {
    let p = app.palette;
    let message = if let Some(message) = &app.toast {
        message.as_str()
    } else if app.mode == super::state::Mode::Attach {
        "Ctrl+B comandos · Esc/q vão ao CLI · Ctrl+B Esc desanexa"
    } else if app.snapshot.connection != ConnectionState::Connected {
        "Conexão instável · r tentar novamente · estados desconhecidos não são sucesso"
    } else {
        "↑↓ mover · Enter abrir · a anexar · / buscar · ? ajuda · Ctrl+B comandos"
    };
    let message = if app.options.unicode {
        message.to_owned()
    } else {
        message
            .replace('↑', "^")
            .replace('↓', "v")
            .replace('·', "-")
            .replace('…', "...")
    };
    let line = Line::from(vec![
        Span::styled(" ", p.base()),
        Span::styled(message, p.muted()),
    ]);
    Paragraph::new(line).render(area, buf);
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
    let [search, list] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(inner);
    let search_style = if app.overlay == super::state::Overlay::Search {
        p.selected(p.mint)
    } else {
        p.muted()
    };
    let prompt = if app.search_query.is_empty() {
        "/ buscar ovelhas".to_owned()
    } else {
        format!("/ {}", app.search_query)
    };
    Paragraph::new(Line::from(Span::styled(prompt, search_style))).render(search, buf);
    hits.push(HitArea {
        rect: search,
        target: HitTarget::Search,
        layer: HitLayer::Main,
    });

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
                Span::styled(truncate(&bot.name, 14), Style::new().fg(p.ink)),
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
                        "  PASTOS"
                    } else {
                        "  WORKSPACES"
                    }
                }
                SidebarSection::Private => {
                    if unicode {
                        "  PRIVADOS"
                    } else {
                        "  PRIVATE"
                    }
                }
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
                    truncate(&workspace.name, 18),
                    Style::new().fg(p.ink).add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(truncate(&workspace.path, 10), p.muted()),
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
                    format!("{} {prefix} {} ", arrow(value.expanded), value.name),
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
                Span::styled(truncate(&bot.name, name_width), Style::new().fg(p.ink)),
                Span::raw(if bot.unread && !bot.seen {
                    if unicode { " •" } else { " *" }
                } else {
                    "  "
                }),
                Span::styled(truncate(&bot.task, 10), p.muted()),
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
    let p = app.palette;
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
        Paragraph::new(vec![
            Line::from(Span::styled(
                "Nenhuma ovelha selecionada",
                p.selected(p.mint),
            )),
            Line::from(""),
            Line::from(Span::styled(
                "Use ↑/↓ ou clique na sidebar para escolher um bot.",
                p.muted(),
            )),
        ])
        .render(area, buf);
        Rendered {
            terminal_inner: Rect::default(),
            terminal_origin: Rect::default(),
            cursor: None,
        }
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
        format!(" {} · {} ", bot.name, bot.provider)
    } else {
        format!(" {} - {} ", bot.name, bot.provider)
    };
    let border_type = if app.options.unicode {
        BorderType::Rounded
    } else {
        BorderType::Plain
    };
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
    SheepFace::new(p, bot.accessory, app.options.unicode).render(
        Rect::new(face.x + 1, face.y, 8, face.height.min(inner.height)),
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
            "{} · {} · run {run} · {duration} · ${:.2}",
            bot.provider, bot.workspace, bot.cost_usd
        )
    } else {
        format!(
            "{} - {} - run {run} - {duration} - ${:.2}",
            bot.provider, bot.workspace, bot.cost_usd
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
            format!("{greeting}, {}.", bot.name),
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
                truncate(&bot.task, inner.width.saturating_sub(24) as usize),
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
    if bot.status == BotStatus::Blocked {
        let rect = Rect::new(area.right().saturating_sub(12), area.y, 11, 1);
        let button = if app.overlay == super::state::Overlay::Approval {
            p.selected(p.honey)
        } else {
            Style::new().fg(p.honey).add_modifier(Modifier::BOLD)
        };
        Paragraph::new(Line::from(Span::styled(" [ aprovar ] ", button))).render(rect, buf);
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
            "Terminal sem espaço — redimensione a janela.",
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
        super::state::Mode::Attach => "ANEXADO",
        super::state::Mode::Observe => "OBSERVAR",
        super::state::Mode::Navigate => "CLI",
    };
    let title = if app.options.unicode {
        format!(" {} · {mode_label} ", bot.name)
    } else {
        format!(" {} - {mode_label} ", bot.name)
    };
    let border_style = if app.mode == super::state::Mode::Attach {
        Style::new().fg(p.mint)
    } else {
        Style::new().fg(p.border)
    };
    let border_type = if app.options.unicode {
        BorderType::Rounded
    } else {
        BorderType::Plain
    };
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
            Line::from(Span::styled("Nenhum terminal ativo", p.selected(p.mint))),
            Line::from(Span::styled(
                "Pressione Enter ou “Anexar” para abrir o CLI mock.",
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
    for y in 0..viewport_rows {
        for x in 0..inner.width.min(cols) {
            let Some(cell) = screen.cell(y, x) else {
                continue;
            };
            // Uma célula continuadora de caractere largo herda o símbolo do
            // início; escrever apenas " " preserva o alinhamento sem duplicar.
            if cell.is_wide_continuation() {
                if let Some(target_cell) = buf.cell_mut(Position::new(inner.x + x, inner.y + y)) {
                    target_cell.set_symbol(" ");
                    target_cell.set_style(Style::new().fg(p.ink).bg(p.panel));
                }
                continue;
            }
            let mut style = Style::new()
                .fg(p.vt_color(cell.fgcolor(), p.ink))
                .bg(p.vt_color(cell.bgcolor(), p.panel));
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
            format!(" ↓ {} novas ", app.terminal_scroll)
        } else {
            format!(" v {} novas ", app.terminal_scroll)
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
    let items = if bot.status == BotStatus::Blocked {
        vec![
            (" [aprovar] ", HitTarget::ApproveButton, p.honey),
            (" [recusar] ", HitTarget::RejectButton, p.coral),
            (" [observar] ", HitTarget::ObserveButton, p.mint),
        ]
    } else {
        vec![
            (" [observar] ", HitTarget::ObserveButton, p.mint),
            (
                if attached {
                    " [desanexar] "
                } else {
                    " [anexar] "
                },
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
    hits.push(HitArea {
        rect: area,
        target: HitTarget::OverlayBackdrop,
        layer: HitLayer::Overlay,
    });
    Clear.render(area, buf);
    Block::new()
        .style(Style::new().bg(p.pasture))
        .render(area, buf);
    let width = if area.width >= 100 {
        76
    } else {
        area.width.saturating_sub(4)
    };
    let height = match overlay {
        Overlay::Help => 20.min(area.height.saturating_sub(2)),
        Overlay::Approval => 14.min(area.height.saturating_sub(2)),
        Overlay::Quit => 8.min(area.height.saturating_sub(2)),
        _ => 18.min(area.height.saturating_sub(2)),
    };
    let rect = Rect::new(
        (area.width.saturating_sub(width)) / 2,
        (area.height.saturating_sub(height)) / 2,
        width,
        height,
    );
    let plain = app.options.plain;
    let (title, accent) = match overlay {
        Overlay::Palette => ("Paleta de comandos", p.mint),
        Overlay::Search => ("Buscar ovelhas", p.mint),
        Overlay::Goto => ("Ir para ovelha", p.mint),
        Overlay::Help => (
            if app.options.unicode {
                "Ajuda · teclado e mouse"
            } else {
                "Ajuda - teclado e mouse"
            },
            p.lavender,
        ),
        Overlay::Menu => ("Menu de contexto", p.lavender),
        Overlay::Approval => (
            if app.options.unicode {
                "Aprovação necessária"
            } else {
                "Aprovacao necessaria"
            },
            p.honey,
        ),
        Overlay::Quit => ("Sair do Sheeps?", p.honey),
        Overlay::None => ("", p.mint),
    };
    let border_type = if plain {
        BorderType::Plain
    } else {
        BorderType::Rounded
    };
    Block::default()
        .borders(Borders::ALL)
        .border_type(border_type)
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
        Overlay::Approval => draw_approval(app, inner, buf, hits),
        Overlay::Quit => draw_quit(app, inner, buf, hits),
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
    let (prompt, accent) = if app.options.plain {
        (format!("/ {query}_"), p.mint)
    } else {
        (format!("› {query}▌"), p.mint)
    };
    Paragraph::new(Line::from(Span::styled(prompt, p.selected(accent))))
        .render(Rect::new(area.x, area.y, area.width, 1), buf);
    let entries: Vec<(String, String)> = match overlay {
        super::state::Overlay::Palette => super::commands::COMMANDS
            .iter()
            .filter(|entry| entry.label.to_lowercase().contains(&query.to_lowercase()))
            .map(|entry| (entry.label.into(), entry.shortcut.into()))
            .collect(),
        super::state::Overlay::Goto => app
            .snapshot
            .bots
            .iter()
            .filter(|bot| bot.name.to_lowercase().contains(&query.to_lowercase()))
            .map(|bot| (bot.name.clone(), bot.status.label().into()))
            .collect(),
        super::state::Overlay::Search => app
            .snapshot
            .bots
            .iter()
            .filter(|bot| app.matches(bot))
            .map(|bot| (bot.name.clone(), bot.task.clone()))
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
        super::state::Overlay::Palette => "^/v selecionar · Enter executar · Esc fechar",
        super::state::Overlay::Search => "^/v selecionar · Enter abrir · Esc fechar",
        _ => "^/v selecionar · Enter abrir · Esc fechar",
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
    let mut lines = vec![Line::from(Span::styled(
        if app.options.unicode {
            "Navegação"
        } else {
            "Navegacao"
        },
        Style::new().fg(p.mint).add_modifier(Modifier::BOLD),
    ))];
    for entry in super::commands::COMMANDS.iter().take(13) {
        let line = Line::from(vec![
            Span::styled(
                format!("{:<28}", entry.label.replace('↑', "^").replace('↓', "v")),
                p.panel(),
            ),
            Span::styled(
                entry.shortcut.replace('↑', "^").replace('↓', "v"),
                p.muted(),
            ),
        ]);
        lines.push(line);
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "Anexado: Esc/q e demais teclas vao ao CLI.",
        Style::new().fg(p.honey),
    )));
    lines.push(Line::from(Span::styled(
        "Prefixo global: Ctrl+B. Mouse e teclado tem paridade.",
        p.muted(),
    )));
    let visible = lines
        .into_iter()
        .take(area.height as usize)
        .collect::<Vec<_>>();
    Paragraph::new(visible).render(area, buf);
}

fn draw_menu(app: &mut App, area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>) {
    let p = app.palette;
    app.overlay_entries = super::commands::MENU_COMMANDS.len();
    app.overlay_selected = app
        .overlay_selected
        .min(app.overlay_entries.saturating_sub(1));
    for (index, id) in super::commands::MENU_COMMANDS.iter().enumerate() {
        let entry = super::commands::command(*id);
        let rect = Rect::new(area.x, area.y + index as u16, area.width, 1);
        let style = if index == app.overlay_selected {
            p.selected(p.lavender)
        } else {
            p.panel()
        };
        Paragraph::new(Line::from(vec![
            Span::styled(format!("  {}", entry.label), style),
            Span::raw("  "),
            Span::styled(entry.shortcut, p.muted()),
        ]))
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
        "Esc fecha · use o registro único de comandos",
        p.muted(),
    )))
    .render(
        Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1),
        buf,
    );
}

fn draw_approval(app: &App, area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>) {
    let p = app.palette;
    let approval = app
        .selected_bot()
        .and_then(|bot| super::runtime::Approval::for_status(bot.status));
    let Some(approval) = approval else {
        Paragraph::new(Line::from(Span::styled(
            "Nenhuma aprovação pendente.",
            p.muted(),
        )))
        .render(area, buf);
        return;
    };
    let lines = vec![
        Line::from(vec![
            Span::styled("Ação:      ", p.muted()),
            Span::styled(&approval.action, p.panel()),
        ]),
        Line::from(vec![
            Span::styled("Destino:   ", p.muted()),
            Span::styled(&approval.destination, p.panel()),
        ]),
        Line::from(vec![
            Span::styled("Payload:   ", p.muted()),
            Span::styled(
                truncate(&approval.payload, area.width.saturating_sub(12) as usize),
                p.panel(),
            ),
        ]),
        Line::from(vec![
            Span::styled("Expira em: ", p.muted()),
            Span::styled(
                format!("{}s", approval.expires_in.as_secs()),
                Style::new().fg(p.honey),
            ),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "A tela do CLI não é autoridade para aprovar. Confirme a ação estruturada acima.",
            p.muted(),
        )),
    ];
    Paragraph::new(lines).render(
        Rect::new(area.x, area.y, area.width, area.height.saturating_sub(3)),
        buf,
    );
    let y = area.bottom().saturating_sub(2);
    for (x, label, target, color) in [
        (area.x, " [a aprovar] ", HitTarget::ApproveButton, p.honey),
        (
            area.x + 15,
            " [d recusar] ",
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
            format!("Há {active} ovelha(s) com trabalho ativo."),
            p.panel(),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "Sair não encerra os runs; eles continuam no runtime.",
            p.muted(),
        )),
    ])
    .render(
        Rect::new(area.x, area.y, area.width, area.height.saturating_sub(2)),
        buf,
    );
    let y = area.bottom().saturating_sub(1);
    for (x, label, target) in [
        (area.x, " [q sair] ", HitTarget::Quit),
        (area.x + 11, " [Esc continuar] ", HitTarget::OverlayBackdrop),
    ] {
        let rect = Rect::new(x, y, label.len() as u16, 1);
        Paragraph::new(Line::from(Span::styled(label, p.selected(p.honey)))).render(rect, buf);
        hits.push(HitArea {
            rect,
            target,
            layer: HitLayer::Overlay,
        });
    }
}

fn truncate(value: &str, width: usize) -> String {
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
    use crate::tui::MockRuntime;
    use crate::tui::app::TuiOptions;
    use crate::tui::commands::CommandId;
    use crate::tui::state::{Mode, Overlay};
    use crate::tui::theme::ColorLevel;
    use ratatui::{Terminal, backend::TestBackend};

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
    fn snapshots_cobrem_tamanhos_e_estados() {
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
                assert!(text.contains("WORKSPACES"));
                assert!(text.contains(status.label()));
                assert!(text.contains("Bom dia, Mimosa"));
                assert!(text.contains("terminal mock"));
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
                assert!(text.contains("PRIVATE"));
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
            !text.contains("PRIVATE"),
            "sidebar deve ficar oculta abaixo de 80 colunas"
        );
    }

    #[test]
    fn header_nao_comprime_terminal_em_80x24() {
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
            "terminal ficou com {} linhas",
            app.terminal_size.0
        );
    }

    #[test]
    fn terminal_preserva_ansi_cursor_e_scrollback() {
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
            b"\x1b[31mVERMELHO\x1b[0m\r\n\x1b[?1049l\x1b[2J\x1b[HALT\r\nlinha2".to_vec(),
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
        assert!(text.contains("novas"));
    }
    #[test]
    fn blocked_expoe_acao_e_payload_no_overlay() {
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
        assert!(text.contains("publicar imagem"));
        assert!(text.contains("dry_run"));
        assert!(text.contains("Expira em"));
    }

    #[test]
    fn plain_remove_ornamentos_unicode() {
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
            '●' | '✓' | '×' | '◌' | '▾' | '▸' | '◈' | '▣' | '·' | '…' | '↵' | '↑' | '↓'
        )));
    }

    #[test]
    fn no_color_nao_usa_rgb() {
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

    fn buffer_text(buffer: &Buffer) -> String {
        buffer
            .content
            .chunks(buffer.area.width as usize)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }
}
