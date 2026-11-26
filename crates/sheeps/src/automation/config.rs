use super::*;

/// Configuration of the embedded automation listener.
#[derive(Debug, Clone)]
pub struct AutomationServerConfig {
    /// Off by default: nothing listens until this is enabled explicitly.
    pub enabled: bool,
    /// Bind address of the HTTP listener.
    pub bind: SocketAddr,
    /// Operator bearer token for remote management routes.
    pub operator_token: Option<SecretValue>,
    /// Scoped token for read-only API routes.
    pub api_token: Option<SecretValue>,
    /// Workspace the API token is bound to.
    pub api_workspace: Option<String>,
    /// Autonomy tick interval in milliseconds.
    pub tick_ms: u64,
    /// Enables the loopback human decision route.
    pub allow_local_approvals: bool,
    /// Signed webhook sources.
    pub hooks: Vec<HookConfig>,
    /// Durable automations.
    pub automations: Vec<AutomationConfig>,
    /// Registered sheep (typed argv, no shell).
    pub sheep: Vec<SheepSpec>,
}

impl Default for AutomationServerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bind: "127.0.0.1:8787".parse().expect("valid loopback address"),
            operator_token: None,
            api_token: None,
            api_workspace: None,
            tick_ms: 1_000,
            allow_local_approvals: false,
            hooks: Vec::new(),
            automations: Vec::new(),
            sheep: Vec::new(),
        }
    }
}

/// Flags of `sheeps server`. Flags take precedence over the file.
#[derive(Debug, Clone, Default)]
pub struct ServerArgs {
    /// Explicitly enables the listener.
    pub enable: bool,
    /// Bind address override.
    pub bind: Option<String>,
    /// Tick interval override, in milliseconds.
    pub tick_ms: Option<u64>,
    /// Operator TOML file with `[server]`, `[[hooks]]`, `[[sheep]]` and
    /// `[[automations]]`.
    pub config: Option<PathBuf>,
}

/// On-disk shape of the operator file. Unknown keys are errors, so a typo
/// never silently disables a hook.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct FileConfig {
    server: ServerSection,
    hooks: Vec<HookSection>,
    sheep: Vec<SheepSection>,
    automations: Vec<AutomationSection>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct ServerSection {
    enabled: bool,
    bind: Option<String>,
    tick_ms: Option<u64>,
    allow_local_approvals: bool,
    operator_token_env: Option<String>,
    api_token_env: Option<String>,
    api_workspace: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HookSection {
    id: String,
    workspace: String,
    source: String,
    key_id: String,
    secret_env: String,
    #[serde(default)]
    allowed_events: Vec<String>,
    #[serde(default)]
    disabled: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SheepSection {
    name: String,
    workspace: String,
    argv: Vec<String>,
    cwd: PathBuf,
    fence: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AutomationSection {
    id: String,
    workspace: String,
    sheep: String,
    prompt: String,
    hook: Option<String>,
    event: Option<String>,
    #[serde(default)]
    requires_approval: bool,
    priority: Option<u8>,
    max_attempts: Option<u32>,
}

/// Resolves a secret by environment variable name. The error names the
/// variable, never its value.
fn secret_from(env: &dyn Fn(&str) -> Option<String>, name: &str) -> Result<String, String> {
    env(name).ok_or_else(|| format!("environment variable {name} is not set"))
}

fn parse_fence(raw: &str) -> Result<Fence, String> {
    match raw {
        "read" => Ok(Fence::Read),
        "write" => Ok(Fence::Write),
        "act" => Ok(Fence::Act),
        _ => Err(format!(
            "invalid sheep fence {raw:?}; use read, write or act"
        )),
    }
}

/// Builds the listener configuration from the optional file, the flags and
/// the environment. The listener stays disabled unless the file enables it or
/// `--enable` is passed.
pub fn load_config(
    args: &ServerArgs,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<AutomationServerConfig, String> {
    let file = match &args.config {
        Some(path) => {
            let raw = std::fs::read_to_string(path)
                .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
            toml::from_str::<FileConfig>(&raw)
                .map_err(|error| format!("invalid server config: {error}"))?
        }
        None => FileConfig::default(),
    };
    let bind_raw = args
        .bind
        .clone()
        .or(file.server.bind.clone())
        .unwrap_or_else(|| "127.0.0.1:8787".to_owned());
    let bind: SocketAddr = bind_raw
        .parse()
        .map_err(|_| "invalid bind address".to_owned())?;
    let tick_ms = args.tick_ms.or(file.server.tick_ms).unwrap_or(1_000);
    if tick_ms == 0 {
        return Err("tick interval must be positive".to_owned());
    }
    let operator_token = file
        .server
        .operator_token_env
        .as_deref()
        .map(|name| secret_from(env, name).map(SecretValue::new))
        .transpose()?;
    let api_token = file
        .server
        .api_token_env
        .as_deref()
        .map(|name| secret_from(env, name).map(SecretValue::new))
        .transpose()?;
    let mut hooks = Vec::new();
    for section in file.hooks {
        let secret = secret_from(env, &section.secret_env)?;
        let mut hook = HookConfig::new(
            section.id,
            section.workspace,
            section.source,
            section.key_id,
            &secret,
        );
        hook.allowed_events = section.allowed_events;
        hook.disabled = section.disabled;
        hooks.push(hook);
    }
    let mut sheep = Vec::new();
    for section in file.sheep {
        sheep.push(
            SheepSpec::new(
                section.name,
                section.workspace,
                section.argv,
                section.cwd,
                parse_fence(&section.fence)?,
            )
            .map_err(|error| format!("invalid sheep: {}", error.code()))?,
        );
    }
    let mut automations = Vec::new();
    for section in file.automations {
        let mut automation =
            AutomationConfig::new(section.id, section.workspace, section.sheep, section.prompt);
        automation.hook_id = section.hook;
        automation.event = section.event;
        automation.requires_approval = section.requires_approval;
        if let Some(priority) = section.priority {
            automation.priority = priority;
        }
        if let Some(max_attempts) = section.max_attempts {
            automation.max_attempts = max_attempts;
        }
        automations.push(automation);
    }
    Ok(AutomationServerConfig {
        enabled: args.enable || file.server.enabled,
        bind,
        operator_token,
        api_token,
        api_workspace: file.server.api_workspace,
        tick_ms,
        allow_local_approvals: file.server.allow_local_approvals,
        hooks,
        automations,
        sheep,
    })
}

impl AutomationServerConfig {
    /// Exposure policy for the configured listener.
    pub fn listener_policy(&self) -> ServerResult<ListenerPolicy> {
        match &self.operator_token {
            Some(token) => Ok(ListenerPolicy::OperatorToken(token.clone())),
            None if self.bind.ip().is_loopback() => Ok(ListenerPolicy::LoopbackOnly),
            None => Err(ServerError::BadRequest(
                "non-loopback listener requires an operator token",
            )),
        }
    }

    /// Builds the edge over the canonical store.
    pub fn build_state(&self, store: Store) -> ServerResult<ServerState> {
        let mut hooks = HookRegistry::new();
        for hook in &self.hooks {
            hooks.add(hook.clone())?;
        }
        let mut automations = AutomationRegistry::new();
        for automation in &self.automations {
            automations.add(automation.clone())?;
        }
        let mut sheep = sheeps_server::SheepRegistry::new();
        for spec in &self.sheep {
            sheep.add(spec.clone())?;
        }
        let mut tokens = TokenRegistry::new();
        if let (Some(token), Some(workspace)) = (&self.api_token, &self.api_workspace) {
            tokens.add(ApiToken::new(
                "api",
                token.expose(),
                workspace.clone(),
                vec![Scope::Read],
            ));
        }
        let edge = ServerStore::from_backend(Box::new(CanonicalEdgeBackend { store }));
        Ok(ServerState::new(
            edge,
            hooks,
            tokens,
            automations,
            sheep,
            ServerConfig {
                allow_local_approvals: self.allow_local_approvals,
                ..ServerConfig::default()
            },
        ))
    }
}

/// Backend that lends the canonical writer connection to the edge.
pub struct CanonicalEdgeBackend {
    store: Store,
}

impl EdgeBackend for CanonicalEdgeBackend {
    fn connection(&self) -> &Connection {
        self.store.connection()
    }

    fn connection_mut(&mut self) -> &mut Connection {
        self.store.connection_mut()
    }
}
