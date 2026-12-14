//! Canvas tests: layout stability, motion clock, every degradation mode and
//! the keyboard and mouse paths. Time is injected through `Look::now`, so
//! frames are reproducible; `ui::draw` (which reads the real clock) is used
//! where the test does not depend on the exact instant.

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

use super::layout::{Layout, roster_hash};
use super::motion::PULSE_MS;
use super::{CanvasState, Endpoint, Look, MessageEvent, draw};
use crate::tui::app::{App, TuiOptions};
use crate::tui::input::{HitTarget, InputEvent};
use crate::tui::runtime::{Approval, RuntimeEvent, RuntimePort, TerminalBinding};
use crate::tui::state::{
    Accessory, BotId, BotStatus, BotView, ConnectionState, Mode, Overlay, Snapshot, ThreadKind,
    ThreadView, WorkspaceView,
};
use crate::tui::theme::{ColorLevel, Palette};
use crate::tui::ui;

const STATUSES: [BotStatus; 7] = [
    BotStatus::Working,
    BotStatus::Blocked,
    BotStatus::Done,
    BotStatus::Idle,
    BotStatus::Failed,
    BotStatus::Preparing,
    BotStatus::Unknown,
];

const ACCESSORIES: [Accessory; 6] = [
    Accessory::Bow,
    Accessory::Crown,
    Accessory::Flower,
    Accessory::Headphones,
    Accessory::TopHat,
    Accessory::WitchHat,
];

/// Deterministic flock in one workspace. Every seventh sheep waits for a gate.
fn fixture(count: usize) -> Snapshot {
    let bots: Vec<BotView> = (0..count)
        .map(|index| {
            let status = STATUSES[index % STATUSES.len()];
            BotView {
                id: BotId::parse(&format!("01K46CANVAS{index:015}")).expect("fixture id"),
                name: format!("Sheep{index}"),
                provider: "opencode".into(),
                workspace: "sheeps".into(),
                status,
                task: "reviewing auth".into(),
                elapsed: Duration::from_secs(12),
                accessory: ACCESSORIES[index % ACCESSORIES.len()],
                unread: false,
                seen: false,
                run_id: None,
                cost_usd: 0.0,
                acceptance_criteria: Vec::new(),
                approval: (index % 7 == 1).then(|| Approval {
                    id: format!("apr_{index}"),
                    action: "publish image (fixture)".into(),
                    destination: "test".into(),
                    payload: "{}".into(),
                    expires_in: Duration::from_secs(60),
                }),
            }
        })
        .collect();
    let ids = bots.iter().map(|bot| bot.id).collect();
    Snapshot {
        workspaces: vec![WorkspaceView {
            workspace: "ws-fixture".into(),
            name: "sheeps".into(),
            path: "~/dev/sheeps".into(),
            expanded: true,
            threads: Vec::new(),
            bot_ids: ids,
        }],
        bots,
        connection: ConnectionState::Connected,
    }
}

/// Runtime that serves a fixed snapshot and hands out queued messages once.
struct FixtureRuntime {
    snapshot: Snapshot,
    messages: Vec<MessageEvent>,
}

impl RuntimePort for FixtureRuntime {
    fn snapshot(&mut self) -> Result<Snapshot, String> {
        Ok(self.snapshot.clone())
    }

    fn bind_terminal(&mut self, _bot_id: BotId) -> Result<Option<TerminalBinding>, String> {
        Ok(None)
    }

    fn terminal_snapshot(&mut self, _bot_id: BotId) -> Result<Vec<u8>, String> {
        Ok(Vec::new())
    }

    fn subscribe(&mut self) -> Result<Receiver<RuntimeEvent>, String> {
        Err("fixture has no event stream".into())
    }

    fn send_input(&mut self, _bot_id: BotId, _bytes: Vec<u8>) -> Result<(), String> {
        Ok(())
    }

    fn send_mouse(&mut self, _bot_id: BotId, _bytes: Vec<u8>) -> Result<(), String> {
        Ok(())
    }

    fn resize(&mut self, _bot_id: BotId, _rows: u16, _cols: u16) -> Result<(), String> {
        Ok(())
    }

    fn approve(&mut self, _bot_id: BotId, _approval_id: &str) -> Result<(), String> {
        Ok(())
    }

    fn reject(&mut self, _bot_id: BotId, _approval_id: &str) -> Result<(), String> {
        Ok(())
    }

    fn drain_message_events(&mut self) -> Vec<MessageEvent> {
        std::mem::take(&mut self.messages)
    }
}

/// `unicode` selects box drawing and the sprite; colour is always off here
/// because the palette is `NoColor`. `unicode: false` is what `--plain` and
/// `TERM=dumb` produce.
fn options(unicode: bool, animation: bool) -> TuiOptions {
    TuiOptions {
        plain: !unicode,
        unicode,
        animation,
        hour: Some(9),
        color_level: ColorLevel::NoColor,
    }
}

fn app_with(snapshot: Snapshot, messages: Vec<MessageEvent>, options: TuiOptions) -> App {
    App::new(Box::new(FixtureRuntime { snapshot, messages }), options)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn mouse(kind: MouseEventKind, column: u16, row: u16) -> InputEvent {
    InputEvent::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

/// A full left click: press and release on the same cell.
fn click(app: &mut App, column: u16, row: u16) {
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        app.handle_event(mouse(kind, column, row), Instant::now());
    }
}

/// Draws the canvas alone with an injected clock.
fn paint(
    canvas: &mut CanvasState,
    snapshot: &Snapshot,
    unicode: bool,
    now: Instant,
    area: Rect,
) -> Buffer {
    let mut buffer = Buffer::empty(area);
    let mut hits = Vec::new();
    let look = Look {
        palette: Palette::new(ColorLevel::NoColor),
        unicode,
        motion: true,
        now,
    };
    draw(canvas, snapshot, look, None, area, &mut buffer, &mut hits);
    buffer
}

/// Draws the full TUI at `width` x `height` through the real `ui::draw`.
fn render(app: &mut App, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
    terminal
        .draw(|frame| {
            let _ = ui::draw(app, frame);
        })
        .expect("test draw");
    terminal.backend().buffer().clone()
}

fn text_of(buffer: &Buffer) -> String {
    let area = buffer.area;
    (0..area.height)
        .map(|y| {
            let mut row = String::new();
            let mut x = 0;
            while x < area.width {
                let sym = buffer[(x, y)].symbol();
                row.push_str(sym);
                let step = u16::try_from(super::render::display_width(sym))
                    .unwrap_or(1)
                    .max(1);
                x = x.saturating_add(step);
            }
            row
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn contains_symbol(buffer: &Buffer, wanted: &str) -> bool {
    text_of(buffer).contains(wanted)
}

/// Top-most canvas sheep hit whose index is `index`, if it is on screen.
fn hit_rect_of(app: &App, index: usize) -> Option<Rect> {
    app.hits
        .areas()
        .iter()
        .rev()
        .find_map(|area| match &area.target {
            HitTarget::CanvasSheep { index: hit } if *hit == index => Some(area.rect),
            _ => None,
        })
}

#[test]
fn layout_is_deterministic_and_tiles_stay_inside_their_pasture() {
    let snapshot = fixture(9);
    let first = Layout::build(&snapshot, 80);
    assert_eq!(first, Layout::build(&snapshot, 80));
    assert_eq!(first.tiles.len(), 10, "nine sheep plus the foreman");
    for (index, tile) in first.tiles.iter().enumerate() {
        let corner = (tile.rect.x, tile.rect.y);
        let pasture = first
            .pastures
            .iter()
            .find(|pasture| pasture.rect.contains(corner.into()))
            .expect("tile inside a pasture");
        assert!(
            tile.rect.right() <= pasture.rect.right()
                && tile.rect.bottom() <= pasture.rect.bottom(),
            "tile {index} left its pasture"
        );
        for other in first.tiles.iter().skip(index + 1) {
            assert!(
                tile.rect.intersection(other.rect).is_empty(),
                "tiles overlap"
            );
        }
    }
}

#[test]
fn foreman_pasture_comes_first_and_sheep_keep_workspace_order() {
    let snapshot = fixture(3);
    let layout = Layout::build(&snapshot, 80);
    assert_eq!(layout.pastures[0].label, "foreman");
    assert_eq!(layout.pastures[1].label, "sheeps");
    assert_eq!(layout.tiles[0].bot, None);
    let order: Vec<_> = layout.tiles.iter().skip(1).map(|tile| tile.bot).collect();
    assert_eq!(order, vec![Some(0), Some(1), Some(2)]);
    assert_eq!(layout.tiles[1].label, "sheep0", "names are lowercased");
}

#[test]
fn status_changes_never_move_a_sheep() {
    let mut snapshot = fixture(6);
    let before = roster_hash(&snapshot);
    let layout_before = Layout::build(&snapshot, 80);
    snapshot.bots[0].status = BotStatus::Blocked;
    snapshot.bots[2].status = BotStatus::Done;
    assert_eq!(before, roster_hash(&snapshot));
    assert_eq!(layout_before, Layout::build(&snapshot, 80));
}

#[test]
fn reflow_changes_columns_and_is_stable_per_width() {
    let snapshot = fixture(9);
    let narrow = Layout::build(&snapshot, 80);
    let wide = Layout::build(&snapshot, 200);
    assert_ne!(narrow.tiles, wide.tiles, "a new width reflows the pastures");
    assert!(narrow.content_height >= wide.content_height);
    assert!(narrow.matches(&snapshot, 80));
    assert!(!narrow.matches(&snapshot, 200));
}

#[test]
fn canvas_rebuilds_placement_only_when_the_width_changes() {
    let snapshot = fixture(4);
    let mut state = CanvasState::new(Instant::now());
    state.ensure_layout(&snapshot, 80);
    assert_eq!(state.layout.as_ref().map(|layout| layout.width), Some(80));
    state.ensure_layout(&snapshot, 120);
    assert_eq!(state.layout.as_ref().map(|layout| layout.width), Some(120));
}

#[test]
fn empty_flock_shows_bento_and_a_hint() {
    let mut app = app_with(Snapshot::empty(), Vec::new(), options(true, false));
    app.show_canvas();
    let text = text_of(&render(&mut app, 80, 24));
    assert!(text.contains("no sheep grazing yet"), "{text}");
    assert!(text.contains("bento"));
    assert!(text.contains("ctrl+k opens the palette"));
}

#[test]
fn header_counts_use_singular_and_plural_forms() {
    let mut empty = app_with(Snapshot::empty(), Vec::new(), options(true, false));
    empty.show_canvas();
    let text = text_of(&render(&mut empty, 80, 24));
    assert!(text.contains(" 0 sheep"), "{text}");
    assert!(text.contains(" 0 pastures"), "{text}");

    let mut one = app_with(fixture(1), Vec::new(), options(true, false));
    one.show_canvas();
    let text = text_of(&render(&mut one, 80, 24));
    assert!(text.contains(" 1 sheep"), "{text}");
    assert!(text.contains(" 1 pasture"), "{text}");
    assert!(!text.contains(" 1 pastures"), "{text}");
}

#[test]
fn renders_at_80x24_and_120x32_with_gates_and_header() {
    for (width, height) in [(80, 24), (120, 32)] {
        let mut app = app_with(fixture(8), Vec::new(), options(true, true));
        app.show_canvas();
        let text = text_of(&render(&mut app, width, height));
        assert!(text.contains("canvas"), "{width}x{height}: {text}");
        assert!(text.contains("esc close"));
        assert!(text.contains("needs you"), "the gate badge is text");
        assert!(text.contains("grazing"), "the idle badge is text");
    }
}

#[test]
fn draws_at_every_size_from_the_minimum_up() {
    for (width, height) in [(24, 8), (40, 12), (60, 16), (80, 24)] {
        let mut app = app_with(fixture(8), Vec::new(), options(true, false));
        app.show_canvas();
        let text = text_of(&render(&mut app, width, height));
        assert!(text.contains("canvas"), "{width}x{height}: {text}");
    }
}

#[test]
fn ascii_and_no_color_frames_use_only_ascii_symbols() {
    let mut app = app_with(fixture(8), Vec::new(), options(false, false));
    app.show_canvas();
    let buffer = render(&mut app, 80, 24);
    for cell in buffer.content() {
        assert!(
            cell.symbol().is_ascii(),
            "non-ASCII symbol in plain mode: {:?}",
            cell.symbol()
        );
    }
    assert!(text_of(&buffer).contains("arrows move - enter open"));
}

#[test]
fn no_color_without_plain_keeps_unicode_and_drops_every_colour() {
    let mut app = app_with(fixture(4), Vec::new(), options(true, false));
    app.show_canvas();
    let buffer = render(&mut app, 80, 24);
    assert!(
        contains_symbol(&buffer, "─"),
        "box drawing stays in NO_COLOR"
    );
    for cell in buffer.content() {
        assert!(
            !matches!(cell.fg, Color::Rgb(..) | Color::Indexed(_)),
            "colour leaked in NO_COLOR: {:?}",
            cell.fg
        );
    }
}

#[test]
fn ascii_frames_keep_animation_and_pulses_in_ascii() {
    let snapshot = fixture(6);
    let mut state = CanvasState::new(Instant::now());
    state.open(&snapshot, None);
    let start = Instant::now();
    state.push_message(
        MessageEvent {
            from: Endpoint::Foreman,
            to: Endpoint::Sheep(snapshot.bots[1].id),
            gate: true,
        },
        start,
    );
    let buffer = paint(
        &mut state,
        &snapshot,
        false,
        start + Duration::from_millis(450),
        Rect::new(0, 0, 100, 40),
    );
    for cell in buffer.content() {
        assert!(
            cell.symbol().is_ascii(),
            "non-ASCII symbol: {:?}",
            cell.symbol()
        );
    }
    assert!(contains_symbol(&buffer, "#"), "gate particle in ASCII");
    assert!(contains_symbol(&buffer, "-"), "route in ASCII");
}

#[test]
fn ascii_plain_message_pulse_uses_a_star_particle() {
    let snapshot = fixture(6);
    let mut state = CanvasState::new(Instant::now());
    state.open(&snapshot, None);
    let start = Instant::now();
    state.push_message(
        MessageEvent {
            from: Endpoint::Foreman,
            to: Endpoint::Sheep(snapshot.bots[1].id),
            gate: false,
        },
        start,
    );
    let buffer = paint(
        &mut state,
        &snapshot,
        false,
        start + Duration::from_millis(450),
        Rect::new(0, 0, 100, 40),
    );
    for cell in buffer.content() {
        assert!(
            cell.symbol().is_ascii(),
            "non-ASCII symbol: {:?}",
            cell.symbol()
        );
    }
    assert!(
        contains_symbol(&buffer, "*"),
        "plain pulse particle in ASCII"
    );

    // Control: the same frame without any message draws no particle.
    let mut quiet_state = CanvasState::new(Instant::now());
    quiet_state.open(&snapshot, None);
    let quiet = paint(
        &mut quiet_state,
        &snapshot,
        false,
        start + Duration::from_millis(450),
        Rect::new(0, 0, 100, 40),
    );
    // The sheep sprite also draws '*', so count it: the pulse must add one.
    let stars = |frame: &Buffer| {
        frame
            .content()
            .iter()
            .filter(|cell| cell.symbol() == "*")
            .count()
    };
    assert!(
        stars(&buffer) > stars(&quiet),
        "the message adds a particle: {} with it, {} without",
        stars(&buffer),
        stars(&quiet)
    );
}

#[test]
fn reduced_motion_renders_still_and_schedules_no_frames() {
    let snapshot = fixture(6);
    let mut app = app_with(snapshot.clone(), Vec::new(), options(true, false));
    app.show_canvas();
    assert!(app.canvas_deadline().is_none(), "motion off: no frames");
    let mut state = CanvasState::new(Instant::now());
    state.open(&snapshot, None);
    let now = Instant::now();
    assert!(!state.advance(now + Duration::from_secs(5), &snapshot, false));
    assert!(state.next_deadline(&snapshot, false).is_none());
}

#[test]
fn moving_sheep_schedule_frames_and_still_sheep_do_not() {
    let snapshot = fixture(6);
    let state = CanvasState::new(Instant::now());
    assert!(
        state.next_deadline(&snapshot, true).is_some(),
        "a working sheep animates"
    );
    let mut idle = fixture(1);
    idle.bots[0].status = BotStatus::Idle;
    assert!(
        state.next_deadline(&idle, true).is_none(),
        "an idle sheep stays still"
    );
}

#[test]
fn pulses_travel_are_drawn_and_expire_without_overflow() {
    let snapshot = fixture(6);
    let mut state = CanvasState::new(Instant::now());
    state.open(&snapshot, None);
    let start = Instant::now();
    state.push_message(
        MessageEvent {
            from: Endpoint::Foreman,
            to: Endpoint::Sheep(snapshot.bots[1].id),
            gate: true,
        },
        start,
    );
    assert_eq!(state.pulse_count(), 1);
    let area = Rect::new(0, 0, 100, 40);
    let mid = paint(
        &mut state,
        &snapshot,
        true,
        start + Duration::from_millis(450),
        area,
    );
    assert!(contains_symbol(&mid, "◆"), "gate particle in transit");
    assert!(
        contains_symbol(&mid, "─"),
        "route drawn with line characters"
    );
    let late = start + Duration::from_millis(PULSE_MS + 1);
    state.prune(late);
    assert_eq!(state.pulse_count(), 0, "the pulse expires on arrival");
    let after = paint(&mut state, &snapshot, true, late, area);
    assert!(!contains_symbol(&after, "◆"));
}

#[test]
fn paused_clock_keeps_pulses_in_flight_and_resumes_without_a_jump() {
    let snapshot = fixture(3);
    let mut state = CanvasState::new(Instant::now());
    state.open(&snapshot, None);
    let start = Instant::now();
    state.push_message(
        MessageEvent {
            from: Endpoint::Foreman,
            to: Endpoint::Sheep(snapshot.bots[0].id),
            gate: false,
        },
        start,
    );
    state.toggle_pause(start + Duration::from_millis(100));
    state.prune(start + Duration::from_secs(5));
    assert_eq!(
        state.pulse_count(),
        1,
        "a paused clock keeps pulses in flight"
    );
    state.toggle_pause(start + Duration::from_secs(5));
    // Only 0.2 s of canvas time has passed since the message was sent.
    state.prune(start + Duration::from_millis(5_100));
    assert_eq!(
        state.pulse_count(),
        1,
        "resume continues from the frozen time"
    );
    state.prune(start + Duration::from_secs(6));
    assert_eq!(state.pulse_count(), 0);
}

#[test]
fn unknown_endpoints_are_ignored_instead_of_panicking() {
    let snapshot = fixture(2);
    let mut state = CanvasState::new(Instant::now());
    let stranger = BotId::parse(&format!("01K46CANVAS{:015}", 999)).expect("id");
    state.push_message(
        MessageEvent {
            from: Endpoint::Sheep(stranger),
            to: Endpoint::Foreman,
            gate: false,
        },
        Instant::now(),
    );
    let _ = paint(
        &mut state,
        &snapshot,
        true,
        Instant::now(),
        Rect::new(0, 0, 80, 24),
    );
}

#[test]
fn messages_from_the_runtime_reach_the_canvas_through_the_tick() {
    let snapshot = fixture(3);
    let message = MessageEvent {
        from: Endpoint::Foreman,
        to: Endpoint::Sheep(snapshot.bots[0].id),
        gate: false,
    };
    let mut app = app_with(snapshot, vec![message], options(true, true));
    app.show_canvas();
    let now = Instant::now() + Duration::from_millis(300);
    app.tick(now);
    assert_eq!(app.canvas.pulse_count(), 1);
}

#[test]
fn events_received_while_closed_do_not_show_up_on_reopen() {
    let snapshot = fixture(3);
    let message = MessageEvent {
        from: Endpoint::Foreman,
        to: Endpoint::Sheep(snapshot.bots[0].id),
        gate: false,
    };
    let mut app = app_with(snapshot, vec![message], options(true, true));
    app.needs_redraw = false;
    // Polled while closed: drained and discarded, without a redraw.
    app.tick(Instant::now() + Duration::from_millis(300));
    assert!(!app.needs_redraw, "no redraw while the canvas is closed");
    app.show_canvas();
    app.tick(Instant::now() + Duration::from_millis(700));
    assert_eq!(
        app.canvas.pulse_count(),
        0,
        "traffic from while the canvas was closed must not replay on reopen"
    );
}

#[test]
fn paused_paint_is_identical_at_instants_far_apart() {
    let snapshot = fixture(6);
    let start = Instant::now();
    let area = Rect::new(0, 0, 80, 24);
    let far_apart = [
        start + Duration::from_secs(1),
        start + Duration::from_millis(7_300),
    ];

    // Unpaused, the same two instants draw different poses: the test is
    // meaningful only if motion actually changes the frame.
    let mut running = CanvasState::new(start);
    running.open(&snapshot, None);
    let moving: Vec<Buffer> = far_apart
        .iter()
        .map(|&now| paint(&mut running, &snapshot, true, now, area))
        .collect();
    assert_ne!(moving[0], moving[1], "an unpaused canvas moves");

    // Paused at 0.5 s, the same two instants draw the same frame.
    let mut paused = CanvasState::new(start);
    paused.open(&snapshot, None);
    paused.toggle_pause(start + Duration::from_millis(500));
    let frozen: Vec<Buffer> = far_apart
        .iter()
        .map(|&now| paint(&mut paused, &snapshot, true, now, area))
        .collect();
    assert_eq!(frozen[0], frozen[1], "a paused canvas draws the same frame");
    assert!(paused.next_deadline(&snapshot, true).is_none());
}

#[test]
fn reload_clears_a_stale_hover() {
    let mut app = app_with(fixture(4), Vec::new(), options(true, false));
    app.show_canvas();
    app.hover = Some(HitTarget::CanvasSheep { index: 1 });
    app.reload_runtime();
    assert!(
        app.hover.is_none(),
        "reload must not keep a hover from before"
    );
}

#[test]
fn paused_canvas_freezes_motion_and_asks_for_no_frames() {
    let mut app = app_with(fixture(6), Vec::new(), options(true, true));
    app.show_canvas();
    let _ = render(&mut app, 80, 24);
    app.canvas_key(key(KeyCode::Char(' ')));
    assert!(app.canvas.paused);
    assert!(
        app.next_frame_deadline().is_none(),
        "a paused canvas asks for no frames"
    );
    let first = text_of(&render(&mut app, 80, 24));
    std::thread::sleep(Duration::from_millis(30));
    let second = text_of(&render(&mut app, 80, 24));
    assert_eq!(
        first, second,
        "two frames drawn at different instants match"
    );
    assert!(first.contains("paused"));

    app.canvas_key(key(KeyCode::Char(' ')));
    assert!(!app.canvas.paused);
    assert!(
        app.next_frame_deadline().is_some(),
        "resuming schedules frames again"
    );
}

#[test]
fn a_still_flock_on_a_paused_canvas_requests_no_redraw_from_snapshots() {
    let mut app = app_with(fixture(3), Vec::new(), options(true, true));
    app.show_canvas();
    let _ = render(&mut app, 80, 24);
    app.canvas_key(key(KeyCode::Char(' ')));
    app.needs_redraw = false;
    app.tick(Instant::now() + Duration::from_millis(1_100));
    assert!(
        !app.needs_redraw,
        "an unchanged snapshot must not repaint the canvas"
    );
}

#[test]
fn keyboard_moves_the_selection_and_enter_opens_the_detail() {
    let mut app = app_with(fixture(6), Vec::new(), options(true, false));
    app.show_canvas();
    let _ = render(&mut app, 80, 24);
    let first = app.canvas.selected.expect("selected when opened");
    app.canvas_key(key(KeyCode::Right));
    let next = app.canvas.selected.expect("selected after moving");
    assert_ne!(first, next, "the right arrow moves to another sheep");
    app.canvas_key(key(KeyCode::Enter));
    assert_eq!(app.overlay, Overlay::None);
    assert_eq!(app.selected_bot_id, Some(next));
    assert_eq!(app.mode, Mode::Navigate);
}

#[test]
fn attach_key_opens_the_terminal_and_escape_closes_the_canvas() {
    let mut app = app_with(fixture(4), Vec::new(), options(true, false));
    app.show_canvas();
    app.canvas_key(key(KeyCode::Char('a')));
    assert_eq!(app.mode, Mode::Attach);
    app.show_canvas();
    app.handle_event(InputEvent::Key(key(KeyCode::Esc)), Instant::now());
    assert_eq!(app.overlay, Overlay::None);
}

#[test]
fn mouse_click_selects_and_double_click_opens() {
    let mut app = app_with(fixture(6), Vec::new(), options(true, false));
    app.show_canvas();
    let target = app.snapshot.bots[2].id;
    app.canvas_click(HitTarget::CanvasSheep { index: 2 }, false);
    assert_eq!(app.canvas.selected, Some(target));
    assert_eq!(app.overlay, Overlay::Canvas, "a single click only selects");
    app.canvas_click(HitTarget::CanvasSheep { index: 2 }, true);
    assert_eq!(
        app.overlay,
        Overlay::None,
        "a double click opens the detail"
    );
    assert_eq!(app.selected_bot_id, Some(target));
}

#[test]
fn a_real_click_on_a_scrolled_tile_selects_that_sheep() {
    let mut app = app_with(fixture(40), Vec::new(), options(true, false));
    app.show_canvas();
    let _ = render(&mut app, 80, 24);
    app.canvas_scroll(6);
    let _ = render(&mut app, 80, 24);
    let (index, rect) = app
        .hits
        .areas()
        .iter()
        .rev()
        .find_map(|area| match &area.target {
            HitTarget::CanvasSheep { index } => Some((*index, area.rect)),
            _ => None,
        })
        .expect("a sheep is visible after scrolling");
    assert!(app.canvas.scroll > 0, "the wheel scrolled the canvas");
    click(&mut app, rect.x, rect.y);
    assert_eq!(app.canvas.selected, Some(app.snapshot.bots[index].id));
    assert_eq!(
        app.overlay,
        Overlay::Canvas,
        "a tile click keeps the canvas open"
    );
    assert!(hit_rect_of(&app, index).is_some());
}

#[test]
fn clicking_empty_canvas_space_does_not_close_it() {
    let mut app = app_with(fixture(6), Vec::new(), options(true, false));
    app.show_canvas();
    let _ = render(&mut app, 80, 24);
    // The top-left header cell is canvas background, not a tile.
    click(&mut app, 0, 0);
    assert_eq!(app.overlay, Overlay::Canvas);
}

#[test]
fn space_pauses_the_clock_and_wheel_scrolls_without_moving_selection() {
    let mut app = app_with(fixture(40), Vec::new(), options(true, true));
    app.show_canvas();
    let _ = render(&mut app, 80, 24);
    let selected = app.canvas.selected;
    app.canvas_scroll(3);
    let _ = render(&mut app, 80, 24);
    assert!(app.canvas.scroll > 0, "the wheel moves the viewport");
    assert_eq!(
        app.canvas.selected, selected,
        "the wheel keeps the selection"
    );
    app.canvas_key(key(KeyCode::Char(' ')));
    assert!(app.canvas.paused);
    assert!(
        app.canvas_deadline().is_none(),
        "a paused canvas asks for no frames"
    );
}

#[test]
fn resize_keeps_selection_and_scroll_stays_within_content() {
    let mut app = app_with(fixture(30), Vec::new(), options(true, false));
    app.show_canvas();
    let _ = render(&mut app, 80, 24);
    app.canvas_key(key(KeyCode::Down));
    let selected = app.canvas.selected;
    let _ = render(&mut app, 120, 40);
    assert_eq!(app.canvas.selected, selected);
    app.canvas_key(key(KeyCode::PageDown));
    app.canvas_key(key(KeyCode::PageDown));
    let _ = render(&mut app, 80, 24);
    assert!(app.canvas.scroll <= app.canvas.max_scroll());
}

#[test]
fn tiny_terminals_show_a_resize_hint_instead_of_clipping() {
    let mut state = CanvasState::new(Instant::now());
    let snapshot = fixture(2);
    let buffer = paint(
        &mut state,
        &snapshot,
        true,
        Instant::now(),
        Rect::new(0, 0, 20, 6),
    );
    assert!(text_of(&buffer).contains("resize to at least"));
}

/// Prints the canvas as text at the two reference sizes, for review. It is not
/// a check: `cargo test -p sheeps canvas_frame_dump -- --ignored --nocapture`.
#[test]
#[ignore = "prints frames for review; not a check"]
fn canvas_frame_dump() {
    for (width, height) in [(80, 24), (120, 32)] {
        let mut app = app_with(fixture(8), Vec::new(), options(true, false));
        app.show_canvas();
        let buffer = render(&mut app, width, height);
        println!("--- canvas {width}x{height} ---\n{}", text_of(&buffer));
    }
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "the frame budget is only measured in release builds"
)]
fn frame_render_stays_within_the_budget() {
    let snapshot = fixture(12);
    let mut state = CanvasState::new(Instant::now());
    state.open(&snapshot, None);
    let area = Rect::new(0, 0, 80, 24);
    // The buffer is reused, as the TUI does, so only the draw itself is timed.
    let mut buffer = Buffer::empty(area);
    let mut hits = Vec::new();
    let mut samples = Vec::with_capacity(300);
    for _ in 0..300 {
        let start = Instant::now();
        let look = Look {
            palette: Palette::new(ColorLevel::NoColor),
            unicode: true,
            motion: true,
            now: start,
        };
        draw(
            &mut state,
            &snapshot,
            look,
            None,
            area,
            &mut buffer,
            &mut hits,
        );
        hits.clear();
        samples.push(start.elapsed());
    }
    samples.sort();
    let p99 = samples[(samples.len() * 99).div_ceil(100) - 1];
    assert!(
        p99 <= Duration::from_millis(16),
        "p99 of the canvas frame at 80x24: {p99:?}"
    );
}

#[test]
fn cjk_labels_truncate_by_display_width_at_80x24_and_120x32() {
    use super::render::{display_width, truncate_display_width};

    let cjk = "羊牧場テストプロジェクト";
    let clipped = truncate_display_width(cjk, 7);
    assert!(display_width(&clipped) <= 7);
    assert!(clipped.ends_with('…'));

    let mut snapshot = fixture(2);
    snapshot.bots[0].name = "東京牧場羊一".into();
    snapshot.bots[0].task = "日本語のタスクを実行中".into();
    for (w, h) in [(80, 24), (120, 32)] {
        let mut state = CanvasState::new(Instant::now());
        let buffer = paint(
            &mut state,
            &snapshot,
            true,
            Instant::now(),
            Rect::new(0, 0, w, h),
        );
        let rendered = text_of(&buffer);
        assert!(rendered.contains("foreman"));
        assert!(rendered.contains("東京"));
    }
}

#[test]
fn channel_pastures_and_pulse_kinds_are_projected() {
    use super::PulseKind;

    let mut snapshot = fixture(2);
    let b0 = snapshot.bots[0].id;
    let b1 = snapshot.bots[1].id;
    snapshot.workspaces = vec![WorkspaceView {
        workspace: "/tmp/ws".into(),
        name: "ws".into(),
        path: "/tmp/ws".into(),
        expanded: true,
        threads: vec![
            ThreadView {
                workspace: "/tmp/ws".into(),
                id: "/tmp/ws#design".into(),
                name: "design".into(),
                kind: ThreadKind::Channel,
                expanded: true,
                bot_ids: vec![b0],
                unread: 0,
            },
            ThreadView {
                workspace: "/tmp/ws".into(),
                id: "/tmp/ws#build".into(),
                name: "build".into(),
                kind: ThreadKind::Channel,
                expanded: true,
                bot_ids: vec![b1],
                unread: 0,
            },
        ],
        bot_ids: vec![b0, b1],
    }];

    let layout = Layout::build(&snapshot, 80);
    let labels: Vec<&str> = layout.pastures.iter().map(|p| p.label.as_str()).collect();
    assert!(labels.contains(&"ws#design"), "labels={labels:?}");
    assert!(labels.contains(&"ws#build"), "labels={labels:?}");

    assert_eq!(
        MessageEvent {
            from: Endpoint::Foreman,
            to: Endpoint::Sheep(b0),
            gate: false
        }
        .kind(),
        PulseKind::Human
    );
    assert_eq!(
        MessageEvent {
            from: Endpoint::Sheep(b0),
            to: Endpoint::Foreman,
            gate: false
        }
        .kind(),
        PulseKind::Sheep
    );
    assert_eq!(
        MessageEvent {
            from: Endpoint::Sheep(b0),
            to: Endpoint::Sheep(b1),
            gate: false
        }
        .kind(),
        PulseKind::SheepToSheep
    );
    assert_eq!(
        MessageEvent {
            from: Endpoint::Sheep(b0),
            to: Endpoint::Foreman,
            gate: true
        }
        .kind(),
        PulseKind::Gate
    );
}
