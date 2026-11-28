//! Canvas tests: layout stability, motion clock, every degradation mode and
//! the keyboard and mouse paths. Time is injected through `Look::now`, so
//! frames are reproducible; `ui::draw` (which reads the real clock) is only
//! used where the test does not depend on time.

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::layout::{Layout, roster_hash};
use super::motion::PULSE_MS;
use super::{CanvasState, Endpoint, Look, MessageEvent, draw};
use crate::tui::app::{App, TuiOptions};
use crate::tui::input::{HitTarget, InputEvent};
use crate::tui::runtime::{Approval, RuntimeEvent, RuntimePort, TerminalBinding};
use crate::tui::state::{
    Accessory, BotId, BotStatus, BotView, ConnectionState, Mode, Overlay, Snapshot, WorkspaceView,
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
                id: BotId::parse(&format!("01K46CANVAS{index:015}")).expect("id de fixture"),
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
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal de teste");
    terminal
        .draw(|frame| {
            let _ = ui::draw(app, frame);
        })
        .expect("draw de teste");
    terminal.backend().buffer().clone()
}

fn text_of(buffer: &Buffer) -> String {
    let area = buffer.area;
    (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn contains_symbol(buffer: &Buffer, wanted: &str) -> bool {
    text_of(buffer).contains(wanted)
}

#[test]
fn layout_is_deterministic_and_tiles_stay_inside_their_pasture() {
    let snapshot = fixture(9);
    let first = Layout::build(&snapshot, 80);
    assert_eq!(first, Layout::build(&snapshot, 80));
    assert_eq!(first.tiles.len(), 10, "nove ovelhas mais o capataz");
    for (index, tile) in first.tiles.iter().enumerate() {
        let corner = (tile.rect.x, tile.rect.y);
        let pasture = first
            .pastures
            .iter()
            .find(|pasture| pasture.rect.contains(corner.into()))
            .expect("tile dentro de um pasto");
        assert!(
            tile.rect.right() <= pasture.rect.right()
                && tile.rect.bottom() <= pasture.rect.bottom(),
            "tile {index} saiu do pasto"
        );
        for other in first.tiles.iter().skip(index + 1) {
            assert!(
                tile.rect.intersection(other.rect).is_empty(),
                "tiles sobrepostos"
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
    assert_eq!(layout.tiles[1].label, "sheep0", "nome em minúsculas");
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
    assert_ne!(narrow.tiles, wide.tiles, "largura nova reorganiza");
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
    let buffer = render(&mut app, 80, 24);
    let text = text_of(&buffer);
    assert!(text.contains("no sheep grazing yet"), "{text}");
    assert!(text.contains("bento"));
    assert!(text.contains("ctrl+k opens the palette"));
}

#[test]
fn renders_at_80x24_and_120x32_with_gates_and_header() {
    for (width, height) in [(80, 24), (120, 32)] {
        let mut app = app_with(fixture(8), Vec::new(), options(true, true));
        app.show_canvas();
        let buffer = render(&mut app, width, height);
        let text = text_of(&buffer);
        assert!(text.contains("canvas"), "{width}x{height}: {text}");
        assert!(text.contains("esc close"));
        assert!(text.contains("needs you"), "gate badge is text");
        assert!(text.contains("grazing"), "idle badge is text");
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
            "símbolo não ASCII no modo plano: {:?}",
            cell.symbol()
        );
    }
    let text = text_of(&buffer);
    assert!(text.contains("arrows move - enter open"));
}

#[test]
fn reduced_motion_renders_still_and_schedules_no_frames() {
    let snapshot = fixture(6);
    let mut app = app_with(snapshot.clone(), Vec::new(), options(true, false));
    app.show_canvas();
    assert!(app.canvas_deadline().is_none(), "motion off: nenhum quadro");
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
        "Working anima"
    );
    let mut idle = fixture(1);
    idle.bots[0].status = BotStatus::Idle;
    assert!(
        state.next_deadline(&idle, true).is_none(),
        "ocioso fica parado"
    );
}

#[test]
fn pulses_travel_are_drawn_and_expire_without_overflow() {
    let snapshot = fixture(6);
    let mut state = CanvasState::new(Instant::now());
    state.open(&snapshot, None);
    let start = Instant::now();
    let gate_to = Endpoint::Sheep(snapshot.bots[1].id);
    state.push_message(
        MessageEvent {
            from: Endpoint::Foreman,
            to: gate_to,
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
    assert!(contains_symbol(&mid, "◆"), "partícula de gate em trânsito");
    assert!(contains_symbol(&mid, "─"), "rota com caracteres de linha");
    let late = start + Duration::from_millis(PULSE_MS + 1);
    state.prune(late);
    assert_eq!(state.pulse_count(), 0, "pulso expira ao chegar");
    let after = paint(&mut state, &snapshot, true, late, area);
    assert!(!contains_symbol(&after, "◆"));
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
fn keyboard_moves_the_selection_and_enter_opens_the_detail() {
    let mut app = app_with(fixture(6), Vec::new(), options(true, false));
    app.show_canvas();
    let _ = render(&mut app, 80, 24);
    let first = app.canvas.selected.expect("selecionado ao abrir");
    app.canvas_key(key(KeyCode::Right));
    let next = app.canvas.selected.expect("selecionado depois de mover");
    assert_ne!(first, next, "seta direita muda a ovelha");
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
    assert_eq!(app.overlay, Overlay::Canvas, "clique simples só seleciona");
    app.canvas_click(HitTarget::CanvasSheep { index: 2 }, true);
    assert_eq!(app.overlay, Overlay::None, "duplo clique abre o detalhe");
    assert_eq!(app.selected_bot_id, Some(target));
}

#[test]
fn space_pauses_the_clock_and_wheel_scrolls_without_moving_selection() {
    let mut app = app_with(fixture(40), Vec::new(), options(true, true));
    app.show_canvas();
    let _ = render(&mut app, 80, 24);
    let selected = app.canvas.selected;
    app.canvas_scroll(3);
    let _ = render(&mut app, 80, 24);
    assert!(app.canvas.scroll > 0, "roda move a viewport");
    assert_eq!(app.canvas.selected, selected, "roda não move a seleção");
    app.canvas_key(key(KeyCode::Char(' ')));
    assert!(app.canvas.paused);
    assert!(app.canvas_deadline().is_none(), "pausado não pede quadros");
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
fn frame_render_stays_within_the_budget() {
    // Only meaningful with optimisations; debug builds run several times slower.
    if cfg!(debug_assertions) {
        return;
    }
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
        "p99 do frame do canvas em 80x24: {p99:?}"
    );
}
