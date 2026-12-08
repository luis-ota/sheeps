//! Step transitions of the onboarding screen.
//!
//! Every method here is a single transition of the state machine; side
//! effects are limited to the local draft and, only at confirmation, the
//! authoritative config. The team draft lives in one place: the persisted
//! draft owned by [`Context`], so there is no second copy of the proposal, of
//! the bots decision or of the project line.

use std::time::Instant;

use sheeps_core::onboarding::{DetectionSource, DetectionState, OnboardingState};
use sheeps_core::proposal::{SetupProposal, hint as adjustment_hint, parse_adjustment};

use super::chat::{self, Message};
use super::model::{Detail, Picker, PickerKind, Screen, SheepPhase, Stage, selectable_ids};
use super::persist::{Confirmation, Draft, login_lines, missing_lines};

impl Screen {
    /// `enter` on the welcome screen.
    pub fn start(&mut self) {
        if self.stage != Stage::Welcome && self.stage != Stage::Arriving {
            return;
        }
        self.stage = if self.cli_ids.is_empty() {
            if self.report.state == DetectionState::Blocked {
                Stage::Blocked
            } else {
                Stage::WaitingInput
            }
        } else {
            Stage::CliSelect
        };
        self.sync_selection();
        self.setup_problem();
        self.save_draft();
        self.trigger_hop();
        self.needs_redraw = true;
    }

    /// Re-reads everything the screen and the confirmation card depend on: CLI
    /// detection, authenticated CLIs, model catalogs, the project facts and the
    /// degraded-model flag. The plan itself is kept and is validated against
    /// these fresh catalogs by the confirmation.
    pub(super) fn refresh_environment(&mut self) {
        self.report = super::super::detect::detect(&self.ctx.env, false);
        self.catalogs = super::super::catalog::discover(&self.ctx.env, &self.ctx.workspace_path);
        self.cli_ids = selectable_ids(&self.report);
        if let Ok(facts) = super::super::project::scan(&self.ctx.workspace_path) {
            self.facts = Some(facts);
        }
        self.degraded_models = self
            .engine
            .as_deref()
            .and_then(|engine| self.catalogs.get(engine))
            .is_none_or(|models| !models.has_models());
        self.reconcile_fallback();
    }

    fn reconcile_fallback(&mut self) {
        let candidates = self.fallback_candidates();
        if let Some(current) = &self.fallback
            && !candidates.contains(current)
        {
            self.fallback = candidates.into_iter().next();
            self.ctx.draft.fallback_cli = self.fallback.clone();
        }
    }

    /// Rescans the local environment.
    pub fn rescan(&mut self) {
        let previous = self.selected_engine_id();
        self.refresh_environment();
        if let Some(prev_id) = previous {
            if let Some(index) = self.cli_ids.iter().position(|id| id == &prev_id) {
                self.cli_selected = index;
                self.clamp_cli_scroll();
            } else {
                if self.cli_selected >= self.cli_ids.len() {
                    self.cli_selected = 0;
                }
                self.sync_selection();
            }
        } else {
            if self.cli_selected >= self.cli_ids.len() {
                self.cli_selected = 0;
            }
            self.sync_selection();
        }
        if self.stage == Stage::Blocked || self.stage == Stage::WaitingInput {
            self.stage = if self.cli_ids.is_empty() {
                self.stage
            } else {
                Stage::CliSelect
            };
        }
        self.toast = Some(format!(
            "rescanned · {} selectable cli{}",
            self.cli_ids.len(),
            if self.cli_ids.len() == 1 { "" } else { "s" }
        ));
        self.setup_problem();
        self.needs_redraw = true;
    }

    /// Accepts the selected CLI and opens the brain screen.
    pub fn confirm_cli(&mut self) {
        let Some(id) = self.selected_engine_id() else {
            return;
        };
        let changed = self.engine.as_deref() != Some(id.as_str());
        self.engine = Some(id.clone());
        if changed {
            self.plan = self
                .engine_models(&id)
                .map(|models| models.suggested_plan())
                .unwrap_or_default();
            self.degraded_models = !self
                .engine_models(&id)
                .is_some_and(|models| models.has_models());
            self.fallback = self.fallback_candidates().into_iter().next();
        } else {
            self.reconcile_fallback();
        }
        self.ctx.draft.engine = Some(id);
        self.brain_focus = 0;
        self.stage = Stage::Brain;
        self.setup_problem();
        self.save_draft();
        self.trigger_hop();
        self.needs_redraw = true;
    }

    /// Accepts the four rows and activates bento.
    pub fn accept_brain(&mut self) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        // A silent CLI config is represented by `None`, never by a fabricated
        // model id. Mixed concrete/default tiers remain an explicit plan.
        let models = self.plan.has_override().then(|| self.plan.clone());
        self.ctx.draft.engine = Some(engine.clone());
        self.ctx.draft.models = models.clone();
        self.ctx.draft.fallback_cli = self.fallback.clone();
        let source = if self.report.recommended_id() == Some(engine.as_str()) {
            DetectionSource::Detection
        } else {
            DetectionSource::Human
        };
        match self.ctx.activate(
            &engine,
            models.as_ref(),
            self.fallback.as_deref(),
            &self.report,
            source,
        ) {
            Ok(check) => {
                self.stage = Stage::Activating;
                self.activating_at = Some(Instant::now());
                self.activation_status = Some(if check.hc_available {
                    format!("{engine} verified on path · hc ready")
                } else {
                    format!("{engine} verified on path · hc not found")
                });
                self.problem = None;
                self.trigger_hop();
            }
            Err(error) => self.fail(error),
        }
        self.needs_redraw = true;
    }

    /// Opens the team chat after activation.
    pub(super) fn open_chat(&mut self) {
        self.stage = Stage::TeamChat;
        self.messages = chat::team_chat_intro();
        self.timeline_scroll = 0;
        self.save_draft();
    }

    /// Sends the composer content for the active chat question.
    pub fn send_composer(&mut self) {
        if self.team_turn.is_some() {
            return;
        }
        let text = self.take_composer_text();
        if text.is_empty() {
            return;
        }
        match self.stage {
            Stage::TeamChat | Stage::Adjusting if self.engine.as_deref() == Some("codex") => {
                self.send_team_turn(text);
            }
            Stage::TeamChat => self.send_project(text),
            Stage::Adjusting => self.send_adjustment(text),
            _ => {}
        }
        self.needs_redraw = true;
    }

    fn send_team_turn(&mut self, text: String) {
        let facts = match super::super::project::scan(&self.ctx.workspace_path) {
            Ok(facts) => facts,
            Err(error) => {
                self.push(Message::system(format!(
                    "could not inspect the project: {error}"
                )));
                return;
            }
        };
        self.push(Message::human(text.clone()));
        match super::team_brain::Turn::start(
            &self.messages,
            &facts,
            self.ctx.draft.proposal.as_ref(),
            self.plan.medium.as_deref(),
        ) {
            Ok(turn) => {
                self.team_turn = Some(turn);
                self.record_team_turn_project(&text);
                self.ctx.draft.facts = Some(facts.clone());
                self.facts = Some(facts);
            }
            Err(error) => self.push(Message::system(format!("could not start codex: {error}"))),
        }
    }

    fn record_team_turn_project(&mut self, text: &str) {
        let project = normalize_project_line(text);
        if !project.is_empty() {
            self.ctx.draft.project.get_or_insert(project);
        }
    }

    pub(super) fn poll_team_turn(&mut self, now: std::time::Instant) -> bool {
        let Some(result) = self.team_turn.as_mut().and_then(|turn| turn.poll(now)) else {
            return false;
        };
        self.team_turn = None;
        match result {
            Ok(reply) => {
                self.push(Message::bento(reply.message));
                if let Some(proposal) = reply.proposal {
                    self.ctx.draft.proposal = Some(proposal);
                    self.ctx.draft.recommended_tools = reply.recommended_tools;
                    self.stage = Stage::Proposal;
                }
                self.save_draft();
            }
            Err(error) => self.push(Message::system(format!(
                "team reply failed: {error}. send a message to try again."
            ))),
        }
        true
    }

    pub(super) fn send_project(&mut self, project: String) {
        let project = project.trim().to_owned();
        if project.is_empty() {
            return;
        }
        self.push(Message::human(project.clone()));
        self.ctx.draft.project = Some(project.clone());
        let brain = self.engine.clone().unwrap_or_else(|| "opencode".to_owned());
        let facts = match super::super::project::scan(&self.ctx.workspace_path) {
            Ok(facts) => facts,
            Err(error) => {
                self.fail(format!("could not inspect the project: {error}"));
                return;
            }
        };
        let proposal =
            SetupProposal::suggest(&project, &facts, &brain, self.plan.medium.as_deref());
        self.ctx.draft.facts = Some(facts.clone());
        self.facts = Some(facts.clone());
        self.ctx.draft.proposal = Some(proposal.clone());
        self.ctx.draft.bots_asked = false;
        self.ctx.draft.adjust_rounds = 0;
        self.push(chat::suggestion_message(&project, &proposal));
        self.push(Message::bento(facts.summary()));
        self.stage = Stage::Proposal;
        self.save_draft();
    }

    pub(super) fn send_adjustment(&mut self, text: String) {
        let Some(proposal) = self.ctx.draft.proposal.clone() else {
            self.stage = Stage::TeamChat;
            return;
        };
        let edits = match parse_adjustment(&text) {
            Ok(edits) => edits,
            Err(message) => {
                self.push(Message::human(text));
                self.push(Message::bento(message));
                return;
            }
        };
        let mut draft = proposal;
        for edit in edits {
            if let Err(message) = draft.apply(&edit) {
                self.push(Message::human(text));
                self.push(Message::bento(message));
                self.push(Message::bento(adjustment_hint()));
                return;
            }
        }
        if let Err(message) = draft.validate() {
            self.push(Message::human(text));
            self.push(Message::bento(message));
            return;
        }
        self.push(Message::human(text));
        self.ctx.draft.proposal = Some(draft.clone());
        self.ctx.draft.adjust_rounds = self.ctx.draft.adjust_rounds.saturating_add(1);
        self.push(chat::updated_message(&draft));
        let rounds = self.ctx.draft.adjust_rounds;
        if !self.ctx.draft.bots_asked {
            self.stage = Stage::BotsTalk;
            self.push(chat::bots_message(&draft));
        } else {
            self.stage = Stage::Proposal;
        }
        if rounds >= 3 {
            self.push(Message::bento(
                "that's three rounds of adjustments; here's the current draft",
            ));
            self.stage = Stage::Proposal;
        }
        self.save_draft();
    }

    /// Starts the edit round from the suggestion card.
    pub fn adjust(&mut self) {
        if self.ctx.draft.proposal.is_none() {
            return;
        }
        self.stage = Stage::Adjusting;
        self.push(Message::bento(
            "what should i change? name a workspace, channel or sheep.",
        ));
        self.needs_redraw = true;
    }

    /// Drops the suggestion and asks for the project again.
    pub fn restart(&mut self) {
        self.team_turn = None;
        let previous = &self.ctx.draft;
        let reset = Draft {
            arrival_seen: true,
            state: Some(OnboardingState::TeamChat),
            flock_id: previous.flock_id.clone(),
            workspace_id: previous.workspace_id.clone(),
            engine: previous.engine.clone(),
            models: previous.models.clone(),
            fallback_cli: previous.fallback_cli.clone(),
            ..Draft::default()
        };
        self.ctx.draft = reset;
        self.sheep_question = 0;
        self.input.clear();
        self.messages = chat::team_chat_intro();
        self.stage = Stage::TeamChat;
        self.save_draft();
        self.needs_redraw = true;
    }

    /// `a` on the suggestion card.
    pub fn proposal_create(&mut self) {
        if self.ctx.draft.proposal.is_none() {
            return;
        }
        if !self.ctx.draft.bots_asked {
            self.stage = Stage::BotsTalk;
            let message = self
                .ctx
                .draft
                .proposal
                .as_ref()
                .map(chat::bots_message)
                .unwrap_or_else(|| Message::bento(chat::BOTS_QUESTION));
            self.push(message);
        } else {
            self.sheep_question = 0;
            self.ask_sheep_brain();
        }
        self.needs_redraw = true;
    }

    /// Answers the bots-talking question. The proposal owns the answer and the
    /// draft only records that the question was asked.
    pub fn answer_bots(&mut self, yes: bool) {
        if self.ctx.draft.proposal.is_none() {
            return;
        }
        if let Some(proposal) = self.ctx.draft.proposal.as_mut() {
            proposal.bots_talk = yes;
        }
        self.ctx.draft.bots_asked = true;
        self.push(Message::human(if yes { "y" } else { "n" }));
        if yes {
            self.push(Message::bento(
                "bots talk only inside a shared channel, at most 2 hops, never in #flock",
            ));
        }
        self.sheep_question = 0;
        self.save_draft();
        self.ask_sheep_brain();
        self.needs_redraw = true;
    }

    pub(super) fn ask_sheep_brain(&mut self) {
        let Some(sheep) = self
            .ctx
            .draft
            .proposal
            .as_ref()
            .and_then(|proposal| proposal.sheep.get(self.sheep_question))
            .cloned()
        else {
            self.ask_confirmation();
            return;
        };
        let message = chat::sheep_cli_message(&sheep.name, &sheep.cli);
        self.stage = Stage::SheepBrain;
        self.sheep_phase = SheepPhase::Brain;
        self.sheep_focus = self
            .cli_ids
            .iter()
            .position(|id| id == &sheep.cli)
            .unwrap_or(0);
        self.push(message);
    }

    pub(super) fn ask_sheep_model(&mut self) {
        let Some(sheep) = self
            .ctx
            .draft
            .proposal
            .as_ref()
            .and_then(|proposal| proposal.sheep.get(self.sheep_question))
            .cloned()
        else {
            self.ask_confirmation();
            return;
        };
        let message = chat::sheep_model_message(&sheep.name, sheep.model.as_deref());
        self.stage = Stage::SheepModel;
        self.sheep_phase = SheepPhase::Model;
        self.sheep_focus = 0;
        self.push(message);
    }

    pub(super) fn ask_sheep_channel(&mut self) {
        let Some(sheep) = self
            .ctx
            .draft
            .proposal
            .as_ref()
            .and_then(|proposal| proposal.sheep.get(self.sheep_question))
            .cloned()
        else {
            self.ask_confirmation();
            return;
        };
        let message = chat::sheep_channel_message(&sheep.name, &sheep.channel);
        self.stage = Stage::SheepChannel;
        self.sheep_phase = SheepPhase::Channel;
        self.sheep_focus = self
            .proposal()
            .and_then(|proposal| {
                proposal
                    .channels
                    .iter()
                    .position(|channel| channel == &sheep.channel)
            })
            .unwrap_or(0);
        self.push(message);
    }

    pub(super) fn ask_confirmation(&mut self) {
        self.stage = Stage::Confirming;
        let message = self
            .ctx
            .draft
            .proposal
            .as_ref()
            .map(chat::confirm_message)
            .unwrap_or_else(|| Message::bento("review the draft before creating"));
        self.push(message);
        self.save_draft();
    }

    pub(super) fn advance_after_sheep(&mut self) {
        self.sheep_question = self.sheep_question.saturating_add(1);
        self.ask_sheep_brain();
    }

    /// `s` keeps the suggested value of the current per-sheep question.
    pub fn skip_sheep(&mut self) {
        let Some(sheep) = self
            .ctx
            .draft
            .proposal
            .as_ref()
            .and_then(|proposal| proposal.sheep.get(self.sheep_question))
            .cloned()
        else {
            return;
        };
        match self.sheep_phase {
            SheepPhase::Brain => self.answer_sheep_cli(&sheep.cli),
            SheepPhase::Model => self.answer_sheep_model(sheep.model.clone()),
            SheepPhase::Channel => self.answer_sheep_channel(&sheep.channel),
        }
    }

    /// Sets the brain CLI of the sheep currently being configured.
    pub fn answer_sheep_cli(&mut self, cli: &str) {
        let index = self.sheep_question;
        let Some(name) = self
            .ctx
            .draft
            .proposal
            .as_ref()
            .and_then(|proposal| proposal.sheep.get(index).map(|sheep| sheep.name.clone()))
        else {
            return;
        };
        let default_model = self
            .engine_models(cli)
            .and_then(|models| models.default_model())
            .map(str::to_owned);
        if let Some(proposal) = self.ctx.draft.proposal.as_mut() {
            let changed = proposal
                .sheep
                .get(index)
                .is_some_and(|sheep| sheep.cli != cli);
            proposal.set_sheep_cli(&name, cli);
            if changed {
                proposal.set_sheep_model(&name, default_model);
            }
        }
        self.push(Message::bento(format!("`{name}` will use {cli}")));
        self.save_draft();
        self.ask_sheep_model();
        self.needs_redraw = true;
    }

    /// Sets the optional model override of the sheep currently being configured.
    pub fn answer_sheep_model(&mut self, model: Option<String>) {
        let index = self.sheep_question;
        let Some(name) = self
            .ctx
            .draft
            .proposal
            .as_ref()
            .and_then(|proposal| proposal.sheep.get(index).map(|sheep| sheep.name.clone()))
        else {
            return;
        };
        if let Some(proposal) = self.ctx.draft.proposal.as_mut() {
            proposal.set_sheep_model(&name, model.clone());
        }
        let detail = model.as_deref().unwrap_or("cli default");
        self.push(Message::bento(format!("`{name}` will use model {detail}")));
        self.save_draft();
        self.ask_sheep_channel();
        self.needs_redraw = true;
    }

    /// Sets the home channel of the sheep currently being configured.
    pub fn answer_sheep_channel(&mut self, channel: &str) {
        let index = self.sheep_question;
        let Some(name) = self
            .ctx
            .draft
            .proposal
            .as_ref()
            .and_then(|proposal| proposal.sheep.get(index).map(|sheep| sheep.name.clone()))
        else {
            return;
        };
        let result = self
            .ctx
            .draft
            .proposal
            .as_mut()
            .map(|proposal| proposal.set_sheep_channel(&name, channel));
        match result {
            Some(Ok(())) => {
                self.push(Message::bento(format!("`{name}` posts in #{channel}")));
                self.save_draft();
                self.advance_after_sheep();
            }
            Some(Err(message)) => self.push(Message::bento(message)),
            None => {}
        }
        self.needs_redraw = true;
    }

    /// Changes one sheep brain from the suggestion card, staying in the draft.
    pub fn set_sheep_cli_from_card(&mut self, index: usize, cli: &str) {
        let Some(name) = self
            .ctx
            .draft
            .proposal
            .as_ref()
            .and_then(|proposal| proposal.sheep.get(index).map(|sheep| sheep.name.clone()))
        else {
            return;
        };
        let default_model = self
            .engine_models(cli)
            .and_then(|models| models.default_model())
            .map(str::to_owned);
        if let Some(proposal) = self.ctx.draft.proposal.as_mut() {
            let changed = proposal
                .sheep
                .get(index)
                .is_some_and(|sheep| sheep.cli != cli);
            proposal.set_sheep_cli(&name, cli);
            if changed {
                proposal.set_sheep_model(&name, default_model);
            }
        }
        self.sheep_question = index;
        self.push(Message::bento(format!("`{name}` will use {cli}")));
        self.stage = Stage::Proposal;
        self.save_draft();
        self.needs_redraw = true;
    }

    /// Changes one sheep channel from the suggestion card, staying in the
    /// draft and refusing a channel outside it.
    pub fn set_sheep_channel_from_card(&mut self, index: usize, channel: &str) {
        let Some(name) = self
            .ctx
            .draft
            .proposal
            .as_ref()
            .and_then(|proposal| proposal.sheep.get(index).map(|sheep| sheep.name.clone()))
        else {
            return;
        };
        let result = self
            .ctx
            .draft
            .proposal
            .as_mut()
            .map(|proposal| proposal.set_sheep_channel(&name, channel));
        match result {
            Some(Ok(())) => {
                self.push(Message::bento(format!("`{name}` posts in #{channel}")));
            }
            Some(Err(message)) => self.push(Message::bento(message)),
            None => {}
        }
        self.sheep_question = index;
        self.stage = Stage::Proposal;
        self.save_draft();
        self.needs_redraw = true;
    }

    /// Opens the per-sheep brain picker (click on a sheep line).
    pub fn edit_sheep(&mut self, index: usize) {
        if self
            .ctx
            .draft
            .proposal
            .as_ref()
            .is_some_and(|proposal| index < proposal.sheep.len())
        {
            self.sheep_question = index;
            self.picker = Some(Picker::new(PickerKind::SheepCli(index)));
            self.needs_redraw = true;
        }
    }

    /// Opens the per-sheep model picker from the suggestion card (`m`). The
    /// choices come from the sheep's own CLI catalog only.
    pub fn edit_sheep_model(&mut self, index: usize) {
        if self
            .proposal()
            .is_some_and(|proposal| index < proposal.sheep.len())
        {
            self.sheep_question = index;
            self.picker = Some(Picker::new(PickerKind::SheepModel(index)));
            self.needs_redraw = true;
        }
    }

    /// Creates the confirmed team. The config is written exactly once, here.
    pub fn confirm_create(&mut self) {
        let Some(proposal) = self.ctx.draft.proposal.clone() else {
            return;
        };
        if let Err(message) = proposal.validate() {
            self.fail(message);
            return;
        }
        if !self.ctx.synthetic {
            self.refresh_environment();
        }
        // The facts are the fresh scan of the workspace, saved with the draft.
        self.ctx.draft.facts = self.facts.clone();
        let Some(engine) = self.engine.clone() else {
            self.fail("no brain cli selected".to_owned());
            return;
        };
        let source = if self.report.recommended_id() == Some(engine.as_str()) {
            DetectionSource::Detection
        } else {
            DetectionSource::Human
        };
        let plan = self.plan.has_override().then(|| self.plan.clone());
        self.stage = Stage::Creating;
        let project = self.project_line();
        match self.ctx.confirm(Confirmation {
            project: &project,
            proposal: &proposal,
            engine: &engine,
            plan: plan.as_ref(),
            fallback: self.fallback.as_deref(),
            report: &self.report,
            source,
            catalogs: &self.catalogs,
        }) {
            Ok(()) => {
                self.stage = Stage::Done;
                self.push(chat::done_message(&proposal));
                self.problem = None;
                self.trigger_hop();
            }
            Err(error) => self.fail(error),
        }
        self.needs_redraw = true;
    }

    /// `d` on the confirmation card keeps the draft and creates nothing.
    pub fn deny_confirmation(&mut self) {
        self.stage = Stage::Proposal;
        let summary = self.ctx.draft.proposal.as_ref().map(|proposal| {
            format!(
                "nothing was created. workspace {}, {} channels and {} sheep are still a draft",
                proposal.workspace,
                proposal.channels.len(),
                proposal.sheep.len()
            )
        });
        if let Some(summary) = summary {
            self.push(Message::bento(summary));
        }
        self.save_draft();
        self.needs_redraw = true;
    }

    /// `esc` once defers, twice exits.
    pub fn defer(&mut self) {
        if self.deferred_once {
            self.quit = true;
            self.needs_redraw = true;
            return;
        }
        self.deferred_once = true;
        self.save_draft();
        let step = match self.stage.state() {
            OnboardingState::Welcome => "1",
            OnboardingState::CliSelect => "1",
            OnboardingState::Brain => "2",
            _ => "3",
        };
        self.push(Message::system(format!(
            "deferred at step {step} · run sheeps again to resume · esc again exits"
        )));
        self.needs_redraw = true;
    }

    /// Detail overlays for `?`, `enter` on a problem line and card details.
    pub fn open_detail(&mut self, detail: Detail) {
        self.detail = Some(detail);
        self.needs_redraw = true;
    }

    pub fn close_detail(&mut self) {
        self.detail = None;
        self.needs_redraw = true;
    }

    pub fn explain_cli(&mut self) {
        let mut lines = chat::cli_help();
        lines.push(String::new());
        lines.push(format!(
            "scan took {} ms · state {}",
            self.report.elapsed_ms,
            self.report.state.as_str()
        ));
        for engine in self.cli_engines() {
            let signals = engine
                .signals
                .iter()
                .filter(|signal| signal.points > 0)
                .map(|signal| format!("{} +{}", signal.id, signal.points))
                .collect::<Vec<_>>()
                .join(" · ");
            if signals.is_empty() {
                lines.push(format!("{} · score {}", engine.id(), engine.score));
            } else {
                lines.push(format!(
                    "{} · score {} · {signals}",
                    engine.id(),
                    engine.score
                ));
            }
        }
        lines.extend(login_lines(&self.report));
        self.open_detail(Detail {
            title: "why these clis".to_owned(),
            lines,
        });
    }

    pub fn explain_brain(&mut self) {
        let mut lines = chat::brain_help();
        if let Some(engine) = &self.engine {
            if let Some(models) = self.engine_models(engine) {
                lines.push(String::new());
                lines.push(format!(
                    "configured model: {}",
                    models.default_model().unwrap_or("cli default")
                ));
                for source in &models.sources {
                    lines.push(format!("model config: {}", source_name(source)));
                }
            }
        }
        self.open_detail(Detail {
            title: "what these mean".to_owned(),
            lines,
        });
    }

    pub fn explain_welcome(&mut self) {
        self.open_detail(Detail {
            title: "what this is".to_owned(),
            lines: chat::welcome_help(),
        });
    }

    pub fn open_problem(&mut self) {
        let mut lines = Vec::new();
        match self.stage {
            Stage::Blocked => {
                lines.extend(missing_lines(&self.report));
                lines.push("install one of these clis and press r".to_owned());
            }
            Stage::WaitingInput => {
                lines.extend(login_lines(&self.report));
                lines.push("log in to one of these clis and press r".to_owned());
            }
            _ => {}
        }
        if let Some(problem) = &self.problem {
            lines.insert(0, problem.trim_start_matches("! ").to_owned());
        }
        self.open_detail(Detail {
            title: "bento explains".to_owned(),
            lines,
        });
    }

    pub(super) fn proposal_detail(&mut self) {
        let Some(proposal) = &self.ctx.draft.proposal else {
            return;
        };
        let git = self.facts.as_ref().and_then(|facts| facts.git);
        let mut lines = vec![
            format!(
                "workspace {} · path {}",
                proposal.workspace,
                self.ctx.workspace_path.display()
            ),
            format!(
                "pasture {} · machine {}",
                if git.is_some() {
                    "git repo"
                } else {
                    "plain directory"
                },
                self.ctx.hostname
            ),
            format!(
                "channels {} plus #flock",
                proposal
                    .channels
                    .iter()
                    .map(|channel| format!("#{channel}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        ];
        if !self.ctx.draft.recommended_tools.is_empty() {
            lines.insert(
                1,
                format!(
                    "tools to set up: {}",
                    self.ctx.draft.recommended_tools.join(" · ")
                ),
            );
            lines.insert(
                2,
                "execution: local host · microvm support pending".to_owned(),
            );
        }
        if let Some(facts) = &self.facts {
            lines.push(facts.summary());
        }
        if let Some(state) = git {
            lines.push(format!("tree {}", state.label()));
        }
        for sheep in &proposal.sheep {
            lines.push(format!(
                "{} · {} · {} · #{} · {} · {}",
                sheep.name,
                sheep.template,
                sheep.fence,
                sheep.channel,
                sheep.cli,
                sheep.model.as_deref().unwrap_or("cli default")
            ));
        }
        lines.push(format!(
            "bots talk: {} · at most 5 sheep and 2 with write",
            if proposal.bots_talk { "yes" } else { "no" }
        ));
        self.open_detail(Detail {
            title: "details".to_owned(),
            lines,
        });
    }
}

/// The file name of a configuration source, so explanations never print an
/// absolute home path.
fn source_name(source: &str) -> &str {
    std::path::Path::new(source)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("local config")
}

/// Sanitizes raw composer text into a single-line project summary capped at 200 characters.
fn normalize_project_line(text: &str) -> String {
    let mut normalized = String::new();
    let mut char_count = 0;
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_control() {
            if ch.is_whitespace() && char_count > 0 {
                pending_space = true;
            }
            continue;
        }
        if ch.is_whitespace() {
            if char_count > 0 {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            if char_count >= 200 {
                break;
            }
            normalized.push(' ');
            char_count += 1;
            pending_space = false;
        }
        if char_count >= 200 {
            break;
        }
        normalized.push(ch);
        char_count += 1;
    }
    normalized
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::super::chat::Speaker;
    use super::super::model::{Stage, test_screen};
    use super::super::persist::Draft;
    use super::super::team_brain::Turn;
    use super::normalize_project_line;

    #[test]
    fn normalize_project_line_sanitizes_collapses_and_truncates() {
        let raw = "  build\n\ta   multi-line\u{1b}[2J  team\r\n   for   ops  ";
        let normalized = normalize_project_line(raw);
        assert_eq!(normalized, "build a multi-line[2J team for ops");
        assert!(!normalized.chars().any(char::is_control));

        let long = format!("{} {}", "a".repeat(150), "é".repeat(100));
        let capped = normalize_project_line(&long);
        assert_eq!(capped.chars().count(), 200);

        let draft = Draft {
            project: Some(capped),
            ..Draft::default()
        };
        draft
            .validate()
            .expect("normalized project passes Draft::validate");

        assert_eq!(normalize_project_line(" \n\t\u{1b}\x07 "), "");
    }

    #[test]
    fn record_team_turn_project_sanitizes_and_preserves_first_entry() {
        let mut screen = test_screen(Stage::TeamChat);
        screen.ctx.draft.project = None;

        screen.record_team_turn_project(" \n\t\x07 ");
        assert_eq!(screen.ctx.draft.project, None);

        let long_prompt = format!("first\nline\u{1b} {}", "x".repeat(250));
        screen.record_team_turn_project(&long_prompt);
        let saved = screen
            .ctx
            .draft
            .project
            .as_deref()
            .expect("project set")
            .to_owned();
        assert_eq!(saved.chars().count(), 200);
        assert!(!saved.chars().any(char::is_control));
        assert!(saved.starts_with("first line "));
        screen.ctx.draft.validate().expect("draft validates");

        screen.record_team_turn_project("second turn message");
        assert_eq!(screen.ctx.draft.project.as_deref(), Some(saved.as_str()));
    }

    #[test]
    fn poll_team_turn_handles_idle_message_proposal_and_failure() {
        let mut screen = test_screen(Stage::TeamChat);
        screen.ctx.draft.proposal = None;
        screen.ctx.draft.recommended_tools.clear();
        assert!(!screen.poll_team_turn(Instant::now()));

        // Message-only reply keeps Stage::TeamChat.
        screen.team_turn = Some(Turn::completed_for_test(
            r#"{"message":"Which repo should they watch?","proposal":null}"#,
            true,
        ));
        assert!(screen.poll_team_turn(Instant::now()));
        assert!(screen.team_turn.is_none());
        assert_eq!(screen.stage, Stage::TeamChat);
        assert!(screen.ctx.draft.proposal.is_none());
        let last = screen.messages.last().expect("bento message");
        assert_eq!(last.speaker, Speaker::Bento);
        assert_eq!(last.text, "Which repo should they watch?");

        // Fenced JSON with proposal transitions to Stage::Proposal.
        let fenced_proposal = r#"```json
{
  "message": "Drafted a minimal Codex team.",
  "recommended_tools": ["gh"],
  "proposal": {
    "workspace": "sheeps",
    "channels": ["sheeps"],
    "sheep": [
      {
        "name": "scout",
        "template": "repo-scout",
        "fence": "read",
        "channel": "sheeps",
        "cli": "codex",
        "model": null
      }
    ],
    "bots_talk": false
  }
}
```"#;
        screen.team_turn = Some(Turn::completed_for_test(fenced_proposal, true));
        assert!(screen.poll_team_turn(Instant::now()));
        assert!(screen.team_turn.is_none());
        assert_eq!(screen.stage, Stage::Proposal);
        assert!(screen.ctx.draft.proposal.is_some());
        assert_eq!(screen.ctx.draft.recommended_tools, vec!["gh"]);

        // Failed turn surfaces a system error without changing stage.
        screen.stage = Stage::TeamChat;
        screen.team_turn = Some(Turn::completed_for_test("{}", false));
        assert!(screen.poll_team_turn(Instant::now()));
        assert!(screen.team_turn.is_none());
        assert_eq!(screen.stage, Stage::TeamChat);
        let err_msg = screen.messages.last().expect("system error");
        assert_eq!(err_msg.speaker, Speaker::System);
        assert!(err_msg.text.starts_with("team reply failed:"));
    }
}
