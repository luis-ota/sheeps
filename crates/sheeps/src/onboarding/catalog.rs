//! Local CLI model discovery.
//!
//! Model ids are read from the CLI's own configuration and local catalog files.
//! No provider is contacted, no credential value is returned and no model id is
//! invented when the configuration is silent.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use sheeps_core::onboarding::SUPPORTED_ENGINES;

use super::detect::LocalEnvironment;

const MAX_CONFIG_BYTES: u64 = 512 * 1024;
const MAX_CODEX_CACHE_BYTES: u64 = 8 * 1024 * 1024;

/// Models observed for one engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EngineModels {
    /// Stable engine id.
    pub engine: String,
    /// Effective model configured by the CLI, when present.
    pub configured_model: Option<String>,
    /// Real model ids observed in configuration or a local catalog.
    pub models: Vec<String>,
    /// Local files that contributed evidence.
    pub sources: Vec<String>,
}

impl EngineModels {
    /// Empty evidence for one supported engine.
    pub(crate) fn new(engine: &str) -> Self {
        Self {
            engine: engine.to_owned(),
            configured_model: None,
            models: Vec::new(),
            sources: Vec::new(),
        }
    }

    /// Adds one opaque model id, preserving its case and order.
    pub fn add_model(&mut self, model: impl Into<String>) {
        let model = model.into();
        if sheeps_core::models::is_valid_model_id(&model) && !self.models.contains(&model) {
            self.models.push(model);
        }
    }

    /// Records the effective configured model and makes it the first option.
    pub fn configure(&mut self, model: Option<String>) {
        if let Some(model) = model.filter(|model| sheeps_core::models::is_valid_model_id(model)) {
            self.configured_model = Some(model.clone());
            self.models.retain(|item| item != &model);
            self.models.insert(0, model);
        }
    }

    /// Whether this CLI has enough local evidence to serve explicit tiers.
    pub fn has_models(&self) -> bool {
        !self.models.is_empty()
    }

    /// Suggests tiers from the configured model and observed sibling models.
    pub fn suggested_plan(&self) -> sheeps_core::models::ModelPlan {
        let mut plan = sheeps_core::models::ModelPlan::uniform(self.configured_model.clone());
        if self.engine == "codex"
            && let Some(family) = self
                .default_model()
                .and_then(|model| model.strip_suffix("-sol"))
        {
            for (tier, suffix) in [
                (sheeps_core::models::ModelTier::Simple, "luna"),
                (sheeps_core::models::ModelTier::Complex, "astra"),
            ] {
                let sibling = format!("{family}-{suffix}");
                let model = self
                    .models
                    .iter()
                    .find(|model| **model == sibling)
                    .or_else(|| {
                        self.models
                            .iter()
                            .find(|model| model.ends_with(&format!("-{suffix}")))
                    });
                plan.set(
                    tier,
                    model.cloned().or_else(|| self.configured_model.clone()),
                );
            }
        }
        plan
    }

    /// The CLI's configured model, without guessing from the option list.
    pub fn default_model(&self) -> Option<&str> {
        self.configured_model.as_deref()
    }
}

/// Discovers models for every supported engine.
pub(crate) fn discover(env: &LocalEnvironment, workspace: &Path) -> BTreeMap<String, EngineModels> {
    SUPPORTED_ENGINES
        .iter()
        .map(|spec| {
            let models = match spec.id {
                "opencode" => opencode_models(env, workspace),
                "codex" => codex_models(env, workspace),
                "claude" => claude_models(env, workspace),
                "gemini" => gemini_models(env, workspace),
                "aider" => aider_models(env, workspace),
                _ => EngineModels::new(spec.id),
            };
            (spec.id.to_owned(), models)
        })
        .collect()
}

fn opencode_models(env: &LocalEnvironment, workspace: &Path) -> EngineModels {
    let mut out = EngineModels::new("opencode");
    let mut paths = Vec::new();
    if let Some(path) = env.var("OPENCODE_CONFIG") {
        paths.push(PathBuf::from(path));
    }
    if let Some(config_home) = env.var("XDG_CONFIG_HOME") {
        paths.push(PathBuf::from(config_home).join("opencode/opencode.json"));
        paths.push(PathBuf::from(config_home).join("opencode/opencode.jsonc"));
    } else if let Some(home) = env.home.as_ref() {
        paths.push(home.join(".config/opencode/opencode.json"));
        paths.push(home.join(".config/opencode/opencode.jsonc"));
    }
    let ancestors = ancestors(workspace);
    for dir in &ancestors {
        paths.push(dir.join("opencode.json"));
        paths.push(dir.join("opencode.jsonc"));
    }
    for dir in &ancestors {
        paths.push(dir.join(".opencode/opencode.json"));
        paths.push(dir.join(".opencode/opencode.jsonc"));
    }
    paths.push(PathBuf::from("/etc/opencode/opencode.json"));
    paths.push(PathBuf::from("/etc/opencode/opencode.jsonc"));

    let mut provider_models: BTreeMap<String, BTreeMap<String, bool>> = BTreeMap::new();
    for path in paths {
        let Some(value) = read_jsonc(&path) else {
            continue;
        };
        out.sources.push(path.display().to_string());
        if let Some(model) = json_model(&value, env) {
            out.configure(Some(model));
        }
        if let Some(providers) = value
            .get("providers")
            .and_then(serde_json::Value::as_object)
        {
            for (provider, config) in providers {
                let disabled = config
                    .get("disabled")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                let entry = provider_models.entry(provider.clone()).or_default();
                if let Some(models) = config.get("models").and_then(serde_json::Value::as_object) {
                    for (model, settings) in models {
                        let model_disabled = settings
                            .get("disabled")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false);
                        entry.insert(model.clone(), disabled || model_disabled);
                    }
                }
            }
        }
        for key in ["agents", "commands"] {
            if let Some(items) = value.get(key).and_then(serde_json::Value::as_object) {
                for item in items.values() {
                    if let Some(model) = json_model(item, env) {
                        out.add_model(model);
                    }
                }
            }
        }
    }
    for (provider, models) in provider_models {
        for (model, disabled) in models {
            if !disabled {
                out.add_model(format!("{provider}/{model}"));
            }
        }
    }
    out.configure(out.configured_model.clone());
    out
}

fn codex_models(env: &LocalEnvironment, workspace: &Path) -> EngineModels {
    let mut out = EngineModels::new("codex");
    let home = env
        .var("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| env.home.as_ref().map(|home| home.join(".codex")));
    let Some(home) = home else {
        return out;
    };
    let user_path = home.join("config.toml");
    let user = read_toml(&user_path);
    if user.is_some() {
        out.sources.push(user_path.display().to_string());
    }
    let mut paths = vec![PathBuf::from("/etc/codex/config.toml"), user_path.clone()];
    if let Some(profile) = user
        .as_ref()
        .and_then(|value| value.get("profile"))
        .and_then(serde_json::Value::as_str)
    {
        paths.push(home.join(format!("{profile}.config.toml")));
    }
    if codex_project_is_trusted(user.as_ref(), workspace) {
        for dir in ancestors(workspace) {
            paths.push(dir.join(".codex/config.toml"));
        }
    }
    for path in paths {
        let Some(value) = read_toml(&path) else {
            continue;
        };
        if !out
            .sources
            .iter()
            .any(|source| source == &path.display().to_string())
        {
            out.sources.push(path.display().to_string());
        }
        if let Some(model) = value.get("model").and_then(serde_json::Value::as_str) {
            out.configure(Some(model.to_owned()));
        }
        for key in ["review_model", "agents.default_subagent_model"] {
            if let Some(model) = value.pointer(key).and_then(serde_json::Value::as_str) {
                out.add_model(model.to_owned());
            }
        }
        if let Some(profiles) = value.get("profiles").and_then(serde_json::Value::as_object) {
            for profile in profiles.values() {
                if let Some(model) = profile.get("model").and_then(serde_json::Value::as_str) {
                    out.add_model(model.to_owned());
                }
            }
        }
        if let Some(catalog_path) = value
            .get("model_catalog_json")
            .and_then(serde_json::Value::as_str)
        {
            read_model_catalog(
                &if Path::new(catalog_path).is_absolute() {
                    PathBuf::from(catalog_path)
                } else {
                    path.parent()
                        .unwrap_or_else(|| Path::new("."))
                        .join(catalog_path)
                },
                &mut out,
            );
        }
    }
    read_codex_cache(&home.join("models_cache.json"), &mut out);
    out.configure(out.configured_model.clone());
    out
}

fn read_codex_cache(path: &Path, out: &mut EngineModels) {
    let Some(contents) = read_bounded_text(path, MAX_CODEX_CACHE_BYTES) else {
        return;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&contents) else {
        return;
    };
    let Some(models) = value.get("models").and_then(serde_json::Value::as_array) else {
        return;
    };
    out.sources.push(path.display().to_string());
    for model in models {
        if model.get("visibility").and_then(serde_json::Value::as_str) == Some("list")
            && let Some(slug) = model.get("slug").and_then(serde_json::Value::as_str)
        {
            out.add_model(slug);
        }
    }
}

fn codex_project_is_trusted(user: Option<&serde_json::Value>, workspace: &Path) -> bool {
    user.and_then(|value| value.get("projects"))
        .and_then(serde_json::Value::as_object)
        .is_some_and(|projects| {
            projects.iter().any(|(path, config)| {
                Path::new(path)
                    .canonicalize()
                    .ok()
                    .is_some_and(|root| workspace.starts_with(&root))
                    && config
                        .get("trust_level")
                        .and_then(serde_json::Value::as_str)
                        == Some("trusted")
            })
        })
}

fn claude_models(env: &LocalEnvironment, workspace: &Path) -> EngineModels {
    let mut out = EngineModels::new("claude");
    let config_dir = env
        .var("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| env.home.as_ref().map(|home| home.join(".claude")));
    let mut paths = Vec::new();
    if let Some(config_dir) = config_dir {
        paths.push(config_dir.join("settings.json"));
    }
    paths.push(workspace.join(".claude/settings.json"));
    paths.push(workspace.join(".claude/settings.local.json"));
    paths.push(PathBuf::from("/etc/claude-code/managed-settings.json"));
    let mut denied = BTreeSet::new();
    for path in paths {
        let Some(value) = read_json(&path) else {
            continue;
        };
        out.sources.push(path.display().to_string());
        if let Some(model) = value.get("model").and_then(serde_json::Value::as_str) {
            out.configure(Some(model.to_owned()));
        }
        collect_model_array(value.get("availableModels"), &mut |model| {
            out.add_model(model)
        });
        collect_model_array(value.get("modelPicker"), &mut |model| out.add_model(model));
        collect_model_array(value.get("deniedModels"), &mut |model| {
            denied.insert(model);
        });
    }
    if let Some(model) = env.var("ANTHROPIC_MODEL") {
        out.configure(Some(model.to_owned()));
    } else if out.configured_model.is_none() {
        if let Some(model) = env.var("ANTHROPIC_DEFAULT_MODEL") {
            out.configure(Some(model.to_owned()));
        }
    }
    out.models.retain(|model| !denied.contains(model));
    if out
        .configured_model
        .as_ref()
        .is_some_and(|model| denied.contains(model))
    {
        out.configured_model = None;
    } else {
        out.configure(out.configured_model.clone());
    }
    out
}

fn gemini_models(env: &LocalEnvironment, workspace: &Path) -> EngineModels {
    let mut out = EngineModels::new("gemini");
    let home = env
        .var("GEMINI_CLI_HOME")
        .map(PathBuf::from)
        .or_else(|| env.home.as_ref().map(|home| home.join(".gemini")));
    let mut paths = Vec::new();
    if let Some(home) = home {
        paths.push(home.join("settings.json"));
    }
    paths.push(workspace.join(".gemini/settings.json"));
    for path in paths {
        let Some(value) = read_json(&path) else {
            continue;
        };
        out.sources.push(path.display().to_string());
        let model = value.get("model").and_then(|model| {
            model.as_str().map(str::to_owned).or_else(|| {
                model
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            })
        });
        out.configure(model);
        collect_model_array(value.get("availableModels"), &mut |model| {
            out.add_model(model)
        });
    }
    if let Some(model) = env.var("GEMINI_MODEL") {
        out.configure(Some(model.to_owned()));
    }
    out.configure(out.configured_model.clone());
    out
}

fn aider_models(env: &LocalEnvironment, workspace: &Path) -> EngineModels {
    let mut out = EngineModels::new("aider");
    let mut paths = Vec::new();
    if let Some(home) = env.home.as_ref() {
        paths.push(home.join(".aider.conf.yml"));
    }
    paths.push(workspace.join(".aider.conf.yml"));
    for path in paths {
        let Some(contents) = read_text(&path) else {
            continue;
        };
        out.sources.push(path.display().to_string());
        if let Some(model) = yaml_scalar(&contents, "model") {
            out.configure(Some(model));
        }
    }
    if let Some(model) = env.var("AIDER_MODEL") {
        out.configure(Some(model.to_owned()));
    }
    out.configure(out.configured_model.clone());
    out
}

fn collect_model_array(value: Option<&serde_json::Value>, add: &mut impl FnMut(String)) {
    let Some(items) = value.and_then(serde_json::Value::as_array) else {
        return;
    };
    for item in items {
        if let Some(model) = item.as_str() {
            add(model.to_owned());
        } else if let Some(model) = item
            .get("model")
            .or_else(|| item.get("id"))
            .and_then(serde_json::Value::as_str)
        {
            add(model.to_owned());
        }
    }
}

fn read_model_catalog(path: &Path, out: &mut EngineModels) {
    let Some(value) = read_json(path) else {
        return;
    };
    out.sources.push(path.display().to_string());
    let list = value
        .get("models")
        .unwrap_or(&value)
        .as_array()
        .cloned()
        .unwrap_or_default();
    collect_model_array(Some(&serde_json::Value::Array(list)), &mut |model| {
        out.add_model(model)
    });
}

fn json_model(value: &serde_json::Value, env: &LocalEnvironment) -> Option<String> {
    let model = value.get("model")?;
    let selector = if let Some(model) = model.as_str() {
        model.to_owned()
    } else {
        let provider = model
            .get("providerID")
            .and_then(serde_json::Value::as_str)?;
        let id = model
            .get("model")
            .or_else(|| model.get("modelID"))
            .and_then(serde_json::Value::as_str)?;
        format!("{provider}/{id}")
    };
    let selector = resolve_env(&selector, env)?;
    (!selector.is_empty()).then_some(selector)
}

fn resolve_env(value: &str, env: &LocalEnvironment) -> Option<String> {
    let mut out = String::new();
    let mut rest = value;
    while let Some(start) = rest.find("{env:") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 5..];
        let end = after.find('}')?;
        let name = &after[..end];
        out.push_str(env.var(name)?);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

fn yaml_scalar(contents: &str, key: &str) -> Option<String> {
    contents.lines().find_map(|line| {
        let line = line.trim();
        let (name, value) = line.split_once(':')?;
        (name.trim() == key).then(|| {
            value
                .trim()
                .trim_matches(['"', '\''])
                .split(" #")
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned()
        })
    })
}

fn ancestors(path: &Path) -> Vec<PathBuf> {
    let mut out = path.ancestors().map(Path::to_path_buf).collect::<Vec<_>>();
    out.reverse();
    out
}

fn read_text(path: &Path) -> Option<String> {
    read_bounded_text(path, MAX_CONFIG_BYTES)
}

fn read_bounded_text(path: &Path, limit: u64) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > limit {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let mut contents = String::new();
    file.take(limit).read_to_string(&mut contents).ok()?;
    Some(contents)
}

fn read_json(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&read_text(path)?).ok()
}

fn read_jsonc(path: &Path) -> Option<serde_json::Value> {
    let contents = strip_jsonc(&read_text(path)?);
    serde_json::from_str(&contents).ok()
}

fn read_toml(path: &Path) -> Option<serde_json::Value> {
    let contents = read_text(path)?;
    toml::from_str::<toml::Value>(&contents)
        .ok()
        .and_then(|value| serde_json::to_value(value).ok())
}

/// Strips JSONC comments and trailing commas without touching string contents.
fn strip_jsonc(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;
    while let Some(ch) = chars.next() {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        if ch == '"' {
            in_string = true;
            out.push(ch);
            continue;
        }
        if ch == '/' {
            match chars.peek() {
                Some('/') => {
                    chars.next();
                    while chars.peek().is_some_and(|ch| *ch != '\n') {
                        chars.next();
                    }
                    out.push('\n');
                    continue;
                }
                Some('*') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '*' && chars.peek() == Some(&'/') {
                            chars.next();
                            break;
                        }
                        if next == '\n' {
                            out.push('\n');
                        }
                    }
                    continue;
                }
                _ => {}
            }
        }
        out.push(ch);
    }
    remove_trailing_commas(&out)
}

fn remove_trailing_commas(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;
    while let Some(ch) = chars.next() {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        if ch == '"' {
            in_string = true;
            out.push(ch);
            continue;
        }
        if ch == ',' {
            let mut lookahead = chars.clone();
            while lookahead.peek().is_some_and(|next| next.is_whitespace()) {
                lookahead.next();
            }
            if lookahead
                .peek()
                .is_some_and(|next| matches!(*next, '}' | ']'))
            {
                continue;
            }
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(root: &Path) -> LocalEnvironment {
        let home = root.join("home");
        let data = root.join("data");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&data).unwrap();
        let mut variables = BTreeMap::new();
        variables.insert("HOME".to_owned(), home.display().to_string());
        variables.insert("XDG_DATA_HOME".to_owned(), data.display().to_string());
        variables.insert(
            "XDG_CONFIG_HOME".to_owned(),
            root.join("config").display().to_string(),
        );
        LocalEnvironment {
            home: Some(home),
            cwd: root.to_path_buf(),
            path_dirs: Vec::new(),
            variables,
            credentials: BTreeSet::new(),
            hostname: "laptop".to_owned(),
        }
    }

    fn root(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "sheeps-models-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn opencode_reads_jsonc_models_without_secrets() {
        let root = root("opencode");
        let env = env(&root);
        let dir = root.join("config/opencode");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("opencode.jsonc"),
            r#"{
                // real local config
                "model": "local/CODER#high",
                "providers": {"local": {"models": {"CODER": {}, "hidden": {"disabled": true,}}}},
                "apiKey": "never-store-this",
            }"#,
        )
        .unwrap();
        let models = discover(&env, &root).remove("opencode").unwrap();
        assert_eq!(models.default_model(), Some("local/CODER#high"));
        assert!(models.models.contains(&"local/CODER".to_owned()));
        assert!(!models.models.iter().any(|model| model.contains("hidden")));
        assert!(!format!("{models:?}").contains("never-store-this"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn codex_uses_user_model_and_local_catalog() {
        let root = root("codex");
        let env = env(&root);
        let codex = env.home.as_ref().unwrap().join(".codex");
        fs::create_dir_all(&codex).unwrap();
        fs::write(
            codex.join("config.toml"),
            "model = \"gpt-real\"\nmodel_catalog_json = \"catalog.json\"\n[profiles.review]\nmodel = \"gpt-review\"\n",
        )
        .unwrap();
        fs::write(
            codex.join("catalog.json"),
            r#"{"models":[{"id":"gpt-local"}]}"#,
        )
        .unwrap();
        let models = discover(&env, &root).remove("codex").unwrap();
        assert_eq!(models.default_model(), Some("gpt-real"));
        assert!(models.models.contains(&"gpt-review".to_owned()));
        assert!(models.models.contains(&"gpt-local".to_owned()));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn codex_suggests_tiers_from_visible_cached_models() {
        let root = root("codex-cache");
        let env = env(&root);
        let codex = env.home.as_ref().unwrap().join(".codex");
        fs::create_dir_all(&codex).unwrap();
        fs::write(codex.join("config.toml"), "model = \"gpt-6.2-sol\"").unwrap();
        fs::write(
            codex.join("models_cache.json"),
            format!(
                "{}{}",
                " ".repeat(MAX_CONFIG_BYTES as usize),
                r#"{"models":[
                    {"slug":"gpt-6.2-luna","visibility":"hide"},
                    {"slug":"gpt-6-luna","visibility":"list"},
                    {"slug":"gpt-6.2-astra","visibility":"list"}
                ]}"#,
            ),
        )
        .unwrap();
        let models = discover(&env, &root).remove("codex").unwrap();
        let plan = models.suggested_plan();
        assert_eq!(plan.simple.as_deref(), Some("gpt-6-luna"));
        assert_eq!(plan.medium.as_deref(), Some("gpt-6.2-sol"));
        assert_eq!(plan.complex.as_deref(), Some("gpt-6.2-astra"));
        assert!(!models.models.iter().any(|model| model == "gpt-6.2-luna"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn claude_environment_model_overrides_settings() {
        let root = root("claude");
        let mut env = env(&root);
        let claude = env.home.as_ref().unwrap().join(".claude");
        fs::create_dir_all(&claude).unwrap();
        fs::write(
            claude.join("settings.json"),
            r#"{"model":"sonnet","availableModels":["sonnet","haiku"]}"#,
        )
        .unwrap();
        env.variables
            .insert("ANTHROPIC_MODEL".to_owned(), "claude-real".to_owned());
        let models = discover(&env, &root).remove("claude").unwrap();
        assert_eq!(models.default_model(), Some("claude-real"));
        assert!(models.models.contains(&"haiku".to_owned()));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn claude_denied_model_is_not_offered() {
        let root = root("denied");
        let env = env(&root);
        let claude = env.home.as_ref().unwrap().join(".claude");
        fs::create_dir_all(&claude).unwrap();
        fs::write(
            claude.join("settings.json"),
            r#"{"model":"blocked","availableModels":["blocked","haiku"],"deniedModels":["blocked"]}"#,
        )
        .unwrap();
        let models = discover(&env, &root).remove("claude").unwrap();
        assert_eq!(models.default_model(), None);
        assert!(!models.models.iter().any(|model| model == "blocked"));
        assert!(models.models.contains(&"haiku".to_owned()));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn silent_config_has_no_invented_model() {
        let root = root("silent");
        let env = env(&root);
        let models = discover(&env, &root).remove("opencode").unwrap();
        assert!(models.configured_model.is_none());
        assert!(models.models.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn jsonc_stripper_preserves_comments_inside_strings() {
        let input = r#"{"url":"https://example.test/*x*/", "a": 1,}"#;
        assert_eq!(
            strip_jsonc(input),
            "{\"url\":\"https://example.test/*x*/\", \"a\": 1}"
        );
    }
}
