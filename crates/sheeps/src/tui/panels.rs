//! Capataz, Account/Pool, and Memory/Review TUI panels and banners.

use std::path::Path;

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::widgets::Widget;
use sheeps_store::{ReaderStore, Store};

use crate::tui::app::App;
use crate::tui::input::{HitArea, HitLayer, HitTarget};
use crate::tui::ui::truncate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapatazPhase {
    F0,
    F1,
    F2,
    F3,
}

impl CapatazPhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::F0 => "f0 shadow",
            Self::F1 => "f1 workspace",
            Self::F2 => "f2 provision",
            Self::F3 => "f3 cross-ws",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateClass {
    A0,
    A1,
    A2,
    A3,
}

impl GateClass {
    pub const ALL: [Self; 4] = [Self::A0, Self::A1, Self::A2, Self::A3];

    pub fn code(self) -> &'static str {
        match self {
            Self::A0 => "a0",
            Self::A1 => "a1",
            Self::A2 => "a2",
            Self::A3 => "a3",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::A0 => "read-only / shadow",
            Self::A1 => "home workspace write",
            Self::A2 => "provisioning / external",
            Self::A3 => "cross-workspace step-up",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::A0 => Self::A1,
            Self::A1 => Self::A2,
            Self::A2 => Self::A3,
            Self::A3 => Self::A0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanStatus {
    Draft,
    Created,
    Denied,
}

impl PlanStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Draft => "pending decision",
            Self::Created => "created",
            Self::Denied => "denied",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanCard {
    pub id: String,
    pub summary: String,
    pub workspace: String,
    pub phase: CapatazPhase,
    pub gate_class: GateClass,
    pub status: PlanStatus,
}

#[derive(Debug, Clone)]
pub struct CapatazState {
    pub phase: CapatazPhase,
    pub gate_class: GateClass,
    pub composer: String,
    pub composing: bool,
    pub plan_card: Option<PlanCard>,
    pub history: Vec<String>,
}

impl Default for CapatazState {
    fn default() -> Self {
        Self {
            phase: CapatazPhase::F1,
            gate_class: GateClass::A1,
            composer: String::new(),
            composing: true,
            plan_card: None,
            history: Vec::new(),
        }
    }
}

impl CapatazState {
    pub fn open_composer(&mut self) {
        self.composing = true;
    }

    pub fn submit_composer(&mut self, workspace: String) -> bool {
        let trimmed = self.composer.trim();
        if trimmed.is_empty() {
            return false;
        }
        let summary = trimmed.to_owned();
        self.plan_card = Some(PlanCard {
            id: format!("plan-{}", ulid::Ulid::new()),
            summary,
            workspace,
            phase: self.phase,
            gate_class: self.gate_class,
            status: PlanStatus::Draft,
        });
        self.composing = false;
        true
    }

    pub fn create_plan(&mut self) -> Option<String> {
        let card = self.plan_card.as_mut()?;
        card.status = PlanStatus::Created;
        let summary = card.summary.clone();
        self.history.push(format!(
            "[{}] {} ({})",
            card.gate_class.code(),
            summary,
            card.workspace
        ));
        self.composer.clear();
        Some(summary)
    }

    pub fn adjust_plan(&mut self) -> bool {
        let Some(card) = self.plan_card.as_ref() else {
            return false;
        };
        self.composer = card.summary.clone();
        self.composing = true;
        true
    }

    pub fn deny_plan(&mut self) -> bool {
        let Some(card) = self.plan_card.as_mut() else {
            return false;
        };
        card.status = PlanStatus::Denied;
        self.composer.clear();
        self.composing = false;
        true
    }

    pub fn cycle_gate_class(&mut self) {
        self.gate_class = self.gate_class.next();
        if let Some(card) = self.plan_card.as_mut() {
            card.gate_class = self.gate_class;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingCapacityBanner {
    pub run_id: Option<String>,
    pub pool_id: String,
    pub reason: String,
    pub paused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolSummary {
    pub id: String,
    pub provider: String,
    pub active: usize,
    pub cooldown: usize,
    pub exhausted: usize,
    pub waiting_tickets: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountEntry {
    pub id: String,
    pub provider: String,
    pub status: String,
}

#[derive(Debug, Clone, Default)]
pub struct AccountPoolState {
    pub pools: Vec<PoolSummary>,
    pub accounts: Vec<AccountEntry>,
    pub selected: usize,
    pub last_error: Option<String>,
}

impl AccountPoolState {
    pub fn refresh_from_store(&mut self, state_path: Option<&Path>) {
        let Some(path) = state_path.filter(|path| path.exists()) else {
            self.last_error = None;
            return;
        };
        let Ok(reader) = ReaderStore::open(path) else {
            self.last_error = Some("unable to open state store".to_owned());
            return;
        };
        self.last_error = None;
        if let Ok(pools) = reader.list_pools() {
            self.pools = pools
                .into_iter()
                .map(|pool| {
                    let inspected = reader.inspect_pool(&pool.pool_id).ok();
                    let (active, cooldown, exhausted, waiting_tickets) = match inspected {
                        Some(info) => (
                            info.accounts
                                .iter()
                                .filter(|acc| {
                                    acc.state.accepts_new_work()
                                        && !acc
                                            .quota_windows
                                            .iter()
                                            .any(|w| w.blocking || w.not_before_ms.is_some())
                                })
                                .count(),
                            info.accounts
                                .iter()
                                .filter(|acc| {
                                    acc.quota_windows
                                        .iter()
                                        .any(|w| w.not_before_ms.is_some() && !w.blocking)
                                })
                                .count(),
                            info.accounts
                                .iter()
                                .filter(|acc| acc.quota_windows.iter().any(|w| w.blocking))
                                .count(),
                            info.waiting_tickets.len(),
                        ),
                        None => (0, 0, 0, 0),
                    };
                    PoolSummary {
                        id: pool.pool_id,
                        provider: pool.provider,
                        active,
                        cooldown,
                        exhausted,
                        waiting_tickets,
                    }
                })
                .collect();
        }
        if let Ok(accounts) = reader.list_accounts(None, None, false) {
            self.accounts = accounts
                .into_iter()
                .map(|acc| AccountEntry {
                    id: acc.account_id,
                    provider: acc.provider,
                    status: acc.state.as_str().to_owned(),
                })
                .collect();
        }
        let total = self.pools.len() + self.accounts.len();
        if total == 0 {
            self.selected = 0;
        } else {
            self.selected = self.selected.min(total - 1);
        }
    }

    pub fn move_selection(&mut self, delta: isize) {
        let total = self.pools.len() + self.accounts.len();
        if total == 0 {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected as isize + delta).clamp(0, total as isize - 1) as usize;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryItem {
    pub id: String,
    pub kind: String,
    pub scope: String,
    pub title: String,
    pub status: String,
    pub verified: bool,
}

#[derive(Debug, Clone, Default)]
pub struct MemoryReviewState {
    pub items: Vec<MemoryItem>,
    pub selected: usize,
    pub last_error: Option<String>,
}

impl MemoryReviewState {
    pub fn refresh_from_store(&mut self, state_path: Option<&Path>) {
        let Some(path) = state_path.filter(|path| path.exists()) else {
            self.last_error = None;
            return;
        };
        let Ok(store) = Store::open(path) else {
            self.last_error = Some("unable to open state store".to_owned());
            return;
        };
        self.last_error = None;
        let mut items = Vec::new();
        if let Ok(mut stmt) = store.connection().prepare(
            "SELECT id, kind, scope_id, title, status FROM memory_entries ORDER BY updated_at_ms DESC LIMIT 32",
        ) && let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        }) {
            for (id, kind, scope, title, status) in rows.flatten() {
                let verified = status == "verified";
                items.push(MemoryItem {
                    id,
                    kind,
                    scope,
                    title,
                    status,
                    verified,
                });
            }
        }
        self.items = items;
        if self.items.is_empty() {
            self.selected = 0;
        } else {
            self.selected = self.selected.min(self.items.len() - 1);
        }
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.items.is_empty() {
            self.selected = 0;
            return;
        }
        self.selected =
            (self.selected as isize + delta).clamp(0, self.items.len() as isize - 1) as usize;
    }

    pub fn verify_selected(&mut self) -> bool {
        let Some(item) = self.items.get_mut(self.selected) else {
            return false;
        };
        item.verified = true;
        item.status = "verified".to_owned();
        true
    }

    pub fn forget_selected(&mut self) -> bool {
        let Some(item) = self.items.get_mut(self.selected) else {
            return false;
        };
        item.verified = false;
        item.status = "forgotten".to_owned();
        true
    }
}

pub(crate) fn draw_waiting_capacity_banner(
    app: &App,
    banner: &WaitingCapacityBanner,
    area: Rect,
    buf: &mut Buffer,
    hits: &mut Vec<HitArea>,
) {
    if area.is_empty() {
        return;
    }
    let p = app.palette;
    let state_label = if banner.paused {
        "waiting_capacity (paused)"
    } else {
        "waiting_capacity"
    };
    let prefix = format!("{state_label}: {} ", banner.reason);
    let pause_btn = "[pause]";
    let manage_btn = "[manage accounts]";
    let cancel_btn = "[cancel]";

    let line = Line::from(vec![
        Span::styled(
            truncate(&prefix, area.width.saturating_sub(36) as usize),
            Style::new().fg(p.honey).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            pause_btn,
            Style::new().fg(p.mint).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            manage_btn,
            Style::new().fg(p.lavender).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            cancel_btn,
            Style::new().fg(p.coral).add_modifier(Modifier::BOLD),
        ),
    ]);
    Paragraph::new(line).render(area, buf);

    let prefix_w = truncate(&prefix, area.width.saturating_sub(36) as usize).len() as u16;
    let mut x = area.x.saturating_add(prefix_w);
    for (label, target) in [
        (pause_btn, HitTarget::WaitingCapacityPause),
        (manage_btn, HitTarget::WaitingCapacityManage),
        (cancel_btn, HitTarget::WaitingCapacityCancel),
    ] {
        let w = label.len() as u16;
        if x < area.right() {
            hits.push(HitArea {
                rect: Rect::new(x, area.y, w.min(area.right() - x), 1),
                target,
                layer: HitLayer::Main,
            });
        }
        x = x.saturating_add(w + 1);
    }
}

pub(crate) fn draw_capataz(app: &App, area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>) {
    let p = app.palette;
    let cap = &app.capataz;
    let [header, composer_area, card_area, footer] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Min(4),
        Constraint::Length(1),
    ])
    .areas(area);

    let mut gate_spans = vec![
        Span::styled(
            "bento · ",
            Style::new().fg(p.mint).add_modifier(Modifier::BOLD),
        ),
        Span::styled(cap.phase.label(), p.muted()),
        Span::raw("   gate: "),
    ];
    for class in GateClass::ALL {
        let active = cap.gate_class == class;
        let style = if active {
            Style::new().fg(p.honey).add_modifier(Modifier::BOLD)
        } else {
            p.muted()
        };
        gate_spans.push(Span::styled(format!("[{}] ", class.code()), style));
    }
    let header_lines = vec![
        Line::from(gate_spans),
        Line::from(Span::styled(
            format!(
                "class {}: {}",
                cap.gate_class.code(),
                cap.gate_class.description()
            ),
            p.muted(),
        )),
    ];
    Paragraph::new(header_lines).render(header, buf);

    let mut gx = area.x.saturating_add(28);
    for class in GateClass::ALL {
        let label_len = class.code().len() as u16 + 3;
        if gx < area.right() {
            hits.push(HitArea {
                rect: Rect::new(gx, header.y, label_len.min(area.right() - gx), 1),
                target: HitTarget::CapatazGate(class.code()),
                layer: HitLayer::Overlay,
            });
        }
        gx = gx.saturating_add(label_len);
    }

    let prompt_style = if cap.composing {
        Style::new().fg(p.mint)
    } else {
        p.muted()
    };
    let composer_text = if cap.composer.is_empty() {
        "c> describe work for bento (enter to draft plan)…".to_owned()
    } else {
        format!("c> {}", cap.composer)
    };
    Paragraph::new(vec![
        Line::from(Span::styled(
            truncate(&composer_text, composer_area.width as usize),
            prompt_style,
        )),
        Line::from(Span::styled(
            "tab cycle a0..a3 · enter draft plan · esc close",
            p.muted(),
        )),
    ])
    .render(composer_area, buf);

    if let Some(card) = &cap.plan_card {
        let lines = vec![
            Line::from(vec![
                Span::styled("plan card · ", Style::new().fg(p.lavender)),
                Span::styled(card.status.label(), Style::new().fg(p.honey)),
            ]),
            Line::from(Span::styled(
                truncate(&card.summary, card_area.width as usize),
                p.panel(),
            )),
            Line::from(Span::styled(
                format!(
                    "workspace: {} · {} · gate {}",
                    card.workspace,
                    card.phase.label(),
                    card.gate_class.code()
                ),
                p.muted(),
            )),
            Line::from(""),
        ];
        Paragraph::new(lines).render(
            Rect::new(
                card_area.x,
                card_area.y,
                card_area.width,
                card_area.height.saturating_sub(1),
            ),
            buf,
        );
        let btn_y = card_area.bottom().saturating_sub(1);
        let mut bx = card_area.x;
        for (label, target, color) in [
            ("[a] create", HitTarget::CapatazCreate, p.mint),
            ("[e] adjust", HitTarget::CapatazAdjust, p.lavender),
            ("[d] deny", HitTarget::CapatazDeny, p.coral),
        ] {
            let w = label.len() as u16;
            if bx < card_area.right() {
                let rect = Rect::new(bx, btn_y, w.min(card_area.right() - bx), 1);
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
            bx = bx.saturating_add(w + 2);
        }
    } else if cap.history.is_empty() {
        Paragraph::new(Line::from(Span::styled(
            "no active plan card. type an intent above and press enter.",
            p.muted(),
        )))
        .render(card_area, buf);
    } else {
        let lines: Vec<Line<'_>> = cap
            .history
            .iter()
            .rev()
            .take(card_area.height as usize)
            .map(|entry| {
                Line::from(Span::styled(
                    truncate(entry, card_area.width as usize),
                    p.muted(),
                ))
            })
            .collect();
        Paragraph::new(lines).render(card_area, buf);
    }

    Paragraph::new(Line::from(Span::styled(
        "capataz · [a] create [e] adjust [d] deny · [tab] a0..a3",
        p.muted(),
    )))
    .render(footer, buf);
}

pub(crate) fn draw_accounts(app: &App, area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>) {
    let p = app.palette;
    let state = &app.accounts;
    let [list_area, footer] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);

    let mut lines: Vec<Line<'_>> = Vec::new();
    for (idx, pool) in state.pools.iter().enumerate() {
        let selected = idx == state.selected;
        let style = if selected {
            p.selected(p.mint)
        } else {
            p.panel()
        };
        lines.push(Line::from(Span::styled(
            truncate(
                &format!(
                    "pool {} ({}) · active {} · cooldown {} · waiting {}",
                    pool.id, pool.provider, pool.active, pool.cooldown, pool.waiting_tickets
                ),
                list_area.width as usize,
            ),
            style,
        )));
    }
    for (offset, acc) in state.accounts.iter().enumerate() {
        let idx = state.pools.len() + offset;
        let selected = idx == state.selected;
        let style = if selected {
            p.selected(p.lavender)
        } else {
            p.muted()
        };
        lines.push(Line::from(Span::styled(
            truncate(
                &format!("acct {} · {} · {}", acc.id, acc.provider, acc.status),
                list_area.width as usize,
            ),
            style,
        )));
    }
    if lines.is_empty() {
        let msg = state
            .last_error
            .as_deref()
            .unwrap_or("no account pools configured.");
        lines.push(Line::from(Span::styled(msg, p.muted())));
    }
    for (row, line) in lines
        .into_iter()
        .take(list_area.height as usize)
        .enumerate()
    {
        let rect = Rect::new(list_area.x, list_area.y + row as u16, list_area.width, 1);
        Paragraph::new(line).render(rect, buf);
        hits.push(HitArea {
            rect,
            target: HitTarget::OverlayEntry { index: row },
            layer: HitLayer::Overlay,
        });
    }
    Paragraph::new(Line::from(Span::styled(
        "accounts & pools · j/k move · r refresh · esc close",
        p.muted(),
    )))
    .render(footer, buf);
}

pub(crate) fn draw_memory(app: &App, area: Rect, buf: &mut Buffer, hits: &mut Vec<HitArea>) {
    let p = app.palette;
    let state = &app.memory;
    let [list_area, footer] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);

    let mut lines: Vec<Line<'_>> = Vec::new();
    for (idx, item) in state.items.iter().enumerate() {
        let selected = idx == state.selected;
        let style = if selected {
            p.selected(p.mint)
        } else if item.verified {
            p.panel()
        } else {
            p.muted()
        };
        lines.push(Line::from(Span::styled(
            truncate(
                &format!(
                    "[{}] {} ({}) · {}",
                    item.status, item.title, item.kind, item.scope
                ),
                list_area.width as usize,
            ),
            style,
        )));
    }
    if lines.is_empty() {
        let msg = state
            .last_error
            .as_deref()
            .unwrap_or("no memory entries pending review.");
        lines.push(Line::from(Span::styled(msg, p.muted())));
    }
    for (row, line) in lines
        .into_iter()
        .take(list_area.height as usize)
        .enumerate()
    {
        let rect = Rect::new(list_area.x, list_area.y + row as u16, list_area.width, 1);
        Paragraph::new(line).render(rect, buf);
        hits.push(HitArea {
            rect,
            target: HitTarget::OverlayEntry { index: row },
            layer: HitLayer::Overlay,
        });
    }
    Paragraph::new(Line::from(Span::styled(
        "memory review · v verify · f forget · r refresh · esc close",
        p.muted(),
    )))
    .render(footer, buf);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::app::TuiOptions;
    use crate::tui::input::InputEvent;
    use crate::tui::runtime::MockRuntime;
    use crate::tui::state::Overlay;
    use crate::tui::theme::ColorLevel;
    use crate::tui::ui;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use std::time::Instant;

    fn test_app() -> App {
        App::new(
            Box::new(MockRuntime::new()),
            TuiOptions {
                plain: false,
                color_level: ColorLevel::NoColor,
                unicode: true,
                animation: false,
                hour: Some(12),
            },
        )
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn render_text(app: &mut App, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("terminal");
        terminal
            .draw(|frame| {
                ui::draw(app, frame);
            })
            .expect("draw");
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn capataz_bento_slot_composer_plan_card_and_a0_a3_gate_ui() {
        let mut app = test_app();
        let sidebar_frame = render_text(&mut app, 100, 30);
        assert!(sidebar_frame.contains("@ bento"));

        app.handle_event(InputEvent::Key(key(KeyCode::Char('c'))), Instant::now());
        assert_eq!(app.overlay, Overlay::Capataz);

        for ch in "deploy fix".chars() {
            app.handle_event(InputEvent::Key(key(KeyCode::Char(ch))), Instant::now());
        }
        app.handle_event(InputEvent::Key(key(KeyCode::Tab)), Instant::now());
        assert_eq!(app.capataz.gate_class, GateClass::A2);

        app.handle_event(InputEvent::Key(key(KeyCode::Enter)), Instant::now());
        let card = app.capataz.plan_card.as_ref().expect("plan card");
        assert_eq!(card.summary, "deploy fix");
        assert_eq!(card.status, PlanStatus::Draft);

        let overlay_text = render_text(&mut app, 100, 30);
        assert!(overlay_text.contains("[a] create"));
        assert!(overlay_text.contains("[e] adjust"));
        assert!(overlay_text.contains("[d] deny"));
        assert!(overlay_text.contains("[a2]"));

        app.handle_event(InputEvent::Key(key(KeyCode::Char('a'))), Instant::now());
        assert_eq!(
            app.capataz.plan_card.as_ref().unwrap().status,
            PlanStatus::Created
        );

        app.handle_event(InputEvent::Key(key(KeyCode::Char('e'))), Instant::now());
        assert!(app.capataz.composing);
        app.handle_event(InputEvent::Key(key(KeyCode::Enter)), Instant::now());
        app.handle_event(InputEvent::Key(key(KeyCode::Char('d'))), Instant::now());
        assert_eq!(
            app.capataz.plan_card.as_ref().unwrap().status,
            PlanStatus::Denied
        );
    }

    #[test]
    fn waiting_capacity_banner_accounts_and_memory_panels_render() {
        let mut app = test_app();
        app.waiting_capacity = Some(WaitingCapacityBanner {
            run_id: Some("run-1".into()),
            pool_id: "pool-default".into(),
            reason: "quota exhausted".into(),
            paused: false,
        });
        let main_text = render_text(&mut app, 120, 30);
        assert!(main_text.contains("waiting_capacity"));
        assert!(main_text.contains("[pause]"));
        assert!(main_text.contains("[manage accounts]"));
        assert!(main_text.contains("[cancel]"));

        app.accounts.pools.push(PoolSummary {
            id: "pool-default".into(),
            provider: "claude".into(),
            active: 1,
            cooldown: 1,
            exhausted: 0,
            waiting_tickets: 1,
        });
        app.open_overlay(Overlay::Accounts);
        let accounts_text = render_text(&mut app, 100, 30);
        assert!(accounts_text.contains("pool-default"));

        app.memory.items.push(MemoryItem {
            id: "mem-1".into(),
            kind: "fact".into(),
            scope: "workspace".into(),
            title: "always use uv".into(),
            status: "pending".into(),
            verified: false,
        });
        app.open_overlay(Overlay::Memory);
        let mem_text = render_text(&mut app, 100, 30);
        assert!(mem_text.contains("always use uv"));

        app.handle_event(InputEvent::Key(key(KeyCode::Char('v'))), Instant::now());
        assert!(app.memory.items[0].verified);
        app.handle_event(InputEvent::Key(key(KeyCode::Char('f'))), Instant::now());
        assert_eq!(app.memory.items[0].status, "forgotten");
    }
}
