//! Read-only facts collected from the local project.
//!
//! The onboarding suggestion uses these facts instead of a fixed team. No file
//! content is treated as authority and no command in a check recipe is executed
//! while the draft is being built.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::onboarding::normalize_slug;

/// Local Git state of the pasture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GitState {
    /// A repository with uncommitted changes.
    Dirty,
    /// A repository with no uncommitted changes.
    Clean,
}

impl GitState {
    /// Lowercase label used in the details card.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Dirty => "git repo with local changes",
            Self::Clean => "git repo, clean tree",
        }
    }
}

/// Project ecosystem detected from real manifest files.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ProjectKind {
    Rust,
    Node,
    Python,
    Go,
    Ruby,
    Php,
    Elixir,
    Java,
    DotNet,
    Mixed,
    Plain,
}

impl ProjectKind {
    /// Lowercase label shown in the suggestion evidence.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Node => "node",
            Self::Python => "python",
            Self::Go => "go",
            Self::Ruby => "ruby",
            Self::Php => "php",
            Self::Elixir => "elixir",
            Self::Java => "java",
            Self::DotNet => "dotnet",
            Self::Mixed => "mixed",
            Self::Plain => "plain directory",
        }
    }
}

/// A check command discovered in the project, never executed by onboarding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckCommand {
    /// Executable name.
    pub program: String,
    /// Structured arguments, with no shell string.
    pub args: Vec<String>,
    /// Lowercase display line.
    pub display: String,
}

impl CheckCommand {
    /// Validates a recipe read from an untrusted resume draft.
    pub fn validate(&self) -> Result<(), String> {
        for value in std::iter::once(&self.program)
            .chain(self.args.iter())
            .chain(std::iter::once(&self.display))
        {
            if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
                return Err("the project check command is invalid".to_owned());
            }
        }
        Ok(())
    }

    /// Builds a command from structured arguments.
    pub fn new(program: impl Into<String>, args: &[&str]) -> Self {
        let program = program.into();
        let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
        let display = std::iter::once(program.as_str())
            .chain(args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        Self {
            program,
            args,
            display,
        }
    }
}

/// Facts collected from one workspace path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectFacts {
    /// Lowercase workspace slug derived from the directory.
    pub workspace: String,
    /// Detected ecosystem.
    pub kind: ProjectKind,
    /// Manifest files found at the project root, relative and lowercase.
    pub manifests: Vec<String>,
    /// Git state, when the path is inside a repository.
    pub git: Option<GitState>,
    /// A real project check command, when one can be derived.
    pub check: Option<CheckCommand>,
    /// Whether test files or test configuration were found.
    pub has_tests: bool,
    /// Whether release configuration or a release script was found.
    pub release_configured: bool,
}

impl ProjectFacts {
    /// Facts for an empty directory. The scanner replaces every field it can
    /// observe; this constructor is also useful in pure tests.
    pub fn plain(workspace: &str) -> Self {
        Self {
            workspace: normalize_slug(workspace),
            kind: ProjectKind::Plain,
            manifests: Vec::new(),
            git: None,
            check: None,
            has_tests: false,
            release_configured: false,
        }
    }

    /// Validates facts loaded from an untrusted resume draft.
    pub fn validate(&self) -> Result<(), String> {
        if crate::onboarding::normalize_display_name(&self.workspace).as_deref()
            != Some(self.workspace.as_str())
        {
            return Err("the project workspace is invalid".to_owned());
        }
        if self.manifests.len() > 16
            || self.manifests.iter().any(|name| {
                name.is_empty()
                    || name.len() > 128
                    || !name
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '*' | '_' | '-'))
            })
        {
            return Err("the project manifest list is invalid".to_owned());
        }
        if let Some(check) = &self.check {
            check.validate()?;
        }
        Ok(())
    }

    /// One lowercase evidence line for the conversation.
    pub fn summary(&self) -> String {
        let mut parts = vec![self.kind.label().to_owned()];
        if let Some(git) = self.git {
            parts.push(git.label().to_owned());
        }
        if !self.manifests.is_empty() {
            parts.push(format!("manifests {}", self.manifests.join(", ")));
        }
        if let Some(check) = &self.check {
            parts.push(format!("check {}", check.display));
        }
        if self.release_configured {
            parts.push("release config".to_owned());
        }
        format!("i found {}", parts.join(" · "))
    }
}

/// Whether the human explicitly asked for code changes. A dirty tree alone is
/// not consent to suggest a writer.
pub fn requests_changes(project: &str) -> bool {
    let project = project.to_lowercase();
    [
        "fix",
        "implement",
        "change",
        "add",
        "build",
        "refactor",
        "update",
        "migrate",
        "repair",
        "write",
        "develop",
        "create",
        "patch",
    ]
    .iter()
    .any(|word| {
        project
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .any(|part| part == *word)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_uses_only_observed_facts() {
        let mut facts = ProjectFacts::plain("My Project");
        facts.kind = ProjectKind::Rust;
        facts.manifests = vec!["cargo.toml".to_owned()];
        facts.git = Some(GitState::Dirty);
        facts.check = Some(CheckCommand::new("cargo", &["test"]));
        let summary = facts.summary();
        assert_eq!(facts.workspace, "my-project");
        assert!(summary.contains("rust"));
        assert!(summary.contains("cargo.toml"));
        assert!(summary.contains("cargo test"));
        assert!(!summary.chars().any(char::is_uppercase));
    }

    #[test]
    fn facts_reject_control_characters_from_a_draft() {
        let mut facts = ProjectFacts::plain("sheeps");
        facts.check = Some(CheckCommand {
            program: "cargo".to_owned(),
            args: vec!["test\ninjected".to_owned()],
            display: "cargo test".to_owned(),
        });
        assert!(facts.validate().is_err());
    }

    #[test]
    fn change_intent_requires_a_real_word() {
        assert!(requests_changes("fix the login bug"));
        assert!(requests_changes("implement a terminal control plane"));
        assert!(!requests_changes("a terminal control plane"));
        assert!(!requests_changes("prefix"));
    }
}
