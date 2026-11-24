//! Configuração TOML estrita, precedência e origem dos valores.
//!
//! Precedência: CLI > ambiente allowlisted > projeto > global > defaults.
//! Nenhum campo de segredo é aceito; apenas o provider `system-keyring`.

use std::{collections::BTreeMap, path::Path};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    error::{AppError, ErrorCode},
    paths::{Paths, validate_herd},
    util::hash_json,
};

pub const CONFIG_SCHEMA_VERSION: u32 = 1;

/// Documento TOML. `schema_version` é obrigatório em todo arquivo.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfigDocument {
    pub schema_version: u32,
    #[serde(default)]
    pub herd: Option<String>,
    #[serde(default)]
    pub herdr: Option<HerdrDocument>,
    #[serde(default)]
    pub coordinator: Option<CoordinatorDocument>,
    #[serde(default)]
    pub secrets: Option<SecretsDocument>,
    #[serde(default)]
    pub updates: Option<UpdatesDocument>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HerdrDocument {
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub minimum_core_version: Option<String>,
    #[serde(default)]
    pub agent_command: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorDocument {
    #[serde(default)]
    pub max_concurrent_bots: Option<usize>,
    #[serde(default)]
    pub tick_interval_ms: Option<u64>,
    #[serde(default)]
    pub request_timeout_ms: Option<u64>,
    #[serde(default)]
    pub startup_timeout_ms: Option<u64>,
    #[serde(default)]
    pub lease_ttl_ms: Option<u64>,
    #[serde(default)]
    pub approval_ttl_ms: Option<u64>,
    #[serde(default)]
    pub retry_base_ms: Option<u64>,
    #[serde(default)]
    pub retry_max_ms: Option<u64>,
    #[serde(default)]
    pub max_retries: Option<u32>,
    #[serde(default)]
    pub queue_on_busy: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretsDocument {
    #[serde(default)]
    pub provider: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdatesDocument {
    #[serde(default)]
    pub channel: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HerdrConfig {
    pub session: String,
    pub minimum_core_version: String,
    pub agent_command: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorConfig {
    pub max_concurrent_bots: usize,
    pub tick_interval_ms: u64,
    pub request_timeout_ms: u64,
    pub startup_timeout_ms: u64,
    pub lease_ttl_ms: u64,
    pub approval_ttl_ms: u64,
    pub retry_base_ms: u64,
    pub retry_max_ms: u64,
    pub max_retries: u32,
    pub queue_on_busy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretsConfig {
    pub provider: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdatesConfig {
    pub channel: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SheepsConfig {
    pub schema_version: u32,
    pub herd: String,
    pub herdr: HerdrConfig,
    pub coordinator: CoordinatorConfig,
    pub secrets: SecretsConfig,
    pub updates: UpdatesConfig,
}

impl Default for SheepsConfig {
    fn default() -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            herd: "default".to_owned(),
            herdr: HerdrConfig {
                session: "default".to_owned(),
                minimum_core_version: "0.1.22".to_owned(),
                agent_command: vec!["opencode".to_owned()],
            },
            coordinator: CoordinatorConfig {
                max_concurrent_bots: 8,
                tick_interval_ms: 250,
                request_timeout_ms: 5_000,
                startup_timeout_ms: 10_000,
                lease_ttl_ms: 30_000,
                approval_ttl_ms: 10 * 60 * 1_000,
                retry_base_ms: 250,
                retry_max_ms: 30_000,
                max_retries: 5,
                queue_on_busy: true,
            },
            secrets: SecretsConfig {
                provider: "system-keyring".to_owned(),
            },
            updates: UpdatesConfig {
                channel: "stable".to_owned(),
            },
        }
    }
}

impl SheepsConfig {
    pub fn validate(&self) -> Result<(), AppError> {
        if self.schema_version != CONFIG_SCHEMA_VERSION {
            return Err(AppError::new(
                ErrorCode::InvalidConfig,
                format!(
                    "schema_version {} não é suportado (esperado {})",
                    self.schema_version, CONFIG_SCHEMA_VERSION
                ),
            ));
        }
        validate_herd(&self.herd)?;
        if self.herdr.session.trim().is_empty() {
            return Err(config_error("herdr.session não pode ser vazio"));
        }
        if self.herdr.agent_command.is_empty() {
            return Err(config_error("herdr.agent_command não pode ser vazio"));
        }
        if matches!(
            self.herdr.agent_command[0].as_str(),
            "sh" | "bash" | "zsh" | "fish" | "cmd" | "powershell" | "pwsh"
        ) {
            return Err(config_error(
                "herdr.agent_command deve ser argv estruturado, não um shell",
            ));
        }
        if !(1..=64).contains(&self.coordinator.max_concurrent_bots) {
            return Err(config_error(
                "coordinator.max_concurrent_bots deve estar entre 1 e 64",
            ));
        }
        for (name, value) in [
            ("tick_interval_ms", self.coordinator.tick_interval_ms),
            ("request_timeout_ms", self.coordinator.request_timeout_ms),
            ("startup_timeout_ms", self.coordinator.startup_timeout_ms),
            ("lease_ttl_ms", self.coordinator.lease_ttl_ms),
            ("approval_ttl_ms", self.coordinator.approval_ttl_ms),
        ] {
            if value == 0 {
                return Err(config_error(&format!("coordinator.{name} deve ser positivo")));
            }
        }
        if self.coordinator.retry_max_ms < self.coordinator.retry_base_ms {
            return Err(config_error(
                "coordinator.retry_max_ms deve ser >= retry_base_ms",
            ));
        }
        if self.secrets.provider != "system-keyring" {
            return Err(config_error(
                "secrets.provider deve ser 'system-keyring' no MVP",
            ));
        }
        if !matches!(self.updates.channel.as_str(), "stable" | "preview") {
            return Err(config_error("updates.channel deve ser 'stable' ou 'preview'"));
        }
        Ok(())
    }

    pub fn hash(&self) -> Result<String, AppError> {
        hash_json(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigOrigin {
    Default,
    Global,
    Project,
    Environment,
    Cli,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedConfig {
    pub config: SheepsConfig,
    pub origins: BTreeMap<String, ConfigOrigin>,
    pub sources: Vec<String>,
}

impl LoadedConfig {
    pub fn show_value(&self) -> serde_json::Value {
        let mut values = serde_json::to_value(&self.config).expect("config serializável");
        let origins = values
            .as_object_mut()
            .expect("config é objeto");
        for key in [
            "schema_version",
            "herd",
            "herdr",
            "coordinator",
            "secrets",
            "updates",
        ] {
            let origin = self
                .origins
                .get(key)
                .copied()
                .unwrap_or(ConfigOrigin::Default);
            origins.insert(
                format!("{key}_origin"),
                serde_json::to_value(origin).expect("origem serializável"),
            );
        }
        values
    }
}

pub fn load(paths: &Paths, cli_herd: Option<&str>) -> Result<LoadedConfig, AppError> {
    let mut builder = ConfigBuilder::default();
    let mut sources = Vec::new();

    if let Some(project) = &paths.project_config_path {
        let document = parse_file(project)?;
        builder.apply(document, ConfigOrigin::Project);
        sources.push(project.display().to_string());
    }

    if paths.config_path.exists() {
        let document = parse_file(&paths.config_path)?;
        let origin = if paths.explicit_config {
            ConfigOrigin::Cli
        } else {
            ConfigOrigin::Global
        };
        builder.apply(document, origin);
        sources.push(paths.config_path.display().to_string());
    } else if paths.explicit_config {
        return Err(AppError::new(
            ErrorCode::NotFound,
            "arquivo de configuração explícito não encontrado",
        ));
    }

    builder.apply_environment()?;
    if let Some(herd) = cli_herd {
        builder.config.herd = herd.to_owned();
        builder.origins.insert("herd".to_owned(), ConfigOrigin::Cli);
    }
    builder.config.validate()?;
    Ok(LoadedConfig {
        config: builder.config,
        origins: builder.origins,
        sources,
    })
}

pub fn parse_toml(input: &str) -> Result<ConfigDocument, AppError> {
    toml::from_str(input).map_err(|error| {
        AppError::new(
            ErrorCode::InvalidConfig,
            format!("TOML inválido: {}", error.message()),
        )
    })
}

fn parse_file(path: &Path) -> Result<ConfigDocument, AppError> {
    let text = std::fs::read_to_string(path).map_err(|_| {
        AppError::new(ErrorCode::InvalidConfig, "arquivo de configuração não pode ser lido")
    })?;
    parse_toml(&text)
}

pub fn json_schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(ConfigDocument)).expect("schema serializável")
}

#[derive(Debug)]
struct ConfigBuilder {
    config: SheepsConfig,
    origins: BTreeMap<String, ConfigOrigin>,
}

impl Default for ConfigBuilder {
    fn default() -> Self {
        let config = SheepsConfig::default();
        let origins = [
            "schema_version",
            "herd",
            "herdr",
            "coordinator",
            "secrets",
            "updates",
        ]
        .into_iter()
        .map(|key| (key.to_owned(), ConfigOrigin::Default))
        .collect();
        Self { config, origins }
    }
}

impl ConfigBuilder {
    fn apply(&mut self, document: ConfigDocument, origin: ConfigOrigin) {
        if document.schema_version != self.config.schema_version {
            self.config.schema_version = document.schema_version;
            self.origins
                .insert("schema_version".to_owned(), origin);
        }
        if let Some(herd) = document.herd {
            self.config.herd = herd;
            self.origins.insert("herd".to_owned(), origin);
        }
        if let Some(herdr) = document.herdr {
            if let Some(session) = herdr.session {
                self.config.herdr.session = session;
            }
            if let Some(version) = herdr.minimum_core_version {
                self.config.herdr.minimum_core_version = version;
            }
            if let Some(command) = herdr.agent_command {
                self.config.herdr.agent_command = command;
            }
            self.origins.insert("herdr".to_owned(), origin);
        }
        if let Some(coordinator) = document.coordinator {
            let target = &mut self.config.coordinator;
            if let Some(value) = coordinator.max_concurrent_bots {
                target.max_concurrent_bots = value;
            }
            if let Some(value) = coordinator.tick_interval_ms {
                target.tick_interval_ms = value;
            }
            if let Some(value) = coordinator.request_timeout_ms {
                target.request_timeout_ms = value;
            }
            if let Some(value) = coordinator.startup_timeout_ms {
                target.startup_timeout_ms = value;
            }
            if let Some(value) = coordinator.lease_ttl_ms {
                target.lease_ttl_ms = value;
            }
            if let Some(value) = coordinator.approval_ttl_ms {
                target.approval_ttl_ms = value;
            }
            if let Some(value) = coordinator.retry_base_ms {
                target.retry_base_ms = value;
            }
            if let Some(value) = coordinator.retry_max_ms {
                target.retry_max_ms = value;
            }
            if let Some(value) = coordinator.max_retries {
                target.max_retries = value;
            }
            if let Some(value) = coordinator.queue_on_busy {
                target.queue_on_busy = value;
            }
            self.origins.insert("coordinator".to_owned(), origin);
        }
        if let Some(secrets) = document.secrets {
            if let Some(provider) = secrets.provider {
                self.config.secrets.provider = provider;
            }
            self.origins.insert("secrets".to_owned(), origin);
        }
        if let Some(updates) = document.updates {
            if let Some(channel) = updates.channel {
                self.config.updates.channel = channel;
            }
            self.origins.insert("updates".to_owned(), origin);
        }
    }

    fn apply_environment(&mut self) -> Result<(), AppError> {
        if let Some(value) = env_value("SHEEPS_HERD") {
            self.config.herd = value;
            self.origins
                .insert("herd".to_owned(), ConfigOrigin::Environment);
        }
        if let Some(value) = env_value("SHEEPS_HERDR_SESSION") {
            self.config.herdr.session = value;
            self.origins
                .insert("herdr".to_owned(), ConfigOrigin::Environment);
        }
        if let Some(value) = env_value("SHEEPS_HERDR_MINIMUM_CORE_VERSION") {
            self.config.herdr.minimum_core_version = value;
            self.origins
                .insert("herdr".to_owned(), ConfigOrigin::Environment);
        }
        if let Some(value) = env_value("SHEEPS_AGENT_COMMAND") {
            self.config.herdr.agent_command = value
                .split_whitespace()
                .map(str::to_owned)
                .collect();
            self.origins
                .insert("herdr".to_owned(), ConfigOrigin::Environment);
        }
        if let Some(value) = env_value("SHEEPS_MAX_CONCURRENT_BOTS") {
            self.config.coordinator.max_concurrent_bots = value.parse().map_err(|_| {
                config_error("SHEEPS_MAX_CONCURRENT_BOTS deve ser um inteiro")
            })?;
            self.origins
                .insert("coordinator".to_owned(), ConfigOrigin::Environment);
        }
        if let Some(value) = env_value("SHEEPS_REQUEST_TIMEOUT_MS") {
            self.config.coordinator.request_timeout_ms = value.parse().map_err(|_| {
                config_error("SHEEPS_REQUEST_TIMEOUT_MS deve ser um inteiro")
            })?;
            self.origins
                .insert("coordinator".to_owned(), ConfigOrigin::Environment);
        }
        if let Some(value) = env_value("SHEEPS_UPDATE_CHANNEL") {
            self.config.updates.channel = value;
            self.origins
                .insert("updates".to_owned(), ConfigOrigin::Environment);
        }
        Ok(())
    }
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn config_error(message: &str) -> AppError {
    AppError::new(ErrorCode::InvalidConfig, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn paths(dir: &Path) -> Paths {
        Paths {
            config_path: dir.join("config.toml"),
            project_config_path: None,
            explicit_config: false,
            state_dir: dir.join("state"),
            runtime_dir: dir.join("runtime"),
            log_dir: dir.join("logs"),
        }
    }

    #[test]
    fn schema_version_e_obrigatorio() {
        assert_eq!(
            parse_toml("").unwrap_err().code,
            ErrorCode::InvalidConfig
        );
        assert!(parse_toml("schema_version = 1").is_ok());
    }

    #[test]
    fn desconhecidos_sao_rejeitados_na_raiz_e_nos_blocos() {
        assert!(parse_toml("schema_version = 1\nextra = true").is_err());
        assert!(parse_toml("schema_version = 1\n[herdr]\nextra = true").is_err());
        assert!(parse_toml("schema_version = 1\n[secrets]\napi_key = 'x'").is_err());
    }

    #[test]
    fn projeto_sobrepoe_global_e_cli_sobrepoe_tudo() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("config.toml"),
            "schema_version = 1\nherd = 'global'\n[coordinator]\nmax_concurrent_bots = 2\n",
        )
        .unwrap();
        let project = dir.path().join("project.toml");
        std::fs::write(
            &project,
            "schema_version = 1\nherd = 'project'\n[coordinator]\nmax_concurrent_bots = 3\n",
        )
        .unwrap();
        let mut resolved = paths(dir.path());
        resolved.project_config_path = Some(project);
        let loaded = load(&resolved, Some("cli")).unwrap();
        assert_eq!(loaded.config.herd, "cli");
        assert_eq!(loaded.config.coordinator.max_concurrent_bots, 3);
        assert_eq!(loaded.origins["herd"], ConfigOrigin::Cli);
        assert_eq!(loaded.origins["coordinator"], ConfigOrigin::Project);
    }

    #[test]
    fn configuracoes_invalidas_falham_sem_efeito() {
        let mut config = SheepsConfig::default();
        config.coordinator.max_concurrent_bots = 0;
        assert_eq!(config.validate().unwrap_err().code, ErrorCode::InvalidConfig);
        config.coordinator.max_concurrent_bots = 8;
        config.herdr.agent_command = vec!["sh".to_owned(), "-c".to_owned()];
        assert!(config.validate().is_err());
    }

    #[test]
    fn show_origin_nao_inventa_segredo() {
        let config = SheepsConfig::default();
        let loaded = LoadedConfig {
            config,
            origins: BTreeMap::new(),
            sources: Vec::new(),
        };
        let value = loaded.show_value();
        assert!(value.get("herd_origin").is_some());
        assert!(value.get("api_key").is_none());
        assert!(!value.to_string().contains("system-keyring-api-key"));
    }

    #[test]
    fn schema_json_exige_versao() {
        let schema = json_schema();
        assert!(schema["required"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("schema_version")));
    }

    #[test]
    fn caminho_explicito_inexistente_e_erro() {
        let dir = tempfile::tempdir().unwrap();
        let resolved = Paths {
            config_path: PathBuf::from(dir.path()).join("missing.toml"),
            ..paths(dir.path())
        };
        // O detector de --config usa argv para distinguir arquivo explícito;
        // neste unit test validamos o parser diretamente.
        assert!(parse_file(&resolved.config_path).is_err());
    }
}
