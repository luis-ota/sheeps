//! Resolução de caminhos nativos, sem criar nada.
//!
//! Linux: `$XDG_CONFIG_HOME/sheeps`, `$XDG_STATE_HOME/sheeps/<herd>` e
//! `$XDG_RUNTIME_DIR/sheeps/<herd>`. Fallbacks são explícitos e não usam
//! `data_local_dir` como destino final quando XDG está disponível.

use std::path::{Path, PathBuf};

use crate::error::{AppError, ErrorCode};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub config_path: PathBuf,
    pub project_config_path: Option<PathBuf>,
    pub explicit_config: bool,
    pub state_dir: PathBuf,
    pub runtime_dir: PathBuf,
    pub log_dir: PathBuf,
}

impl Paths {
    pub fn resolve(config_override: Option<&Path>, herd: &str) -> Result<Self, AppError> {
        validate_herd(herd)?;
        let config_path = match config_override {
            Some(path) => {
                if path.is_absolute() {
                    path.to_owned()
                } else {
                    std::env::current_dir()
                        .map_err(AppError::from)?
                        .join(path)
                }
            }
            None => global_config_path(),
        };
        let project_config_path = if config_override.is_some() {
            None
        } else {
            discover_project_config()
        };
        let state_dir = state_root().ok_or_else(|| {
            AppError::new(
                ErrorCode::InvalidConfig,
                "diretório de estado não pode ser resolvido nesta plataforma",
            )
        })?.join(herd);
        let runtime_dir = runtime_root()
            .unwrap_or_else(|| state_dir.join("runtime"))
            .join(herd);
        Ok(Self {
            config_path,
            project_config_path,
            explicit_config: config_override.is_some(),
            state_dir,
            runtime_dir,
            log_dir: state_dir.join("logs"),
        })
    }

    pub fn state_path(&self) -> PathBuf {
        self.state_dir.join("state.sqlite3")
    }

    /// Adaptador provisório usado enquanto `sheeps-store` não expõe writer.
    pub fn bridge_state_path(&self) -> PathBuf {
        self.state_dir.join("coordinator-state.json")
    }

    pub fn lock_path(&self) -> PathBuf {
        self.state_dir.join("coordinator.lock")
    }

    pub fn socket_path(&self) -> PathBuf {
        self.runtime_dir.join("coordinator.sock")
    }

    pub fn log_path(&self) -> PathBuf {
        self.log_dir.join("coordinator.log")
    }
}

pub fn validate_herd(herd: &str) -> Result<(), AppError> {
    let valid = !herd.is_empty()
        && herd.len() <= 64
        && herd != "."
        && herd != ".."
        && herd
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !valid {
        return Err(AppError::usage(
            "nome do rebanho inválido; use letras, dígitos, '.', '-' ou '_'",
        ));
    }
    Ok(())
}

pub fn config_dir() -> Option<PathBuf> {
    if cfg!(unix)
        && let Some(path) = std::env::var_os("XDG_CONFIG_HOME")
        && Path::new(&path).is_absolute()
    {
        return Some(PathBuf::from(path).join("sheeps"));
    }
    project_dirs().map(|dirs| dirs.config_dir().to_owned())
}

pub fn global_config_path() -> PathBuf {
    config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("config.toml")
}

/// `$XDG_STATE_HOME` quando absoluto; fora dele, `data_local_dir/state` é o
/// fallback documentado para manter um caminho por usuário sem criar pastas.
pub fn state_root() -> Option<PathBuf> {
    if cfg!(unix)
        && let Some(path) = std::env::var_os("XDG_STATE_HOME")
        && Path::new(&path).is_absolute()
    {
        return Some(PathBuf::from(path).join("sheeps"));
    }
    project_dirs().map(|dirs| dirs.data_local_dir().join("state").join("sheeps"))
}

pub fn runtime_root() -> Option<PathBuf> {
    if cfg!(unix)
        && let Some(path) = std::env::var_os("XDG_RUNTIME_DIR")
        && Path::new(&path).is_absolute()
    {
        return Some(PathBuf::from(path).join("sheeps"));
    }
    None
}

pub fn discover_project_config() -> Option<PathBuf> {
    let mut dir = std::env::current_dir().ok()?;
    loop {
        let candidate = dir.join("sheeps.toml");
        if candidate.is_file() {
            return Some(candidate);
        }
        if !dir.pop() {
            return None;
        }
    }
}

fn project_dirs() -> Option<directories::ProjectDirs> {
    directories::ProjectDirs::from("dev", "sheeps", "sheeps")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn herd_nao_pode_escapar_do_diretorio() {
        assert!(validate_herd("laptop").is_ok());
        assert!(validate_herd("laptop-box_1").is_ok());
        assert!(validate_herd("../outro").is_err());
        assert!(validate_herd("..").is_err());
        assert!(validate_herd("").is_err());
    }

    #[test]
    fn caminho_explicito_e_relativo_ao_cwd() {
        let paths = Paths::resolve(Some(Path::new("config.toml")), "default").unwrap();
        assert!(paths.config_path.is_absolute());
        assert!(paths.project_config_path.is_none());
        assert!(paths.state_dir.ends_with("default"));
        assert!(paths.bridge_state_path().ends_with("coordinator-state.json"));
    }
}
