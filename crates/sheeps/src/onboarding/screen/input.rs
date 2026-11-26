//! Keyboard, mouse and hit-testing for the onboarding screen.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;
use sheeps_core::models::ModelTier;

use super::chat::Message;
use super::model::{
    Action, CLI_VISIBLE, PICKER_VISIBLE, Picker, PickerKind, Screen, SheepPhase, Stage,
};

const DOUBLE_CLICK: Duration = Duration::from_millis(400);

impl Screen {
    /// Handles a normalized key event.
    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.code != KeyCode::Esc {
            self.deferred_once = false;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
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
                KeyCode::PageUp => self.scroll_timeline(-5),
                KeyCode::PageDown => self.scroll_timeline(5),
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
                KeyCode::PageUp => self.scroll_timeline(-5),
                KeyCode::PageDown => self.scroll_timeline(5),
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
        if ctrl {
            return;
        }
        match key.code {
            KeyCode::Enter if key.modifiers.contains(KeyModifiers::SHIFT) => self.input.newline(),
            KeyCode::Enter => self.send_composer(),
            KeyCode::Char(ch) => self.input.insert(ch),
            KeyCode::Backspace => self.input.backspace(),
            KeyCode::Delete => self.input.delete(),
            KeyCode::Left => self.input.left(),
            KeyCode::Right => self.input.right(),
            KeyCode::Home => self.input.home(),
            KeyCode::End => self.input.end(),
            KeyCode::Esc => self.defer(),
            _ => {}
        }
    }

    fn handle_picker_key(&mut self, key: KeyEvent) {
        let (count, max) = {
            let options = self.picker_options();
            (options.len(), PICKER_VISIBLE)
        };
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
                    picker.selected = picker.selected.min(count.saturating_sub(1));
                }
                self.clamp_picker_scroll();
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
        if self.stage.has_composer() && self.picker.is_none() {
            for ch in text.chars() {
                if ch == '\n' {
                    self.input.newline();
                } else if !ch.is_control() {
                    self.input.insert(ch);
                }
            }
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
                let action = self.action_at(position).cloned();
                let Some(action) = action else {
                    return;
                };
                let double = self.last_click.as_ref().is_some_and(|(last, at)| {
                    last == &action && now.saturating_duration_since(*at) <= DOUBLE_CLICK
                });
                self.last_click = if double {
                    None
                } else {
                    Some((action.clone(), now))
                };
                self.activate_action(action, double);
            }
            MouseEventKind::ScrollUp => self.scroll_at(position, -3),
            MouseEventKind::ScrollDown => self.scroll_at(position, 3),
            _ => {}
        }
        self.needs_redraw = true;
    }

    fn scroll_at(&mut self, position: Position, delta: isize) {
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
                self.scroll_timeline(delta);
            }
            _ => self.scroll_timeline(delta),
        }
    }
}
