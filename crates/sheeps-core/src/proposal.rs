//! Team suggestion for the onboarding chat.
//!
//! The suggestion is a pure draft: building, editing and re-reading it never
//! creates a workspace, channel or sheep. Only the confirmation card may hand
//! the draft to the writer, and the writer is the only side effect.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::models::is_valid_model_id;
use crate::onboarding::{is_supported_engine, normalize_display_name};
use crate::project::{ProjectFacts, ProjectKind, requests_changes};

pub use crate::project::GitState;

/// Templates that onboarding may instantiate in the first team.
pub const SETUP_TEMPLATES: &[&str] = &[
    "repo-scout",
    "reviewer",
    "test-runner",
    "fixer",
    "watchdog",
    "incident",
];

/// The built-in channel every team has. A work channel may never take its name,
/// neither by suggestion, by `add` nor by `rename`.
pub const FLOCK_CHANNEL: &str = "flock";
/// At most three work channels in a suggestion (`#flock` is built in and is
/// not part of the draft).
pub const MAX_CHANNELS: usize = 3;
/// At most five sheep in the first team.
pub const MAX_SHEEP: usize = 5;
/// At most two sheep with the `write` fence.
pub const MAX_WRITE_SHEEP: usize = 2;

/// One sheep in the draft. The same type is stored in the config and in the
/// local draft; there is no second sheep shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetupSheep {
    /// Lowercase name, unique in the draft.
    pub name: String,
    /// Template the sheep would be created from.
    pub template: String,
    /// `read` or `write`.
    pub fence: String,
    /// Home channel, without `#`.
    pub channel: String,
    /// Brain CLI for this sheep.
    pub cli: String,
    /// Optional opaque model id. `None` uses the selected CLI's own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// The whole suggestion: one workspace, a channel list and a sheep list. The
/// same type is the persisted team draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetupProposal {
    /// Workspace display name, lowercase slug.
    pub workspace: String,
    /// Work channels, without `#`, in presentation order.
    pub channels: Vec<String>,
    /// Sheep in the team, in presentation order.
    pub sheep: Vec<SetupSheep>,
    /// Whether bots may talk to each other inside shared channels.
    pub bots_talk: bool,
}

impl SetupProposal {
    /// Builds a draft from the real project facts and the human's description.
    /// A writer is suggested only for a dirty Git repository when the human
    /// explicitly asked for changes.
    pub fn suggest(
        project: &str,
        facts: &ProjectFacts,
        brain: &str,
        brain_model: Option<&str>,
    ) -> Self {
        let workspace = facts.workspace.clone();
        let team_channel = workspace.clone();
        let mut channels = vec![team_channel.clone()];
        if facts.git.is_some() {
            channels.push("reviews".to_owned());
        }
        if facts.release_configured && channels.len() < MAX_CHANNELS {
            channels.push("releases".to_owned());
        }

        let mut sheep = vec![SetupSheep {
            name: "scout".to_owned(),
            template: "repo-scout".to_owned(),
            fence: "read".to_owned(),
            channel: team_channel.clone(),
            cli: brain.to_owned(),
            model: brain_model.map(str::to_owned),
        }];
        if facts.git.is_some() {
            sheep.push(SetupSheep {
                name: "reviewer".to_owned(),
                template: "reviewer".to_owned(),
                fence: "read".to_owned(),
                channel: "reviews".to_owned(),
                cli: brain.to_owned(),
                model: brain_model.map(str::to_owned),
            });
        }
        if facts.check.is_some() {
            sheep.push(SetupSheep {
                name: "tester".to_owned(),
                template: "test-runner".to_owned(),
                fence: "read".to_owned(),
                channel: if facts.git.is_some() {
                    "reviews".to_owned()
                } else {
                    team_channel.clone()
                },
                cli: brain.to_owned(),
                model: brain_model.map(str::to_owned),
            });
        }
        if facts.git == Some(GitState::Dirty) && requests_changes(project) {
            sheep.push(SetupSheep {
                name: "fixer".to_owned(),
                template: "fixer".to_owned(),
                fence: "write".to_owned(),
                channel: "reviews".to_owned(),
                cli: brain.to_owned(),
                model: brain_model.map(str::to_owned),
            });
        }
        if facts.kind == ProjectKind::Plain
            && ["incident", "outage", "production error"]
                .iter()
                .any(|word| project.to_lowercase().contains(word))
        {
            sheep.push(SetupSheep {
                name: "incident".to_owned(),
                template: "incident".to_owned(),
                fence: "read".to_owned(),
                channel: team_channel,
                cli: brain.to_owned(),
                model: brain_model.map(str::to_owned),
            });
        }
        sheep.truncate(MAX_SHEEP);

        Self {
            workspace,
            channels,
            sheep,
            bots_talk: false,
        }
    }

    /// The team channel: the first work channel, which follows the workspace
    /// name while the draft is edited.
    pub fn team_channel(&self) -> &str {
        self.channels.first().map(String::as_str).unwrap_or("flock")
    }

    /// Sheep with the `write` fence.
    pub fn write_sheep(&self) -> usize {
        self.sheep
            .iter()
            .filter(|sheep| sheep.fence == "write")
            .count()
    }

    /// Finds one sheep by exact name.
    pub fn sheep(&self, name: &str) -> Option<&SetupSheep> {
        self.sheep.iter().find(|sheep| sheep.name == name)
    }

    /// Applies one edit to the draft. The edit is applied to a clone, checked
    /// against every invariant and only then committed, so a refused edit can
    /// never leave half a rename behind.
    pub fn apply(&mut self, adjustment: &Adjustment) -> Result<(), String> {
        let mut next = self.clone();
        next.apply_inner(adjustment)?;
        next.validate()?;
        *self = next;
        Ok(())
    }

    /// Checks every invariant of a first team draft.
    pub fn validate(&self) -> Result<(), String> {
        if self.workspace.is_empty() {
            return Err("the draft needs a workspace name".to_owned());
        }
        if normalize_display_name(&self.workspace).as_deref() != Some(self.workspace.as_str()) {
            return Err("the workspace name is not a lowercase slug".to_owned());
        }
        if self.channels.is_empty() {
            return Err("the draft needs one work channel".to_owned());
        }
        if self.channels.first() != Some(&self.workspace) {
            return Err("the team channel must follow the workspace name".to_owned());
        }
        if self.channels.len() > MAX_CHANNELS {
            return Err(format!(
                "a first team has at most {MAX_CHANNELS} channels plus #flock"
            ));
        }
        if self.sheep.len() > MAX_SHEEP {
            return Err(format!("a first team has at most {MAX_SHEEP} sheep"));
        }
        if self.write_sheep() > MAX_WRITE_SHEEP {
            return Err(format!(
                "a first team has at most {MAX_WRITE_SHEEP} sheep with write"
            ));
        }
        for (index, channel) in self.channels.iter().enumerate() {
            if !is_channel_slug(channel) {
                return Err(format!("`{channel}` is not a channel name"));
            }
            if channel == FLOCK_CHANNEL {
                return Err(format!(
                    "#{FLOCK_CHANNEL} is reserved for the built-in channel"
                ));
            }
            if self.channels[..index].contains(channel) {
                return Err(format!("#{channel} appears twice in the draft"));
            }
        }
        for (index, sheep) in self.sheep.iter().enumerate() {
            if self.sheep[..index]
                .iter()
                .any(|other| other.name == sheep.name)
            {
                return Err(format!("`{}` appears twice in the draft", sheep.name));
            }
            if !self.channels.contains(&sheep.channel) {
                return Err(format!(
                    "`{}` posts in #{} outside the draft",
                    sheep.name, sheep.channel
                ));
            }
            if normalize_display_name(&sheep.name).as_deref() != Some(sheep.name.as_str()) {
                return Err(format!("`{}` is not a lowercase sheep name", sheep.name));
            }
            if !SETUP_TEMPLATES.contains(&sheep.template.as_str()) {
                return Err(format!("`{}` has an unknown template", sheep.name));
            }
            if sheep.cli != sheep.cli.to_lowercase() || !is_supported_engine(&sheep.cli) {
                return Err(format!("`{}` names an unknown engine", sheep.name));
            }
            if sheep
                .model
                .as_ref()
                .is_some_and(|model| !is_valid_model_id(model))
            {
                return Err(format!("`{}` has an invalid model id", sheep.name));
            }
            if sheep.fence != "read" && sheep.fence != "write" {
                return Err(format!("`{}` has an unknown fence", sheep.name));
            }
        }
        Ok(())
    }

    fn apply_inner(&mut self, adjustment: &Adjustment) -> Result<(), String> {
        match adjustment {
            Adjustment::RenameWorkspace(to) => {
                let to = normalize_display_name(to).ok_or_else(|| {
                    "workspace names are one lowercase word; try `rename the workspace to flocks`"
                        .to_owned()
                })?;
                if to == self.workspace {
                    return Ok(());
                }
                if self
                    .channels
                    .iter()
                    .any(|channel| channel == &to && channel != &self.workspace)
                {
                    return Err(format!("#{to} is already a channel in the draft"));
                }
                if let Some(channel) = self
                    .channels
                    .iter_mut()
                    .find(|channel| **channel == self.workspace)
                {
                    *channel = to.clone();
                }
                for sheep in &mut self.sheep {
                    if sheep.channel == self.workspace {
                        sheep.channel = to.clone();
                    }
                }
                self.workspace = to;
                Ok(())
            }
            Adjustment::RenameChannel { from, to } => {
                let from = channel_slug(from)?;
                let to = channel_slug(to)?;
                if from == to {
                    return Ok(());
                }
                if self.channels.contains(&to) {
                    return Err(format!("#{to} is already in the draft"));
                }
                if from == self.workspace {
                    return Err(
                        "the team channel follows the workspace name; rename the workspace instead"
                            .to_owned(),
                    );
                }
                let channel = self
                    .channels
                    .iter_mut()
                    .find(|channel| **channel == from)
                    .ok_or_else(|| format!("#{from} is not in the draft"))?;
                *channel = to.clone();
                for sheep in &mut self.sheep {
                    if sheep.channel == from {
                        sheep.channel = to.clone();
                    }
                }
                Ok(())
            }
            Adjustment::AddChannel(raw) => {
                let channel = channel_slug(raw)?;
                if self.channels.len() >= MAX_CHANNELS {
                    return Err(format!(
                        "a first team has at most {MAX_CHANNELS} channels plus #flock"
                    ));
                }
                if self.channels.contains(&channel) {
                    return Err(format!("#{channel} is already in the draft"));
                }
                self.channels.push(channel);
                Ok(())
            }
            Adjustment::DropChannel(raw) => {
                let channel = channel_slug(raw)?;
                if channel == self.workspace {
                    return Err(
                        "the team channel follows the workspace name; rename the workspace instead"
                            .to_owned(),
                    );
                }
                let before = self.channels.len();
                self.channels.retain(|item| *item != channel);
                if self.channels.len() == before {
                    return Err(format!("#{channel} is not in the draft"));
                }
                if self.sheep.iter().any(|sheep| sheep.channel == channel) {
                    let fallback = self.team_channel().to_owned();
                    for sheep in self
                        .sheep
                        .iter_mut()
                        .filter(|sheep| sheep.channel == channel)
                    {
                        sheep.channel = fallback.clone();
                    }
                }
                Ok(())
            }
            Adjustment::DropSheep(raw) => {
                let name = sheep_name(raw)?;
                let before = self.sheep.len();
                self.sheep.retain(|sheep| sheep.name != name);
                if self.sheep.len() == before {
                    return Err(format!("`{name}` is not in the draft"));
                }
                Ok(())
            }
            Adjustment::RenameSheep { from, to } => {
                let from = sheep_name(from)?;
                let to = normalize_display_name(to).ok_or_else(|| {
                    "sheep names are one lowercase word; try `rename scout to mapper`".to_owned()
                })?;
                if from == to {
                    return Ok(());
                }
                if self.sheep.iter().any(|sheep| sheep.name == to) {
                    return Err(format!("`{to}` is already in the draft"));
                }
                let sheep = self
                    .sheep
                    .iter_mut()
                    .find(|sheep| sheep.name == from)
                    .ok_or_else(|| format!("`{from}` is not in the draft"))?;
                sheep.name = to;
                Ok(())
            }
        }
    }

    /// Changes the brain CLI of one sheep.
    pub fn set_sheep_cli(&mut self, name: &str, cli: &str) {
        if let Some(sheep) = self.sheep.iter_mut().find(|sheep| sheep.name == name) {
            sheep.cli = cli.to_lowercase();
        }
    }

    /// Changes the optional model override of one sheep.
    pub fn set_sheep_model(&mut self, name: &str, model: Option<String>) {
        if let Some(sheep) = self.sheep.iter_mut().find(|sheep| sheep.name == name) {
            sheep.model = model;
        }
    }

    /// Changes the home channel of one sheep. The channel must be in the draft
    /// or be the team channel; a sheep never posts to a channel it has no
    /// access to.
    pub fn set_sheep_channel(&mut self, name: &str, channel: &str) -> Result<(), String> {
        let channel = channel_slug(channel)?;
        if !self.channels.contains(&channel) {
            return Err(format!("#{channel} is not in the draft"));
        }
        let sheep = self
            .sheep
            .iter_mut()
            .find(|sheep| sheep.name == name)
            .ok_or_else(|| format!("`{name}` is not in the draft"))?;
        sheep.channel = channel;
        Ok(())
    }

    /// Confirmation copy: `create 3 sheep, 2 channels and workspace sheeps?`.
    pub fn confirmation_line(&self) -> String {
        format!(
            "create {} sheep, {} channels and workspace {}?",
            self.sheep.len(),
            self.channels.len(),
            self.workspace
        )
    }
}

/// One edit parsed from a human sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Adjustment {
    /// `rename the workspace to flocks`
    RenameWorkspace(String),
    /// `rename #reviews to #checks`
    RenameChannel {
        /// Current channel name, with or without `#`.
        from: String,
        /// New channel name, with or without `#`.
        to: String,
    },
    /// `add #ops`
    AddChannel(String),
    /// `drop #releases`
    DropChannel(String),
    /// `drop fixer`
    DropSheep(String),
    /// `rename scout to mapper`
    RenameSheep {
        /// Current name.
        from: String,
        /// New name.
        to: String,
    },
}

/// Parses one human edit. Several clauses may be chained with `and`, `,` or
/// `;`; an unrecognized clause returns a short, lowercase hint.
pub fn parse_adjustment(input: &str) -> Result<Vec<Adjustment>, String> {
    let mut parsed = Vec::new();
    for clause in split_clauses(input) {
        parsed.push(parse_clause(&clause)?);
    }
    if parsed.is_empty() {
        return Err(hint());
    }
    Ok(parsed)
}

/// Lowercase hint used when an edit is not understood.
pub fn hint() -> String {
    "i can name a workspace, channel or sheep. try `rename the workspace to flocks`, \
     `drop #reviews` or `drop scout`"
        .to_owned()
}

fn split_clauses(input: &str) -> Vec<String> {
    input
        .split([',', ';'])
        .flat_map(|part| part.split(" and "))
        .map(|part| part.trim().trim_end_matches('.').to_lowercase())
        .filter(|part| !part.is_empty())
        .collect()
}

fn parse_clause(clause: &str) -> Result<Adjustment, String> {
    let clause = clause.trim();
    for prefix in ["rename ", "call "] {
        if let Some(rest) = clause.strip_prefix(prefix) {
            return parse_rename(rest);
        }
    }
    for prefix in ["drop ", "remove ", "delete ", "archive "] {
        if let Some(rest) = clause.strip_prefix(prefix) {
            return parse_drop(rest);
        }
    }
    for prefix in ["add ", "create "] {
        if let Some(rest) = clause.strip_prefix(prefix) {
            let rest = rest.trim();
            let rest = rest.strip_prefix("channel ").unwrap_or(rest);
            if rest.is_empty() {
                return Err(hint());
            }
            return Ok(Adjustment::AddChannel(
                rest.trim_start_matches('#').to_owned(),
            ));
        }
    }
    if let Some(rest) = clause.strip_prefix("workspace ") {
        return Ok(Adjustment::RenameWorkspace(rest.trim().to_owned()));
    }
    if let Some(rest) = clause.strip_prefix("#") {
        if rest.is_empty() {
            return Err(hint());
        }
        return Ok(Adjustment::DropChannel(rest.to_owned()));
    }
    if let Some(rest) = clause.strip_prefix("channel ") {
        return Ok(Adjustment::DropChannel(
            rest.trim_start_matches('#').to_owned(),
        ));
    }
    Err(hint())
}

fn parse_rename(rest: &str) -> Result<Adjustment, String> {
    let rest = rest.trim();
    let Some((target, value)) = split_on_to(rest) else {
        return Err(hint());
    };
    let target = target.trim();
    let value = value.trim();
    if value.is_empty() {
        return Err(hint());
    }
    let target = target.strip_prefix("the ").unwrap_or(target);
    if matches!(target, "workspace" | "ws") {
        return Ok(Adjustment::RenameWorkspace(value.to_owned()));
    }
    let channel_target = target.strip_prefix("channel ").unwrap_or(target);
    if target.starts_with('#') || channel_target != target {
        return Ok(Adjustment::RenameChannel {
            from: channel_target.trim_start_matches('#').to_owned(),
            to: value.trim_start_matches('#').to_owned(),
        });
    }
    Ok(Adjustment::RenameSheep {
        from: target.to_owned(),
        to: value.to_owned(),
    })
}

fn split_on_to(rest: &str) -> Option<(&str, &str)> {
    rest.split_once(" to ")
        .or_else(|| rest.split_once(" as "))
        .or_else(|| rest.split_once('='))
}

fn parse_drop(rest: &str) -> Result<Adjustment, String> {
    let rest = rest.trim();
    let rest = rest.strip_prefix("the ").unwrap_or(rest);
    if let Some(channel) = rest.strip_prefix('#') {
        if channel.is_empty() {
            return Err(hint());
        }
        return Ok(Adjustment::DropChannel(channel.to_owned()));
    }
    if let Some(channel) = rest.strip_prefix("channel ") {
        return Ok(Adjustment::DropChannel(
            channel.trim().trim_start_matches('#').to_owned(),
        ));
    }
    if let Some(sheep) = rest.strip_prefix("sheep ") {
        return Ok(Adjustment::DropSheep(sheep.trim().to_owned()));
    }
    if rest.is_empty() {
        return Err(hint());
    }
    Ok(Adjustment::DropSheep(rest.to_owned()))
}

fn channel_slug(raw: &str) -> Result<String, String> {
    let value = raw.trim().trim_start_matches('#');
    normalize_display_name(value).ok_or_else(|| format!("`{value}` is not a channel name"))
}

fn is_channel_slug(value: &str) -> bool {
    normalize_display_name(value).as_deref() == Some(value)
}

fn sheep_name(raw: &str) -> Result<String, String> {
    normalize_display_name(raw)
        .ok_or_else(|| "sheep names are one lowercase word; try `drop scout`".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(git: Option<GitState>) -> SetupProposal {
        let mut facts = ProjectFacts::plain("sheeps");
        facts.git = git;
        if git.is_some() {
            facts.kind = ProjectKind::Rust;
            facts.manifests = vec!["cargo.toml".to_owned()];
            facts.check = Some(crate::project::CheckCommand::new("cargo", &["test"]));
        }
        SetupProposal::suggest(
            "fix a terminal control plane",
            &facts,
            "opencode",
            Some("provider/model"),
        )
    }

    /// Regression: `#flock` is built in. No add, rename or workspace rename may
    /// create a second channel with that name, and a refused edit changes nothing.
    #[test]
    fn flock_is_reserved_for_add_and_rename() {
        let mut dirty = draft(Some(GitState::Dirty));
        let before = dirty.clone();
        assert!(
            dirty
                .apply(&Adjustment::AddChannel("flock".to_owned()))
                .is_err()
        );
        assert!(
            dirty
                .apply(&Adjustment::RenameChannel {
                    from: "reviews".to_owned(),
                    to: "#flock".to_owned(),
                })
                .is_err()
        );
        assert!(
            dirty
                .apply(&Adjustment::RenameWorkspace("flock".to_owned()))
                .is_err()
        );
        assert_eq!(dirty, before);
        assert!(
            dirty
                .apply(&Adjustment::AddChannel("ops".to_owned()))
                .is_ok()
        );
    }

    #[test]
    fn defaults_follow_the_git_state() {
        let dirty = draft(Some(GitState::Dirty));
        assert_eq!(dirty.workspace, "sheeps");
        assert_eq!(dirty.channels, vec!["sheeps", "reviews"]);
        assert_eq!(
            dirty
                .sheep
                .iter()
                .map(|sheep| (sheep.name.as_str(), sheep.fence.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("scout", "read"),
                ("reviewer", "read"),
                ("tester", "read"),
                ("fixer", "write"),
            ]
        );

        let clean = draft(Some(GitState::Clean));
        assert_eq!(clean.sheep.len(), 3);
        assert_eq!(clean.write_sheep(), 0);

        let plain = draft(None);
        assert_eq!(plain.channels, vec!["sheeps"]);
        assert_eq!(plain.sheep.len(), 1);
        assert_eq!(plain.sheep[0].channel, "sheeps");
    }

    #[test]
    fn suggestion_is_always_lowercase() {
        let dirty = draft(Some(GitState::Dirty));
        for line in [dirty.workspace.clone(), dirty.confirmation_line()]
            .into_iter()
            .chain(dirty.channels.iter().cloned())
            .chain(
                dirty
                    .sheep
                    .iter()
                    .flat_map(|sheep| [sheep.name.clone(), sheep.template.clone()]),
            )
        {
            assert_eq!(line, line.to_lowercase(), "not lowercase: {line}");
        }
    }

    #[test]
    fn renaming_the_workspace_renames_its_channel() {
        let mut proposal = draft(Some(GitState::Clean));
        proposal
            .apply(&Adjustment::RenameWorkspace("flocks".to_owned()))
            .unwrap();
        assert_eq!(proposal.workspace, "flocks");
        assert_eq!(proposal.channels, vec!["flocks", "reviews"]);
        assert_eq!(proposal.sheep[0].channel, "flocks");
        assert_eq!(proposal.sheep[1].channel, "reviews");
    }

    #[test]
    fn dropping_a_channel_moves_its_sheep_to_the_team_channel() {
        let mut proposal = draft(Some(GitState::Clean));
        proposal
            .apply(&Adjustment::DropChannel("reviews".to_owned()))
            .unwrap();
        assert_eq!(proposal.channels, vec!["sheeps"]);
        assert!(proposal.sheep.iter().all(|sheep| sheep.channel == "sheeps"));
    }

    #[test]
    fn dropping_a_sheep_never_touches_the_other_rows() {
        let mut proposal = draft(Some(GitState::Dirty));
        proposal
            .apply(&Adjustment::DropSheep("fixer".to_owned()))
            .unwrap();
        assert_eq!(proposal.sheep.len(), 3);
        assert!(proposal.sheep("fixer").is_none());
        assert_eq!(proposal.write_sheep(), 0);
    }

    #[test]
    fn channel_and_sheep_caps_are_refused() {
        let mut proposal = draft(Some(GitState::Dirty));
        proposal
            .apply(&Adjustment::AddChannel("ops".to_owned()))
            .unwrap();
        let error = proposal
            .apply(&Adjustment::AddChannel("more".to_owned()))
            .unwrap_err();
        assert!(error.contains("at most 3"));

        proposal
            .apply(&Adjustment::RenameSheep {
                from: "scout".to_owned(),
                to: "fixer".to_owned(),
            })
            .unwrap_err();
    }

    #[test]
    fn parses_a_chain_of_edits() {
        let edits = parse_adjustment("rename the workspace to sheeps and drop #releases").unwrap();
        assert_eq!(
            edits,
            vec![
                Adjustment::RenameWorkspace("sheeps".to_owned()),
                Adjustment::DropChannel("releases".to_owned()),
            ]
        );
        assert_eq!(
            parse_adjustment("drop fixer").unwrap(),
            vec![Adjustment::DropSheep("fixer".to_owned())]
        );
        assert_eq!(
            parse_adjustment("rename scout to mapper").unwrap(),
            vec![Adjustment::RenameSheep {
                from: "scout".to_owned(),
                to: "mapper".to_owned(),
            }]
        );
        assert_eq!(
            parse_adjustment("add #ops").unwrap(),
            vec![Adjustment::AddChannel("ops".to_owned())]
        );
    }

    #[test]
    fn unknown_edits_return_one_lowercase_hint() {
        let error = parse_adjustment("make it better").unwrap_err();
        assert!(!error.chars().any(char::is_uppercase));
        assert!(error.contains("workspace"));
    }

    #[test]
    fn a_sheep_cannot_move_to_a_channel_outside_the_draft() {
        let mut proposal = draft(None);
        let error = proposal.set_sheep_channel("scout", "nope").unwrap_err();
        assert!(error.contains("#nope"));
        proposal.set_sheep_channel("scout", "sheeps").unwrap();
    }

    #[test]
    fn validate_rejects_unknown_engines_and_templates() {
        let mut proposal = draft(None);
        proposal.sheep[0].cli = "../evil".to_owned();
        assert!(proposal.validate().is_err());

        proposal.sheep[0].cli = "opencode".to_owned();
        proposal.sheep[0].template = "../../escape".to_owned();
        assert!(proposal.validate().is_err());

        proposal.sheep[0].template = "repo-scout".to_owned();
        proposal.validate().expect("defaults are valid");
    }

    #[test]
    fn dirty_tree_without_change_intent_has_no_writer() {
        let mut facts = ProjectFacts::plain("sheeps");
        facts.git = Some(GitState::Dirty);
        let proposal = SetupProposal::suggest("a terminal control plane", &facts, "opencode", None);
        assert_eq!(proposal.write_sheep(), 0);
        assert!(proposal.sheep("fixer").is_none());
    }

    #[test]
    fn real_check_command_adds_a_test_runner() {
        let mut facts = ProjectFacts::plain("api");
        facts.kind = ProjectKind::Node;
        facts.check = Some(crate::project::CheckCommand::new("bun", &["run", "test"]));
        let proposal = SetupProposal::suggest("review the api", &facts, "codex", None);
        let tester = proposal.sheep("tester").expect("test runner");
        assert_eq!(tester.template, "test-runner");
        assert_eq!(tester.channel, "api");
        assert_eq!(tester.model, None);
    }

    #[test]
    fn release_config_adds_a_release_channel() {
        let mut facts = ProjectFacts::plain("sheeps");
        facts.git = Some(GitState::Clean);
        facts.release_configured = true;
        let proposal = SetupProposal::suggest("review the diff", &facts, "opencode", None);
        assert_eq!(proposal.channels, vec!["sheeps", "reviews", "releases"]);
    }

    #[test]
    fn channel_rename_moves_its_sheep() {
        let mut proposal = draft(Some(GitState::Clean));
        proposal
            .apply(&Adjustment::RenameChannel {
                from: "reviews".to_owned(),
                to: "checks".to_owned(),
            })
            .unwrap();
        assert_eq!(proposal.channels, vec!["sheeps", "checks"]);
        assert!(
            proposal
                .sheep
                .iter()
                .all(|sheep| sheep.channel != "reviews")
        );
        assert_eq!(
            parse_adjustment("rename channel reviews to checks").unwrap(),
            vec![Adjustment::RenameChannel {
                from: "reviews".to_owned(),
                to: "checks".to_owned(),
            }]
        );
    }

    #[test]
    fn confirmation_copy_counts_objects() {
        let proposal = draft(Some(GitState::Dirty));
        assert_eq!(
            proposal.confirmation_line(),
            "create 4 sheep, 2 channels and workspace sheeps?"
        );
    }
}
