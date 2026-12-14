//! Gesture normalization and hit-testing.
//!
//! Crossterm 0.29 does not deliver `DoubleClick`. The normalizer delays the simple click,
//! compares the stable identifier of the target and cancels the gesture on drag.

use std::time::{Duration, Instant};

use crossterm::event::{KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};

use super::commands::CommandId;

pub const DOUBLE_CLICK: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HitTarget {
    Bot {
        id: String,
    },
    Thread {
        id: String,
    },
    Workspace {
        id: String,
    },
    Section {
        id: String,
    },
    SidebarDivider,
    Terminal,
    AttachButton,
    ObserveButton,
    ApproveButton,
    RejectButton,
    Search,
    Palette,
    Goto,
    Help,
    Menu,
    AppMenu,
    Detach,
    Quit,
    OverlayEntry {
        index: usize,
    },
    OverlayBackdrop,
    Background,
    /// A sheep tile on the canvas; `index` points into `snapshot.bots`.
    CanvasSheep {
        index: usize,
    },
    /// Empty canvas space. It swallows clicks so they never reach the screen below.
    CanvasBackground,
    CapatazSlot,
    CapatazGate(&'static str),
    CapatazCreate,
    CapatazAdjust,
    CapatazDeny,
    WaitingCapacityPause,
    WaitingCapacityManage,
    WaitingCapacityCancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitLayer {
    Background = 0,
    Main = 1,
    Overlay = 2,
}

#[derive(Debug, Clone)]
pub struct HitArea {
    pub rect: Rect,
    pub target: HitTarget,
    pub layer: HitLayer,
}

#[derive(Debug, Clone, Default)]
pub struct HitMap {
    areas: Vec<HitArea>,
    generation: u64,
}

impl HitMap {
    /// Areas are registered from back to front and published at once.
    pub fn publish(&mut self, areas: Vec<HitArea>) {
        self.generation = self.generation.wrapping_add(1);
        self.areas = areas;
    }

    pub fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.areas.clear();
    }

    pub fn areas(&self) -> &[HitArea] {
        &self.areas
    }

    pub fn hit(&self, position: Position) -> Option<&HitArea> {
        // Overlays sit above everything; among equals the last published wins
        // (drawing publishes from back to front).
        self.areas
            .iter()
            .rev()
            .find(|area| area.layer == HitLayer::Overlay && area.rect.contains(position))
            .or_else(|| {
                self.areas
                    .iter()
                    .filter(|area| area.layer != HitLayer::Overlay)
                    .filter(|area| area.rect.contains(position))
                    .max_by_key(|area| area.layer as u8)
            })
    }

    pub fn target_at(&self, position: Position) -> Option<&HitTarget> {
        self.hit(position).map(|area| &area.target)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputEvent {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Paste(String),
    Resize,
    FocusLost,
    FocusGained,
    Tick,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gesture {
    Key(KeyEvent),
    Paste(String),
    Hover(Option<HitTarget>),
    Click(HitTarget),
    DoubleClick(HitTarget),
    ContextMenu {
        target: Option<HitTarget>,
        position: Position,
    },
    Drag {
        target: HitTarget,
        position: Position,
    },
    Scroll {
        target: Option<HitTarget>,
        delta: i16,
    },
    Resize,
    FocusLost,
    FocusGained,
    Tick,
}

#[derive(Debug, Default)]
pub struct GestureNormalizer {
    last_click: Option<(HitTarget, Instant)>,
    pressed: Option<(HitTarget, Position)>,
    hover: Option<HitTarget>,
}

impl GestureNormalizer {
    pub fn invalidate(&mut self) {
        self.pressed = None;
        self.last_click = None;
        self.hover = None;
    }

    /// Single clicks are delivered on press, so there is no pending deadline.
    pub fn deadline(&self) -> Option<Instant> {
        None
    }

    pub fn normalize(&mut self, event: InputEvent, hits: &HitMap, now: Instant) -> Option<Gesture> {
        match event {
            InputEvent::Key(key) => {
                self.invalidate();
                Some(Gesture::Key(key))
            }
            InputEvent::Paste(text) => Some(Gesture::Paste(text)),
            InputEvent::Resize => {
                self.invalidate();
                Some(Gesture::Resize)
            }
            InputEvent::FocusLost => {
                self.invalidate();
                Some(Gesture::FocusLost)
            }
            InputEvent::FocusGained => Some(Gesture::FocusGained),
            InputEvent::Tick => Some(Gesture::Tick),
            InputEvent::Mouse(mouse) => self.mouse(mouse, hits, now),
        }
    }

    fn mouse(&mut self, mouse: MouseEvent, hits: &HitMap, now: Instant) -> Option<Gesture> {
        if mouse
            .modifiers
            .contains(crossterm::event::KeyModifiers::CONTROL)
        {
            self.pressed = None;
            self.last_click = None;
            return None;
        }
        let position = Position::new(mouse.column, mouse.row);
        let target = hits.target_at(position).cloned();
        match mouse.kind {
            MouseEventKind::Moved => {
                // Most frequent mouse path (1003h sends every movement):
                // does not clone the target nor request a redraw if the hit stays the same.
                let changed = target.as_ref() != self.hover.as_ref();
                if changed {
                    self.hover = target;
                    Some(Gesture::Hover(self.hover.clone()))
                } else {
                    None
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.pressed = target.clone().map(|target| (target, position));
                self.hover = target.clone();
                let target = target?;
                // Selection and button actions happen on press so a click is
                // never perceived as lost while waiting for a timer. The
                // second press within the threshold upgrades to a double
                // click without replaying the single action.
                let double = self.last_click.as_ref().is_some_and(|(last, last_time)| {
                    last == &target && now.duration_since(*last_time) <= DOUBLE_CLICK
                });
                if double {
                    self.last_click = None;
                    Some(Gesture::DoubleClick(target))
                } else {
                    self.last_click = Some((target.clone(), now));
                    Some(Gesture::Click(target))
                }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                self.pressed = None;
                self.last_click = None;
                self.hover = target.clone();
                Some(Gesture::ContextMenu { target, position })
            }
            MouseEventKind::Up(MouseButton::Left) => {
                self.pressed.take()?;
                let changed = target != self.hover;
                if changed {
                    self.hover = target.clone();
                    Some(Gesture::Hover(target))
                } else {
                    None
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                let (pressed_target, pressed_position) = self.pressed.clone()?;
                self.last_click = None;
                (pressed_position != position).then_some(Gesture::Drag {
                    target: pressed_target,
                    position,
                })
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                self.last_click = None;
                let delta = if mouse.kind == MouseEventKind::ScrollUp {
                    -1
                } else {
                    1
                };
                Some(Gesture::Scroll { target, delta })
            }
            MouseEventKind::ScrollLeft => Some(Gesture::Scroll { target, delta: -1 }),
            MouseEventKind::ScrollRight => Some(Gesture::Scroll { target, delta: 1 }),
            MouseEventKind::Down(_) | MouseEventKind::Up(_) | MouseEventKind::Drag(_) => None,
        }
    }
}

/// Converts a key into a byte sequence for the attached CLI.
/// `None` means the TUI must handle the key; never swallow `Esc`/`q`.
pub fn key_to_bytes(event: KeyEvent) -> Option<Vec<u8>> {
    use crossterm::event::{KeyCode, KeyModifiers};
    let ctrl = event.modifiers.contains(KeyModifiers::CONTROL);
    let alt = event.modifiers.contains(KeyModifiers::ALT);
    let mut out = Vec::new();
    if alt && !ctrl {
        out.push(0x1b);
    }
    match event.code {
        KeyCode::Char(ch) if ctrl && ch.eq_ignore_ascii_case(&'c') => out.push(3),
        KeyCode::Char(ch) if ctrl && ch.eq_ignore_ascii_case(&'d') => out.push(4),
        KeyCode::Char(ch) if ctrl && ch.eq_ignore_ascii_case(&'z') => out.push(26),
        KeyCode::Char(ch) if ctrl && ch.is_ascii_alphabetic() => {
            out.push(ch.to_ascii_lowercase() as u8 - b'a' + 1)
        }
        KeyCode::Char(ch) => {
            let mut buffer = [0; 4];
            out.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
        }
        KeyCode::Enter => out.push(b'\r'),
        KeyCode::Backspace => out.push(8),
        KeyCode::Tab => out.push(b'\t'),
        KeyCode::BackTab => out.extend_from_slice(b"\x1b[Z"),
        KeyCode::Esc => out.push(0x1b),
        KeyCode::Up => out.extend_from_slice(if event.modifiers.contains(KeyModifiers::ALT) {
            b"\x1b[1;3A"
        } else {
            b"\x1b[A"
        }),
        KeyCode::Down => out.extend_from_slice(if event.modifiers.contains(KeyModifiers::ALT) {
            b"\x1b[1;3B"
        } else {
            b"\x1b[B"
        }),
        KeyCode::Right => out.extend_from_slice(if event.modifiers.contains(KeyModifiers::ALT) {
            b"\x1b[1;3C"
        } else {
            b"\x1b[C"
        }),
        KeyCode::Left => out.extend_from_slice(if event.modifiers.contains(KeyModifiers::ALT) {
            b"\x1b[1;3D"
        } else {
            b"\x1b[D"
        }),
        KeyCode::Home => out.extend_from_slice(b"\x1b[H"),
        KeyCode::End => out.extend_from_slice(b"\x1b[F"),
        KeyCode::PageUp => out.extend_from_slice(b"\x1b[5~"),
        KeyCode::PageDown => out.extend_from_slice(b"\x1b[6~"),
        KeyCode::Delete => out.extend_from_slice(b"\x1b[3~"),
        KeyCode::Insert => out.extend_from_slice(b"\x1b[2~"),
        KeyCode::F(number) => {
            let code = match number {
                1 => "P",
                2 => "Q",
                3 => "R",
                4 => "S",
                5 => "15~",
                6 => "17~",
                7 => "18~",
                8 => "19~",
                9 => "20~",
                10 => "21~",
                11 => "23~",
                12 => "24~",
                _ => return None,
            };
            if code.ends_with('~') {
                out.extend_from_slice(format!("\x1b[{code}").as_bytes());
            } else {
                out.extend_from_slice(format!("\x1bO{code}").as_bytes());
            }
        }
        KeyCode::CapsLock
        | KeyCode::ScrollLock
        | KeyCode::NumLock
        | KeyCode::PrintScreen
        | KeyCode::Pause
        | KeyCode::Menu
        | KeyCode::KeypadBegin
        | KeyCode::Media(_)
        | KeyCode::Modifier(_) => return None,
        KeyCode::Null => out.push(0),
    }
    Some(out)
}

/// Forwards to the attached CLI only what it requested in the VT mouse mode.
/// Without this, mouse movement was echoed (and reprocessed by the parser) even
/// when the CLI had not requested mouse events.
pub fn mouse_mode_allows(mode: vt100::MouseProtocolMode, kind: MouseEventKind) -> bool {
    use vt100::MouseProtocolMode;
    match mode {
        MouseProtocolMode::None => false,
        MouseProtocolMode::Press => matches!(
            kind,
            MouseEventKind::Down(_)
                | MouseEventKind::ScrollUp
                | MouseEventKind::ScrollDown
                | MouseEventKind::ScrollLeft
                | MouseEventKind::ScrollRight
        ),
        MouseProtocolMode::PressRelease => matches!(
            kind,
            MouseEventKind::Down(_)
                | MouseEventKind::Up(_)
                | MouseEventKind::ScrollUp
                | MouseEventKind::ScrollDown
                | MouseEventKind::ScrollLeft
                | MouseEventKind::ScrollRight
        ),
        MouseProtocolMode::ButtonMotion => !matches!(kind, MouseEventKind::Moved),
        MouseProtocolMode::AnyMotion => true,
    }
}

/// Simple mouse forwarding in SGR 1006. The future adapter must check the
/// mode requested by the CLI before enabling this path.
pub fn mouse_to_bytes(event: MouseEvent, origin: Position) -> Vec<u8> {
    let x = event.column.saturating_sub(origin.x).saturating_add(1);
    let y = event.row.saturating_sub(origin.y).saturating_add(1);
    let (code, release) = match event.kind {
        MouseEventKind::Down(MouseButton::Left) => (0, false),
        MouseEventKind::Down(MouseButton::Middle) => (1, false),
        MouseEventKind::Down(MouseButton::Right) => (2, false),
        MouseEventKind::Up(MouseButton::Left) => (0, true),
        MouseEventKind::Up(MouseButton::Middle) => (1, true),
        MouseEventKind::Up(MouseButton::Right) => (2, true),
        MouseEventKind::Drag(MouseButton::Left) => (32, false),
        MouseEventKind::Drag(MouseButton::Middle) => (33, false),
        MouseEventKind::Drag(MouseButton::Right) => (34, false),
        MouseEventKind::Moved => (35, false),
        MouseEventKind::ScrollUp => (64, false),
        MouseEventKind::ScrollDown => (65, false),
        MouseEventKind::ScrollLeft => (66, false),
        MouseEventKind::ScrollRight => (67, false),
    };
    let modifier = u8::from(
        event
            .modifiers
            .contains(crossterm::event::KeyModifiers::SHIFT),
    ) * 4
        + u8::from(
            event
                .modifiers
                .contains(crossterm::event::KeyModifiers::ALT),
        ) * 8
        + u8::from(
            event
                .modifiers
                .contains(crossterm::event::KeyModifiers::CONTROL),
        ) * 16;
    let button = if release { 'm' } else { 'M' };
    format!("\x1b[<{};{};{}{}", code + modifier, x, y, button).into_bytes()
}

pub fn execute_hit(target: &HitTarget, hits: &HitMap) -> Option<CommandId> {
    let _ = hits;
    match target {
        HitTarget::Bot { .. }
        | HitTarget::Thread { .. }
        | HitTarget::Workspace { .. }
        | HitTarget::Section { .. }
        | HitTarget::OverlayEntry { .. }
        | HitTarget::SidebarDivider
        | HitTarget::CanvasSheep { .. }
        | HitTarget::CanvasBackground
        | HitTarget::Background => None,
        HitTarget::Terminal | HitTarget::ObserveButton => Some(CommandId::Observe),
        HitTarget::AttachButton => Some(CommandId::Attach),
        HitTarget::ApproveButton => Some(CommandId::Approve),
        HitTarget::RejectButton => Some(CommandId::Reject),
        HitTarget::Search => Some(CommandId::Search),
        HitTarget::Palette => Some(CommandId::Palette),
        HitTarget::Goto => Some(CommandId::Goto),
        HitTarget::Help => Some(CommandId::Help),
        HitTarget::Menu => Some(CommandId::Menu),
        HitTarget::AppMenu => Some(CommandId::AppMenu),
        HitTarget::Detach => Some(CommandId::DetachTui),
        HitTarget::Quit => Some(CommandId::Quit),
        HitTarget::OverlayBackdrop => Some(CommandId::CloseOverlay),
        HitTarget::CapatazSlot => Some(CommandId::Capataz),
        HitTarget::WaitingCapacityManage => Some(CommandId::Accounts),
        HitTarget::CapatazGate(_)
        | HitTarget::CapatazCreate
        | HitTarget::CapatazAdjust
        | HitTarget::CapatazDeny
        | HitTarget::WaitingCapacityPause
        | HitTarget::WaitingCapacityCancel => None,
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }
    use super::*;
    use crossterm::event::MouseButton;

    fn key(code: crossterm::event::KeyCode) -> KeyEvent {
        KeyEvent::new(code, crossterm::event::KeyModifiers::NONE)
    }

    #[test]
    fn retangulo_e_half_open() {
        let rect = Rect::new(2, 3, 4, 2);
        assert!(rect.contains(Position::new(5, 4)));
        assert!(!rect.contains(Position::new(6, 4)));
        assert!(!rect.contains(Position::new(2, 5)));
    }

    #[test]
    fn overlay_has_priority() {
        let mut hits = HitMap::default();
        hits.publish(vec![
            HitArea {
                rect: Rect::new(0, 0, 20, 10),
                target: HitTarget::Terminal,
                layer: HitLayer::Main,
            },
            HitArea {
                rect: Rect::new(0, 0, 20, 10),
                target: HitTarget::OverlayBackdrop,
                layer: HitLayer::Overlay,
            },
        ]);
        assert_eq!(
            hits.target_at(Position::new(1, 1)),
            Some(&HitTarget::OverlayBackdrop)
        );
    }

    #[test]
    fn single_click_is_delivered_on_press() {
        let mut hits = HitMap::default();
        hits.publish(vec![HitArea {
            rect: Rect::new(0, 0, 8, 2),
            target: HitTarget::Bot { id: "a".into() },
            layer: HitLayer::Main,
        }]);
        let mut normalizer = GestureNormalizer::default();
        let start = Instant::now();
        let down = mouse(MouseEventKind::Down(MouseButton::Left), 1, 0);
        assert_eq!(
            normalizer.normalize(InputEvent::Mouse(down), &hits, start),
            Some(Gesture::Click(HitTarget::Bot { id: "a".into() }))
        );
        let up = mouse(MouseEventKind::Up(MouseButton::Left), 1, 0);
        assert_eq!(
            normalizer.normalize(
                InputEvent::Mouse(up),
                &hits,
                start + Duration::from_millis(10)
            ),
            None
        );
        assert_eq!(
            normalizer.normalize(InputEvent::Tick, &hits, start + Duration::from_millis(500)),
            Some(Gesture::Tick)
        );
    }

    #[test]
    fn second_click_on_same_target_becomes_double_click() {
        let mut hits = HitMap::default();
        hits.publish(vec![HitArea {
            rect: Rect::new(0, 0, 8, 2),
            target: HitTarget::Bot { id: "a".into() },
            layer: HitLayer::Main,
        }]);
        let mut normalizer = GestureNormalizer::default();
        let start = Instant::now();
        assert_eq!(
            normalizer.normalize(
                InputEvent::Mouse(mouse(MouseEventKind::Down(MouseButton::Left), 1, 0)),
                &hits,
                start
            ),
            Some(Gesture::Click(HitTarget::Bot { id: "a".into() }))
        );
        normalizer.normalize(
            InputEvent::Mouse(mouse(MouseEventKind::Up(MouseButton::Left), 1, 0)),
            &hits,
            start,
        );
        assert_eq!(
            normalizer.normalize(
                InputEvent::Mouse(mouse(MouseEventKind::Down(MouseButton::Left), 1, 0)),
                &hits,
                start + Duration::from_millis(200)
            ),
            Some(Gesture::DoubleClick(HitTarget::Bot { id: "a".into() }))
        );
    }

    #[test]
    fn right_click_emits_context_menu_for_target_and_background() {
        let mut hits = HitMap::default();
        hits.publish(vec![HitArea {
            rect: Rect::new(0, 0, 8, 2),
            target: HitTarget::Bot { id: "a".into() },
            layer: HitLayer::Main,
        }]);
        let mut normalizer = GestureNormalizer::default();
        let down = mouse(MouseEventKind::Down(MouseButton::Right), 1, 0);
        assert_eq!(
            normalizer.normalize(InputEvent::Mouse(down), &hits, Instant::now()),
            Some(Gesture::ContextMenu {
                target: Some(HitTarget::Bot { id: "a".into() }),
                position: Position::new(1, 0),
            })
        );
        let background = mouse(MouseEventKind::Down(MouseButton::Right), 40, 9);
        assert_eq!(
            normalizer.normalize(InputEvent::Mouse(background), &hits, Instant::now()),
            Some(Gesture::ContextMenu {
                target: None,
                position: Position::new(40, 9),
            })
        );
    }

    #[test]
    fn drag_after_press_emits_drag() {
        let mut hits = HitMap::default();
        hits.publish(vec![HitArea {
            rect: Rect::new(0, 0, 20, 5),
            target: HitTarget::Terminal,
            layer: HitLayer::Main,
        }]);
        let mut normalizer = GestureNormalizer::default();
        let start = Instant::now();
        normalizer.normalize(
            InputEvent::Mouse(mouse(MouseEventKind::Down(MouseButton::Left), 2, 2)),
            &hits,
            start,
        );
        assert!(matches!(
            normalizer.normalize(
                InputEvent::Mouse(mouse(MouseEventKind::Drag(MouseButton::Left), 3, 2)),
                &hits,
                start
            ),
            Some(Gesture::Drag { .. })
        ));
        assert_eq!(
            normalizer.normalize(InputEvent::Tick, &hits, start + Duration::from_secs(1)),
            Some(Gesture::Tick)
        );
    }

    #[test]
    fn multi_event_drag_keeps_emitting_until_release() {
        let mut hits = HitMap::default();
        hits.publish(vec![HitArea {
            rect: Rect::new(20, 0, 1, 20),
            target: HitTarget::SidebarDivider,
            layer: HitLayer::Main,
        }]);
        let mut normalizer = GestureNormalizer::default();
        let start = Instant::now();
        normalizer.normalize(
            InputEvent::Mouse(mouse(MouseEventKind::Down(MouseButton::Left), 20, 5)),
            &hits,
            start,
        );
        for x in [21_u16, 23, 26] {
            assert_eq!(
                normalizer.normalize(
                    InputEvent::Mouse(mouse(MouseEventKind::Drag(MouseButton::Left), x, 5)),
                    &hits,
                    start,
                ),
                Some(Gesture::Drag {
                    target: HitTarget::SidebarDivider,
                    position: Position::new(x, 5),
                })
            );
        }
        normalizer.normalize(
            InputEvent::Mouse(mouse(MouseEventKind::Up(MouseButton::Left), 26, 5)),
            &hits,
            start,
        );
        assert_eq!(
            normalizer.normalize(
                InputEvent::Mouse(mouse(MouseEventKind::Drag(MouseButton::Left), 27, 5)),
                &hits,
                start,
            ),
            None
        );
    }

    #[test]
    fn resize_invalidate_gestures() {
        let mut normalizer = GestureNormalizer {
            pressed: Some((HitTarget::Terminal, Position::ORIGIN)),
            last_click: Some((HitTarget::Terminal, Instant::now())),
            hover: Some(HitTarget::Terminal),
        };
        normalizer.normalize(InputEvent::Resize, &HitMap::default(), Instant::now());
        assert!(normalizer.pressed.is_none());
        assert!(normalizer.last_click.is_none());
        assert!(normalizer.hover.is_none());
    }

    #[test]
    fn mouse_sgr_uses_relative_coordinates() {
        let event = mouse(MouseEventKind::Down(MouseButton::Left), 12, 8);
        assert_eq!(mouse_to_bytes(event, Position::new(10, 5)), b"\x1b[<0;3;4M");
    }

    #[test]
    fn mouse_is_only_forwarded_in_the_mode_requested_by_the_cli() {
        use vt100::MouseProtocolMode;

        assert!(!mouse_mode_allows(
            MouseProtocolMode::None,
            MouseEventKind::Down(MouseButton::Left)
        ));
        assert!(!mouse_mode_allows(
            MouseProtocolMode::PressRelease,
            MouseEventKind::Moved
        ));
        assert!(mouse_mode_allows(
            MouseProtocolMode::ButtonMotion,
            MouseEventKind::Drag(MouseButton::Left)
        ));
        assert!(mouse_mode_allows(
            MouseProtocolMode::AnyMotion,
            MouseEventKind::Moved
        ));
    }

    #[test]
    fn attach_forwards_esc_and_q() {
        assert_eq!(
            key_to_bytes(key(crossterm::event::KeyCode::Esc)),
            Some(vec![0x1b])
        );
        assert_eq!(
            key_to_bytes(key(crossterm::event::KeyCode::Char('q'))),
            Some(b"q".to_vec())
        );
        assert_eq!(
            key_to_bytes(KeyEvent::new(
                crossterm::event::KeyCode::Char('c'),
                crossterm::event::KeyModifiers::CONTROL
            )),
            Some(vec![3])
        );
    }
}
