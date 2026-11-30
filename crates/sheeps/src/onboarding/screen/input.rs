//! Keyboard, mouse and hit-testing for the onboarding screen.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use sheeps_core::models::ModelTier;

use super::chat::Message;
use super::model::{
    Action, CLI_VISIBLE, MouseDragMode, PICKER_VISIBLE, Picker, PickerKind, Screen, SheepPhase,
    Stage,
};
use crate::text_editor::DEFAULT_MAX_VISIBLE_ROWS;

const DOUBLE_CLICK: Duration = Duration::from_millis(400);

impl Screen {
    /// Handles a normalized key event.
    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.code != KeyCode::Esc {
            self.deferred_once = false;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            if self.detail.is_none()
                && self.picker.is_none()
                && self.stage.has_composer()
                && !self.input.is_empty()
            {
                self.input.clear();
                self.needs_redraw = true;
                return;
            }
            self.quit = true;
            return;
        }
        if self.detail.is_some() {
            match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('x') => self.close_detail(),
                _ => {}
            }
            return;
        }
        if self.picker.is_some() {
            self.handle_picker_key(key);
            return;
        }
        match self.stage {
            Stage::Arriving => {
                self.arrival.complete();
                self.needs_redraw = true;
            }
            Stage::Welcome => match key.code {
                KeyCode::Enter => self.start(),
                KeyCode::Char('?') => self.explain_welcome(),
                KeyCode::Esc => self.defer(),
                _ => {}
            },
            Stage::CliSelect => match key.code {
                KeyCode::Up | KeyCode::Char('k') => self.move_cli(-1),
                KeyCode::Down | KeyCode::Char('j') => self.move_cli(1),
                KeyCode::PageUp => self.move_cli(-(CLI_VISIBLE as isize)),
                KeyCode::PageDown => self.move_cli(CLI_VISIBLE as isize),
                KeyCode::Enter | KeyCode::Char('s') => self.confirm_cli(),
                KeyCode::Char('r') => self.rescan(),
                KeyCode::Char('?') => self.explain_cli(),
                KeyCode::Esc => self.defer(),
                _ => {}
            },
            Stage::Blocked | Stage::WaitingInput => match key.code {
                KeyCode::Enter | KeyCode::Char('?') => self.open_problem(),
                KeyCode::Char('r') => self.rescan(),
                KeyCode::Esc => self.defer(),
                _ => {}
            },
            Stage::Brain => match key.code {
                KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => self.move_brain(-1),
                KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => self.move_brain(1),
                KeyCode::Char('1') => self.open_picker(PickerKind::Tier(ModelTier::Simple)),
                KeyCode::Char('2') => self.open_picker(PickerKind::Tier(ModelTier::Medium)),
                KeyCode::Char('3') => self.open_picker(PickerKind::Tier(ModelTier::Complex)),
                KeyCode::Char('4') => self.open_picker(PickerKind::Fallback),
                KeyCode::Char('0') => self.clear_fallback(),
                KeyCode::Enter | KeyCode::Char('s') => self.accept_brain(),
                KeyCode::Char('?') => self.explain_brain(),
                KeyCode::Esc => self.defer(),
                _ => {}
            },
            Stage::Activating => {}
            Stage::TeamChat | Stage::Adjusting => self.handle_composer_key(key, ctrl),
            Stage::Proposal => match key.code {
                KeyCode::Char('a') => self.proposal_create(),
                KeyCode::Char('e') => self.adjust(),
                KeyCode::Char('d') => self.restart(),
                KeyCode::Enter => self.proposal_detail(),
                KeyCode::Tab => self.focus_next_sheep(1),
                KeyCode::BackTab => self.focus_next_sheep(-1),
                KeyCode::Char('c') => self.edit_sheep(self.sheep_question),
                KeyCode::Char('m') => self.edit_sheep_model(self.sheep_question),
                KeyCode::Char('k') => {
                    self.picker = Some(Picker::new(PickerKind::SheepChannel(self.sheep_question)));
                    self.needs_redraw = true;
                }
                KeyCode::PageUp => self.scroll_timeline(5),
                KeyCode::PageDown => self.scroll_timeline(-5),
                KeyCode::Esc => self.defer(),
                _ => {}
            },
            Stage::BotsTalk => match key.code {
                KeyCode::Enter | KeyCode::Char('n') | KeyCode::Char('s') => self.answer_bots(false),
                KeyCode::Char('y') => self.answer_bots(true),
                KeyCode::Esc => self.defer(),
                _ => {}
            },
            Stage::SheepBrain | Stage::SheepModel | Stage::SheepChannel => match key.code {
                KeyCode::Up | KeyCode::Char('k') => self.move_sheep(-1),
                KeyCode::Down | KeyCode::Char('j') => self.move_sheep(1),
                KeyCode::Enter => self.choose_sheep_row(self.sheep_focus),
                KeyCode::Char('s') => self.skip_sheep(),
                KeyCode::Char('c') => {
                    let kind = match self.sheep_phase {
                        SheepPhase::Brain => PickerKind::SheepCli(self.sheep_question),
                        SheepPhase::Model => PickerKind::SheepModel(self.sheep_question),
                        SheepPhase::Channel => PickerKind::SheepChannel(self.sheep_question),
                    };
                    self.open_picker(kind);
                }
                KeyCode::Esc => self.defer(),
                _ => {}
            },
            Stage::Confirming => match key.code {
                KeyCode::Char('a') => self.confirm_create(),
                KeyCode::Char('d') => self.deny_confirmation(),
                KeyCode::Enter => self.proposal_detail(),
                KeyCode::PageUp => self.scroll_timeline(5),
                KeyCode::PageDown => self.scroll_timeline(-5),
                KeyCode::Esc => self.defer(),
                _ => {}
            },
            Stage::Creating => {}
            Stage::Done => match key.code {
                KeyCode::Enter | KeyCode::Char('q') | KeyCode::Esc => {
                    self.quit = true;
                }
                _ => {}
            },
            Stage::Failed => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => self.quit = true,
                KeyCode::Enter => {
                    if self.proposal().is_some() {
                        self.deny_confirmation();
                    } else {
                        self.stage = Stage::TeamChat;
                    }
                }
                _ => {}
            },
        }
        self.needs_redraw = true;
    }

    fn handle_composer_key(&mut self, key: KeyEvent, ctrl: bool) {
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let wrap_width = self.composer_wrap_width();
        if ctrl {
            match key.code {
                KeyCode::Char('a') | KeyCode::Char('A') => self.input.select_all(),
                KeyCode::Char('v') | KeyCode::Char('V') => {
                    if let Ok(pasted) = crate::clipboard::paste() {
                        self.paste_into_composer(&pasted);
                    }
                }
                KeyCode::Char('w') | KeyCode::Char('W') | KeyCode::Backspace => {
                    self.input.delete_word_backward();
                    self.ensure_composer_cursor_visible();
                }
                KeyCode::Left => {
                    self.input.move_home(shift);
                    self.ensure_composer_cursor_visible();
                }
                KeyCode::Right => {
                    self.input.move_end(shift);
                    self.ensure_composer_cursor_visible();
                }
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Enter if shift || alt => {
                self.input.insert_newline();
                self.ensure_composer_cursor_visible();
            }
            KeyCode::Enter => self.send_composer(),
            KeyCode::Char(ch) => {
                self.input.insert_char(ch);
                self.ensure_composer_cursor_visible();
            }
            KeyCode::Backspace => {
                self.input.backspace();
                self.ensure_composer_cursor_visible();
            }
            KeyCode::Delete => {
                self.input.delete();
                self.ensure_composer_cursor_visible();
            }
            KeyCode::Left => {
                self.input.move_left(shift);
                self.ensure_composer_cursor_visible();
            }
            KeyCode::Right => {
                self.input.move_right(shift);
                self.ensure_composer_cursor_visible();
            }
            KeyCode::Up => {
                self.input.move_up(wrap_width, shift);
                self.ensure_composer_cursor_visible();
            }
            KeyCode::Down => {
                self.input.move_down(wrap_width, shift);
                self.ensure_composer_cursor_visible();
            }
            KeyCode::Home => {
                self.input.move_home(shift);
                self.ensure_composer_cursor_visible();
            }
            KeyCode::End => {
                self.input.move_end(shift);
                self.ensure_composer_cursor_visible();
            }
            KeyCode::PageUp => self.scroll_timeline(5),
            KeyCode::PageDown => self.scroll_timeline(-5),
            KeyCode::Esc => self.defer(),
            _ => {}
        }
    }

    fn paste_into_composer(&mut self, text: &str) {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let clean: String = normalized
            .chars()
            .filter(|&ch| ch == '\n' || ch == '\t' || !ch.is_control())
            .collect();
        if !clean.is_empty() {
            self.input.insert_str(&clean);
            self.ensure_composer_cursor_visible();
        }
    }

    fn handle_picker_key(&mut self, key: KeyEvent) {
        let max = PICKER_VISIBLE;
        match key.code {
            KeyCode::Esc => {
                self.picker = None;
            }
            KeyCode::Enter => self.choose_picker_row(),
            KeyCode::Up => self.move_picker(-1),
            KeyCode::Down => self.move_picker(1),
            KeyCode::PageUp => self.move_picker(-(max as isize)),
            KeyCode::PageDown => self.move_picker(max as isize),
            KeyCode::Backspace => {
                if let Some(picker) = self.picker.as_mut() {
                    picker.query.pop();
                    picker.selected = 0;
                    picker.scroll = 0;
                }
            }
            KeyCode::Char(ch) if !ch.is_control() => {
                if let Some(picker) = self.picker.as_mut() {
                    picker.query.push(ch);
                    picker.selected = 0;
                    picker.scroll = 0;
                }
            }
            _ => {}
        }
        self.needs_redraw = true;
    }

    /// Rows of the current per-sheep question.
    pub fn sheep_options(&self) -> Vec<String> {
        match self.sheep_phase {
            SheepPhase::Brain => self.cli_ids.clone(),
            SheepPhase::Model => self
                .sheep_model_options(self.sheep_question)
                .into_iter()
                .map(|choice| choice.label())
                .collect(),
            SheepPhase::Channel => self
                .proposal()
                .map(|proposal| proposal.channels.clone())
                .unwrap_or_default(),
        }
    }

    fn move_sheep(&mut self, delta: isize) {
        let count = self.sheep_options().len();
        if count == 0 {
            return;
        }
        self.sheep_focus =
            ((self.sheep_focus as isize + delta).rem_euclid(count as isize)) as usize;
    }

    fn choose_sheep_row(&mut self, index: usize) {
        match self.sheep_phase {
            SheepPhase::Brain => {
                let Some(value) = self.cli_ids.get(index).cloned() else {
                    return;
                };
                self.answer_sheep_cli(&value);
            }
            SheepPhase::Model => {
                let Some(value) = self
                    .sheep_model_options(self.sheep_question)
                    .get(index)
                    .cloned()
                else {
                    return;
                };
                self.answer_sheep_model(value.value());
            }
            SheepPhase::Channel => {
                let Some(value) = self
                    .proposal()
                    .and_then(|proposal| proposal.channels.get(index))
                    .cloned()
                else {
                    return;
                };
                self.answer_sheep_channel(&value);
            }
        }
    }

    fn open_picker(&mut self, kind: PickerKind) {
        self.picker = Some(Picker::new(kind));
        self.needs_redraw = true;
    }

    fn choose_picker_row(&mut self) {
        let index = self
            .picker
            .as_ref()
            .map(|picker| picker.selected)
            .unwrap_or(0);
        let options = self.picker_options();
        let Some(choice) = options.get(index).cloned() else {
            return;
        };
        let kind = self.picker.as_ref().map(|picker| picker.kind.clone());
        self.picker = None;
        match kind {
            Some(PickerKind::Tier(tier)) => {
                self.plan.set(tier, choice.value());
                let engine = self.engine.clone().unwrap_or_default();
                self.degraded_models = !self
                    .engine_models(&engine)
                    .is_some_and(|models| models.has_models());
            }
            Some(PickerKind::Fallback) => {
                if let Some(value) = choice.value() {
                    self.fallback = Some(value);
                }
            }
            Some(PickerKind::SheepCli(index)) => {
                let Some(value) = choice.value() else {
                    return;
                };
                if self.stage == Stage::Proposal {
                    self.set_sheep_cli_from_card(index, &value);
                } else {
                    self.answer_sheep_cli(&value);
                }
            }
            Some(PickerKind::SheepModel(index)) => {
                if self.stage == Stage::Proposal {
                    let Some(name) = self
                        .proposal()
                        .and_then(|proposal| proposal.sheep.get(index))
                        .map(|sheep| sheep.name.clone())
                    else {
                        return;
                    };
                    if let Some(proposal) = self.ctx.draft.proposal.as_mut() {
                        proposal.set_sheep_model(&name, choice.value());
                    }
                    self.sheep_question = index;
                    self.push(Message::bento(format!(
                        "`{name}` model updated to {}",
                        choice.label()
                    )));
                    self.stage = Stage::Proposal;
                    self.save_draft();
                } else {
                    self.sheep_question = index;
                    self.answer_sheep_model(choice.value());
                }
            }
            Some(PickerKind::SheepChannel(index)) => {
                let Some(value) = choice.value() else {
                    return;
                };
                if self.stage == Stage::Proposal {
                    self.set_sheep_channel_from_card(index, &value);
                } else {
                    self.sheep_question = index;
                    self.answer_sheep_channel(&value);
                }
            }
            None => {}
        }
    }

    fn move_picker(&mut self, delta: isize) {
        let count = self.picker_options().len();
        if count == 0 {
            return;
        }
        if let Some(picker) = self.picker.as_mut() {
            let max = count - 1;
            let next = picker.selected as isize + delta;
            picker.selected = next.clamp(0, max as isize) as usize;
        }
        self.clamp_picker_scroll();
    }

    fn move_cli(&mut self, delta: isize) {
        if self.cli_ids.is_empty() {
            return;
        }
        let max = self.cli_ids.len() as isize - 1;
        let next = (self.cli_selected as isize + delta).clamp(0, max);
        self.cli_selected = next as usize;
        self.clamp_cli_scroll();
    }

    fn move_brain(&mut self, delta: isize) {
        self.brain_focus = ((self.brain_focus as isize + delta).rem_euclid(4)) as usize;
    }

    fn focus_next_sheep(&mut self, delta: isize) {
        let count = self
            .proposal()
            .map(|proposal| proposal.sheep.len())
            .unwrap_or(0);
        if count == 0 {
            return;
        }
        self.sheep_question =
            ((self.sheep_question as isize + delta).rem_euclid(count as isize)) as usize;
    }

    fn scroll_timeline(&mut self, delta: isize) {
        let next = self.timeline_scroll as isize + delta;
        self.timeline_scroll = next.max(0) as usize;
    }

    /// Handles a click or double click on a published action.
    pub fn activate_action(&mut self, action: Action, double: bool) {
        match action {
            Action::Start => self.start(),
            Action::CliConfirm => self.confirm_cli(),
            Action::BrainAccept => self.accept_brain(),
            Action::ExplainProblem => self.open_problem(),
            Action::CliRow(index) => {
                self.cli_selected = index.min(self.cli_ids.len().saturating_sub(1));
                self.clamp_cli_scroll();
                if double {
                    self.confirm_cli();
                }
            }
            Action::CliRescan => self.rescan(),
            Action::ExplainCli => self.explain_cli(),
            Action::ExplainBrain => self.explain_brain(),
            Action::ExplainWelcome => self.explain_welcome(),
            Action::Defer => self.defer(),
            Action::Tier(tier) => self.open_picker(PickerKind::Tier(tier)),
            Action::FallbackRow => self.open_picker(PickerKind::Fallback),
            Action::FallbackClear => self.clear_fallback(),
            Action::PickerRow(index) => {
                if let Some(picker) = self.picker.as_mut() {
                    picker.selected = index;
                }
                self.choose_picker_row();
            }
            Action::PickerClose => self.picker = None,
            Action::ProposalCreate => self.proposal_create(),
            Action::ProposalAdjust => self.adjust(),
            Action::ProposalRestart => self.restart(),
            Action::ProposalDetails => self.proposal_detail(),
            Action::SheepLine(index) => {
                self.sheep_question = index;
                self.edit_sheep(index);
            }
            Action::BotsNo => self.answer_bots(false),
            Action::BotsYes => self.answer_bots(true),
            Action::SheepRow(index) => self.choose_sheep_row(index),
            Action::ConfirmCreate => self.confirm_create(),
            Action::ConfirmDeny => self.deny_confirmation(),
            Action::ConfirmDetails => self.proposal_detail(),
            Action::Composer => self.needs_redraw = true,
            Action::Done => self.quit = true,
            Action::CloseDetail => self.close_detail(),
        }
        self.needs_redraw = true;
    }

    /// Handles bracketed paste in the composer.
    pub fn handle_paste(&mut self, text: String) {
        if self.stage.has_composer() && self.picker.is_none() && self.detail.is_none() {
            self.paste_into_composer(&text);
            self.needs_redraw = true;
        }
    }

    /// Handles a raw mouse event against the latest hit map.
    pub fn handle_mouse(&mut self, mouse: MouseEvent, now: Instant) {
        let position = Position::new(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::Moved => {
                self.hover = self.action_at(position).cloned();
                self.needs_redraw = true;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if self.stage.has_composer()
                    && self.detail.is_none()
                    && self.picker.is_none()
                    && let Some(rect) = self.composer_text_rect
                    && (rect.contains(position)
                        || self
                            .composer_rect
                            .is_some_and(|outer| outer.contains(position)))
                {
                    self.screen_selection.clear();
                    self.mouse_drag = MouseDragMode::Composer;
                    let (rel_row, rel_col, wrap_width) =
                        composer_relative_pos(rect, mouse.column, mouse.row);
                    self.input.click_at(rel_row, rel_col, wrap_width);
                    self.needs_redraw = true;
                    return;
                }
                let action = self.action_at(position).cloned();
                if let Some(action) = action
                    && action != Action::Composer
                {
                    self.screen_selection.clear();
                    self.mouse_drag = MouseDragMode::None;
                    let double = self.last_click.as_ref().is_some_and(|(last, at)| {
                        last == &action && now.saturating_duration_since(*at) <= DOUBLE_CLICK
                    });
                    self.last_click = if double {
                        None
                    } else {
                        Some((action.clone(), now))
                    };
                    self.activate_action(action, double);
                } else {
                    self.mouse_drag = MouseDragMode::Screen;
                    self.screen_selection.start(mouse.column, mouse.row);
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => match self.mouse_drag {
                MouseDragMode::Composer => {
                    if let Some(rect) = self.composer_text_rect {
                        let (rel_row, rel_col, wrap_width) =
                            composer_relative_pos(rect, mouse.column, mouse.row);
                        self.input.drag_to(rel_row, rel_col, wrap_width);
                    }
                }
                MouseDragMode::Screen => {
                    self.screen_selection.update(mouse.column, mouse.row);
                }
                MouseDragMode::None => {}
            },
            MouseEventKind::Up(MouseButton::Left) => {
                if self.mouse_drag == MouseDragMode::Screen {
                    let copied = self
                        .last_buffer
                        .as_ref()
                        .and_then(|buf| self.screen_selection.finish(buf));
                    if let Some(text) = copied {
                        self.pending_copy = Some(text);
                    } else {
                        self.screen_selection.clear();
                    }
                }
                self.mouse_drag = MouseDragMode::None;
            }
            MouseEventKind::ScrollUp => self.scroll_at(position, -3),
            MouseEventKind::ScrollDown => self.scroll_at(position, 3),
            _ => {}
        }
        self.needs_redraw = true;
    }

    fn scroll_at(&mut self, position: Position, delta: isize) {
        if self.stage.has_composer()
            && self.detail.is_none()
            && self.picker.is_none()
            && self
                .composer_rect
                .is_some_and(|rect| rect.contains(position))
        {
            let wrap_width = self.composer_wrap_width();
            let visible_rows = self
                .composer_text_rect
                .map_or(DEFAULT_MAX_VISIBLE_ROWS, |rect| {
                    usize::from(rect.height).max(1)
                });
            let total_lines = self.input.visual_lines(wrap_width).len();
            if total_lines > visible_rows {
                if delta < 0 {
                    self.input.scroll_up(1);
                } else {
                    self.input.scroll_down(1, wrap_width, visible_rows);
                }
                return;
            }
        }
        match self.action_at(position).cloned() {
            Some(Action::PickerRow(_)) | Some(Action::Tier(_)) | Some(Action::FallbackRow) => {
                self.move_picker(delta.signum());
            }
            Some(Action::CliRow(_)) => {
                self.move_cli(delta.signum());
                self.cli_scroll = (self.cli_scroll as isize + delta).max(0) as usize;
                self.clamp_cli_scroll();
            }
            Some(Action::SheepLine(index)) => {
                self.sheep_question = index;
                self.scroll_timeline(-delta);
            }
            _ => self.scroll_timeline(-delta),
        }
    }
}

fn composer_relative_pos(rect: Rect, col: u16, row: u16) -> (usize, usize, usize) {
    let wrap_width = usize::from(rect.width).max(1);
    let max_row = usize::from(rect.height.saturating_sub(1));
    let rel_row = usize::from(row.saturating_sub(rect.y)).min(max_row);
    let rel_col = usize::from(col.saturating_sub(rect.x)).min(wrap_width);
    (rel_row, rel_col, wrap_width)
}
