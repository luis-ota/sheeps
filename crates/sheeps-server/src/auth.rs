//! Scoped tokens and principal classes.
//!
//! A token resolves exactly one workspace and never has an approval scope.
//! Approval is a separate class, built only by the local human surface
//! (docs/architecture/automation-server.md §5.1 and §5.3).

use crate::crypto::{constant_time_eq, token_hash};
use crate::error::{ServerError, ServerResult};
use crate::store::approvals::HumanPrincipal;

/// Scope granted to a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Read runs, deliveries, events and gates.
    Read,
    /// Create a run or trigger an automation.
    RunCreate,
    /// Control a run (cancel, pause).
    RunControl,
}

impl Scope {
    /// Stable contract name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::RunCreate => "run:create",
            Self::RunControl => "run:control",
        }
    }
}

/// Token configured in memory; only the hash is kept.
#[derive(Debug, Clone)]
pub struct ApiToken {
    /// Public token id.
    pub token_id: String,
    /// Hexadecimal SHA-256 of the token.
    pub token_sha256: String,
    /// Single workspace.
    pub workspace_id: String,
    /// Granted scopes.
    pub scopes: Vec<Scope>,
}

impl ApiToken {
    /// Builds the configuration from the clear-text secret without retaining it.
    pub fn new(
        token_id: impl Into<String>,
        token: &str,
        workspace_id: impl Into<String>,
        scopes: Vec<Scope>,
    ) -> Self {
        Self {
            token_id: token_id.into(),
            token_sha256: token_hash(token),
            workspace_id: workspace_id.into(),
            scopes,
        }
    }

    /// Checks a clear-text token in constant time.
    pub fn matches(&self, token: &str) -> bool {
        constant_time_eq(token_hash(token).as_bytes(), self.token_sha256.as_bytes())
    }
}

/// Authenticated principal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Principal {
    /// Local human session (TUI/CLI or loopback listener).
    Human(HumanPrincipal),
    /// API client with a scoped token.
    ApiToken {
        /// Token id.
        token_id: String,
        /// Token workspace.
        workspace_id: String,
        /// Scopes.
        scopes: Vec<Scope>,
    },
    /// Internal automation/worker.
    Automation {
        /// Automation id.
        automation_id: String,
        /// Workspace.
        workspace_id: String,
    },
    /// Webhook hook already verified by HMAC.
    Hook {
        /// Hook id.
        hook_id: String,
        /// Workspace.
        workspace_id: String,
    },
}

impl Principal {
    /// Resolved workspace, when there is one.
    pub fn workspace_id(&self) -> Option<&str> {
        match self {
            Self::Human(_) => None,
            Self::ApiToken { workspace_id, .. }
            | Self::Automation { workspace_id, .. }
            | Self::Hook { workspace_id, .. } => Some(workspace_id),
        }
    }

    /// Name for auditing; never contains the token.
    pub fn actor(&self) -> String {
        match self {
            Self::Human(human) => human.actor().to_owned(),
            Self::ApiToken { token_id, .. } => format!("token:{token_id}"),
            Self::Automation { automation_id, .. } => format!("automation:{automation_id}"),
            Self::Hook { hook_id, .. } => format!("hook:{hook_id}"),
        }
    }

    /// Requires the read scope.
    pub fn require_read(&self) -> ServerResult<()> {
        self.require(Scope::Read)
    }

    /// Requires `run:create`.
    pub fn require_run_create(&self) -> ServerResult<()> {
        self.require(Scope::RunCreate)
    }

    /// Requires `run:control`.
    pub fn require_run_control(&self) -> ServerResult<()> {
        self.require(Scope::RunControl)
    }

    /// Whether this is a local human.
    pub fn is_human(&self) -> bool {
        matches!(self, Self::Human(_))
    }

    fn require(&self, scope: Scope) -> ServerResult<()> {
        match self {
            Self::Human(_) => Ok(()),
            Self::ApiToken { scopes, .. } if scopes.contains(&scope) => Ok(()),
            Self::ApiToken { .. } => Err(ServerError::ScopeDenied),
            _ => Err(ServerError::ScopeDenied),
        }
    }
}

/// Registry of configured tokens.
#[derive(Debug, Default, Clone)]
pub struct TokenRegistry {
    tokens: Vec<ApiToken>,
}

impl TokenRegistry {
    /// Creates an empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a token.
    pub fn add(&mut self, token: ApiToken) {
        self.tokens.push(token);
    }

    /// Authenticates an `Authorization: Bearer ...` header.
    pub fn authenticate(&self, header: Option<&str>) -> ServerResult<Principal> {
        let header = header.ok_or(ServerError::TokenInvalid)?;
        let token = header
            .strip_prefix("Bearer ")
            .or_else(|| header.strip_prefix("bearer "))
            .ok_or(ServerError::TokenInvalid)?
            .trim();
        if token.is_empty() || token.len() > 512 || token.chars().any(char::is_control) {
            return Err(ServerError::TokenInvalid);
        }
        for configured in &self.tokens {
            if configured.matches(token) {
                return Ok(Principal::ApiToken {
                    token_id: configured.token_id.clone(),
                    workspace_id: configured.workspace_id.clone(),
                    scopes: configured.scopes.clone(),
                });
            }
        }
        Err(ServerError::TokenInvalid)
    }
}

/// Checks that the route workspace is the token's workspace.
pub fn require_workspace(principal: &Principal, workspace_id: &str) -> ServerResult<()> {
    match principal.workspace_id() {
        Some(bound) if bound == workspace_id => Ok(()),
        Some(_) => Err(ServerError::WorkspaceMismatch),
        None => Err(ServerError::WorkspaceMismatch),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> TokenRegistry {
        let mut registry = TokenRegistry::new();
        registry.add(ApiToken::new(
            "ci",
            "tok_secret_value",
            "ws",
            vec![Scope::Read, Scope::RunCreate],
        ));
        registry
    }

    #[test]
    fn valid_token_resolves_workspace_and_scopes() {
        let principal = registry()
            .authenticate(Some("Bearer tok_secret_value"))
            .unwrap();
        assert_eq!(principal.workspace_id(), Some("ws"));
        assert!(principal.require_read().is_ok());
        assert!(principal.require_run_create().is_ok());
        assert_eq!(principal.actor(), "token:ci");
        assert!(!principal.actor().contains("tok_secret_value"));
    }

    #[test]
    fn invalid_or_missing_token_fails_closed() {
        assert!(registry().authenticate(None).is_err());
        assert!(registry().authenticate(Some("Bearer wrong")).is_err());
        assert!(registry().authenticate(Some("Basic abc")).is_err());
    }

    #[test]
    fn token_has_no_approval_scope_and_cannot_widen_workspace() {
        let principal = registry()
            .authenticate(Some("Bearer tok_secret_value"))
            .unwrap();
        assert!(require_workspace(&principal, "other").is_err());
        assert!(!principal.is_human());
        assert!(matches!(
            Principal::ApiToken {
                token_id: "x".into(),
                workspace_id: "ws".into(),
                scopes: vec![]
            }
            .require_read(),
            Err(ServerError::ScopeDenied)
        ));
    }
}
