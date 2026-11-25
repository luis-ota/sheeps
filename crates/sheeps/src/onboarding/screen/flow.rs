//! Step transitions of the onboarding screen.
//!
//! Every method here is a single transition of the state machine; side
//! effects are limited to the draft and, at activation and confirmation, the
//! authoritative config.

use std::time::Instant;

use sheeps_core::models::{ModelPlan, ModelTier, TIERS, can_serve_tiers};
use sheeps_core::onboarding::{DetectionSource, DetectionState};
use sheeps_core::proposal::{SetupProposal, hint as adjustment_hint, parse_adjustment};

use super::chat::{self, Message};
use super::model::{Detail, Picker, PickerKind, Screen, SheepPhase, Stage, authenticated_ids};
use super::persist::{Draft, git_state, login_lines, missing_lines};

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
        self.save_resume(self.stage.resume_name());
        self.needs_redraw = true;
    }

    /// Rescans the local environment.
    pub fn rescan(&mut self) {
        self.report = super::super::detect::detect(&self.ctx.env, false);
        self.cli_ids = authenticated_ids(&self.report);
        if self.cli_selected >= self.cli_ids.len() {
            self.cli_selected = 0;
        }
        self.sync_selection();
        if self.stage == Stage::Blocked || self.stage == Stage::WaitingInput {
            self.stage = if self.cli_ids.is_empty() {
                self.stage
            } else {
                Stage::CliSelect
            };
        }
        self.toast = Some(format!(
            "rescanned · {} authenticated cli{}",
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
            self.plan = ModelPlan::defaults(&id).unwrap_or_else(|| ModelPlan::uniform(&id));
            self.degraded_models = ModelPlan::defaults(&id).is_none();
            self.fallback = self
                .cli_ids
                .iter()
                .find(|candidate| **candidate != id && can_serve_tiers(candidate))
                .cloned();
        }
        self.ctx.draft.engine = Some(id);
        self.brain_focus = 0;
        self.stage = Stage::Brain;
        self.setup_problem();
        self.save_resume("brain");
        self.needs_redraw = true;
    }

    /// Accepts the four rows and activates bento.
    pub fn accept_brain(&mut self) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        for tier in TIERS {
            match tier {
                ModelTier::Simple => self.ctx.draft.simple_model = Some(self.plan.simple.clone()),
                ModelTier::Medium => self.ctx.draft.medium_model = Some(self.plan.medium.clone()),
                ModelTier::Complex => {
                    self.ctx.draft.complex_model = Some(self.plan.complex.clone())
                }
            }
        }
        self.ctx.draft.engine = Some(engine.clone());
        self.ctx.draft.fallback_cli =
            Some(self.fallback.clone().unwrap_or_else(|| "none".to_owned()));
        let source = if self.report.recommended_id() == Some(engine.as_str()) {
            DetectionSource::Detection
        } else {
            DetectionSource::Human
        };
        match self.ctx.activate(
            &engine,
            &self.plan,
            self.fallback.as_deref(),
            &self.report,
            source,
        ) {
            Ok(()) => {
                self.stage = Stage::Activating;
                self.activating_at = Some(Instant::now());
                self.problem = None;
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
        self.ctx.draft.stage = Some("team_chat".to_owned());
        let _ = self.ctx.save_draft("team_chat");
    }

    /// Sends the composer content for the active chat question.
    pub fn send_composer(&mut self) {
        let text = self.input.take();
        if text.is_empty() {
            return;
        }
        match self.stage {
            Stage::TeamChat => self.send_project(text),
            Stage::Adjusting => self.send_adjustment(text),
            _ => {}
        }
        self.needs_redraw = true;
    }

    pub(super) fn send_project(&mut self, project: String) {
        if project.trim().is_empty() {
            return;
        }
        self.push(Message::human(project.clone()));
        self.project = project.clone();
        let brain = self.engine.clone().unwrap_or_else(|| "opencode".to_owned());
        let git = git_state(&self.ctx.workspace_path);
        let proposal = SetupProposal::suggest(&project, &self.ctx.workspace_slug(), git, &brain);
        self.proposal = Some(proposal.clone());
        self.bots_talk = false;
        self.bots_answered = false;
        self.ctx.draft.bots_talk = None;
        self.adjust_rounds = 0;
        self.push(chat::suggestion_message(&project, &proposal));
        self.stage = Stage::Proposal;
        self.persist_proposal();
        self.save_resume("proposal");
    }

    pub(super) fn send_adjustment(&mut self, text: String) {
        let Some(proposal) = self.proposal.clone() else {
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
        self.push(Message::human(text));
        self.proposal = Some(draft.clone());
        self.adjust_rounds = self.adjust_rounds.saturating_add(1);
        self.push(chat::updated_message(&draft));
        self.persist_proposal();
        if !self.bots_answered {
            self.stage = Stage::BotsTalk;
            self.push(chat::bots_message(&draft));
        } else {
            self.stage = Stage::Proposal;
        }
        if self.adjust_rounds >= 3 {
            self.push(Message::bento(
                "that's three rounds of adjustments; here's the current draft",
            ));
            self.stage = Stage::Proposal;
        }
        self.save_resume("proposal");
    }

    pub(super) fn persist_proposal(&mut self) {
        let Some(proposal) = &self.proposal else {
            return;
        };
        let mut draft = self.ctx.draft.clone();
        let proposal_draft =
            Draft::from_proposal(&self.project, proposal, self.ctx.draft.bots_talk);
        draft.project = proposal_draft.project;
        draft.workspace_name = proposal_draft.workspace_name;
        draft.channels = proposal_draft.channels;
        draft.sheep = proposal_draft.sheep;
        draft.bots_talk = proposal_draft.bots_talk;
        draft.adjust_rounds = self.adjust_rounds;
        self.ctx.draft = draft;
    }

    /// Starts the edit round from the suggestion card.
    pub fn adjust(&mut self) {
        if self.proposal.is_none() {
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
        self.proposal = None;
        self.project.clear();
        self.bots_talk = false;
        self.bots_answered = false;
        self.adjust_rounds = 0;
        self.sheep_question = 0;
        self.input.clear();
        self.messages = chat::team_chat_intro();
        self.stage = Stage::TeamChat;
        self.ctx.draft = Draft {
            arrival_seen: true,
            flock_id: self.ctx.draft.flock_id.clone(),
            workspace_id: self.ctx.draft.workspace_id.clone(),
            engine: self.ctx.draft.engine.clone(),
            simple_model: self.ctx.draft.simple_model.clone(),
            medium_model: self.ctx.draft.medium_model.clone(),
            complex_model: self.ctx.draft.complex_model.clone(),
            fallback_cli: self.ctx.draft.fallback_cli.clone(),
            ..Draft::default()
        };
        let _ = self.ctx.save_draft("team_chat");
        self.needs_redraw = true;
    }

    /// `a` on the suggestion card.
    pub fn proposal_create(&mut self) {
        if self.proposal.is_none() {
            return;
        }
        if !self.bots_answered {
            self.stage = Stage::BotsTalk;
            if let Some(proposal) = &self.proposal {
                let message = chat::bots_message(proposal);
                self.push(message);
            }
        } else {
            self.sheep_question = 0;
            self.ask_sheep_brain();
        }
        self.needs_redraw = true;
    }

    /// Answers the bots-talking question.
    pub fn answer_bots(&mut self, yes: bool) {
        let Some(proposal) = self.proposal.as_mut() else {
            return;
        };
        proposal.bots_talk = yes;
        self.bots_talk = yes;
        self.bots_answered = true;
        self.ctx.draft.bots_talk = Some(yes);
        self.push(Message::human(if yes { "y" } else { "n" }));
        if yes {
            self.push(Message::bento(
                "bots talk only inside a shared channel, at most 2 hops, never in #flock",
            ));
        }
        self.sheep_question = 0;
        self.ask_sheep_brain();
        self.needs_redraw = true;
    }

    pub(super) fn ask_sheep_brain(&mut self) {
        let Some(proposal) = &self.proposal else {
            return;
        };
        if let Some(sheep) = proposal.sheep.get(self.sheep_question) {
            let message = chat::sheep_cli_message(&sheep.name, &sheep.cli);
            self.stage = Stage::SheepBrain;
            self.sheep_phase = SheepPhase::Brain;
            self.sheep_focus = 0;
            self.push(message);
        } else {
            self.ask_confirmation();
        }
    }

    pub(super) fn ask_sheep_channel(&mut self) {
        let Some(proposal) = &self.proposal else {
            return;
        };
        if let Some(sheep) = proposal.sheep.get(self.sheep_question) {
            let message = chat::sheep_channel_message(&sheep.name, &sheep.channel);
            self.stage = Stage::SheepChannel;
            self.sheep_phase = SheepPhase::Channel;
            self.sheep_focus = 0;
            self.push(message);
        } else {
            self.ask_confirmation();
        }
    }

    pub(super) fn ask_confirmation(&mut self) {
        self.stage = Stage::Confirming;
        if let Some(proposal) = &self.proposal {
            let message = chat::confirm_message(proposal);
            self.push(message);
        }
        self.persist_proposal();
        self.save_resume("confirming");
    }

    pub(super) fn advance_after_sheep(&mut self) {
        self.sheep_question = self.sheep_question.saturating_add(1);
        self.ask_sheep_brain();
    }

    /// `s` keeps the suggested value of the current per-sheep question.
    pub fn skip_sheep(&mut self) {
        let Some(sheep) = self
            .proposal
            .as_ref()
            .and_then(|proposal| proposal.sheep.get(self.sheep_question))
            .cloned()
        else {
            return;
        };
        match self.sheep_phase {
            SheepPhase::Brain => self.answer_sheep_cli(&sheep.cli),
            SheepPhase::Channel => self.answer_sheep_channel(&sheep.channel),
        }
    }

    /// Sets the brain CLI of the sheep currently being configured.
    pub fn answer_sheep_cli(&mut self, cli: &str) {
        let index = self.sheep_question;
        let Some(name) = self
            .proposal
            .as_ref()
            .and_then(|proposal| proposal.sheep.get(index).map(|sheep| sheep.name.clone()))
        else {
            return;
        };
        if let Some(proposal) = self.proposal.as_mut() {
            proposal.set_sheep_cli(&name, cli);
        }
        self.push(Message::bento(format!("`{name}` will use {cli}")));
        self.ask_sheep_channel();
        self.needs_redraw = true;
    }

    /// Sets the home channel of the sheep currently being configured.
    pub fn answer_sheep_channel(&mut self, channel: &str) {
        let index = self.sheep_question;
        let Some(name) = self
            .proposal
            .as_ref()
            .and_then(|proposal| proposal.sheep.get(index).map(|sheep| sheep.name.clone()))
        else {
            return;
        };
        let result = self
            .proposal
            .as_mut()
            .map(|proposal| proposal.set_sheep_channel(&name, channel));
        match result {
            Some(Ok(())) => {
                self.push(Message::bento(format!("`{name}` posts in #{channel}")));
                self.persist_proposal();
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
            .proposal
            .as_ref()
            .and_then(|proposal| proposal.sheep.get(index).map(|sheep| sheep.name.clone()))
        else {
            return;
        };
        if let Some(proposal) = self.proposal.as_mut() {
            proposal.set_sheep_cli(&name, cli);
        }
        self.sheep_question = index;
        self.push(Message::bento(format!("`{name}` will use {cli}")));
        self.persist_proposal();
        self.stage = Stage::Proposal;
        self.needs_redraw = true;
    }

    /// Changes one sheep channel from the suggestion card, staying in the
    /// draft and refusing a channel outside it.
    pub fn set_sheep_channel_from_card(&mut self, index: usize, channel: &str) {
        let Some(name) = self
            .proposal
            .as_ref()
            .and_then(|proposal| proposal.sheep.get(index).map(|sheep| sheep.name.clone()))
        else {
            return;
        };
        let result = self
            .proposal
            .as_mut()
            .map(|proposal| proposal.set_sheep_channel(&name, channel));
        match result {
            Some(Ok(())) => {
                self.push(Message::bento(format!("`{name}` posts in #{channel}")));
                self.persist_proposal();
            }
            Some(Err(message)) => self.push(Message::bento(message)),
            None => {}
        }
        self.sheep_question = index;
        self.stage = Stage::Proposal;
        self.needs_redraw = true;
    }

    /// Opens the per-sheep brain picker (click on a sheep line).
    pub fn edit_sheep(&mut self, index: usize) {
        if self
            .proposal
            .as_ref()
            .is_some_and(|proposal| index < proposal.sheep.len())
        {
            self.sheep_question = index;
            self.picker = Some(Picker::new(PickerKind::SheepCli(index)));
            self.needs_redraw = true;
        }
    }

    /// Creates the confirmed team. Nothing is written before this call.
    pub fn confirm_create(&mut self) {
        let Some(proposal) = self.proposal.clone() else {
            return;
        };
        self.stage = Stage::Creating;
        match self.ctx.confirm(&self.project, &proposal) {
            Ok(()) => {
                self.stage = Stage::Done;
                self.push(chat::done_message(&proposal));
                self.problem = None;
                let _ = self.ctx.mark_done();
            }
            Err(error) => self.fail(error),
        }
        self.needs_redraw = true;
    }

    /// `d` on the confirmation card keeps the draft and creates nothing.
    pub fn deny_confirmation(&mut self) {
        self.stage = Stage::Proposal;
        if let Some(proposal) = &self.proposal {
            self.push(Message::bento(format!(
                "nothing was created. workspace {}, {} channels and {} sheep are still a draft",
                proposal.workspace,
                proposal.channels.len(),
                proposal.sheep.len()
            )));
        }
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
        let stage = self.stage.resume_name();
        let _ = self.ctx.save_draft(stage);
        let step = match self.stage {
            Stage::Arriving
            | Stage::Welcome
            | Stage::CliSelect
            | Stage::Blocked
            | Stage::WaitingInput => "1",
            Stage::Brain | Stage::Activating => "2",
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
            lines.push(format!(
                "{} · score {} · {}",
                engine.id(),
                engine.score,
                engine
                    .signals
                    .iter()
                    .filter(|signal| signal.points > 0)
                    .map(|signal| format!("{} +{}", signal.id, signal.points))
                    .collect::<Vec<_>>()
                    .join(" · ")
            ));
        }
        for line in login_lines(&self.report) {
            lines.push(format!("needs login: {line}"));
        }
        self.open_detail(Detail {
            title: "why these clis".to_owned(),
            lines,
        });
    }

    pub fn explain_brain(&mut self) {
        self.open_detail(Detail {
            title: "what these mean".to_owned(),
            lines: chat::brain_help(),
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
        let Some(proposal) = &self.proposal else {
            return;
        };
        let git = git_state(&self.ctx.workspace_path);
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
        if let Some(state) = git {
            lines.push(format!("tree {}", state.label()));
        }
        for sheep in &proposal.sheep {
            lines.push(format!(
                "{} · {} · {} · #{} · {}",
                sheep.name, sheep.template, sheep.fence, sheep.channel, sheep.cli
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
