//! Port de persistência e adaptador provisório atômico.
//!
//! O store real está sendo implementado em paralelo. Este adaptador mantém o
//! coordenador funcional e testável sem escrever SQLite fora de `sheeps-store`.
//! A substituição por um writer transacional está documentada em
//! `INTEGRATION.md`.

use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

use crate::{
    error::{AppError, ErrorCode},
    model::{StateSnapshot, new_id},
    util::now_ms,
};

pub const STATE_SCHEMA_VERSION: u32 = 1;
const MAX_STATE_BYTES: u64 = 64 * 1024 * 1024;

pub trait StateStore: Send + Sync {
    fn load(&self) -> Result<StateSnapshot, AppError>;
    fn initialize(&self, herd: &str) -> Result<StateSnapshot, AppError>;
    fn save(&self, state: &StateSnapshot) -> Result<(), AppError>;
    fn path(&self) -> &Path;
}

/// Snapshot JSON com write-temp + fsync + rename. Não é o store SQLite final.
#[derive(Debug, Clone)]
pub struct FileStateStore {
    path: PathBuf,
}

impl FileStateStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
}

impl StateStore for FileStateStore {
    fn load(&self) -> Result<StateSnapshot, AppError> {
        let metadata = fs::metadata(&self.path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                AppError::new(ErrorCode::NotInitialized, "rebanho ainda não foi inicializado")
                    .with_hint("execute `sheep init`")
            } else {
                AppError::from(error)
            }
        })?;
        if metadata.len() > MAX_STATE_BYTES {
            return Err(AppError::new(
                ErrorCode::Internal,
                "snapshot de estado excede o limite suportado",
            ));
        }
        verify_private_file(&self.path, &metadata)?;
        let mut text = String::new();
        File::open(&self.path)?.read_to_string(&mut text)?;
        let state: StateSnapshot = serde_json::from_str(&text).map_err(|_| {
            AppError::new(ErrorCode::Internal, "snapshot de estado está corrompido")
                .with_hint("restaure um backup antes de continuar")
        })?;
        if state.schema_version != STATE_SCHEMA_VERSION {
            return Err(AppError::new(
                ErrorCode::ProtocolIncompatible,
                "versão do snapshot de estado não é suportada",
            ));
        }
        Ok(state)
    }

    fn initialize(&self, herd: &str) -> Result<StateSnapshot, AppError> {
        let parent = self.path.parent().ok_or_else(|| {
            AppError::new(ErrorCode::InvalidConfig, "snapshot de estado sem diretório")
        })?;
        fs::create_dir_all(parent)?;
        set_private_dir(parent)?;
        if self.path.exists() {
            return self.load();
        }
        let state = StateSnapshot::new(herd, now_ms());
        self.save(&state)?;
        Ok(state)
    }

    fn save(&self, state: &StateSnapshot) -> Result<(), AppError> {
        if state.schema_version != STATE_SCHEMA_VERSION {
            return Err(AppError::new(
                ErrorCode::ProtocolIncompatible,
                "versão do snapshot de estado não é suportada",
            ));
        }
        let parent = self.path.parent().ok_or_else(|| {
            AppError::new(ErrorCode::InvalidConfig, "snapshot de estado sem diretório")
        })?;
        if !parent.is_dir() {
            return Err(AppError::new(
                ErrorCode::NotInitialized,
                "diretório de estado não existe",
            ));
        }
        let bytes = serde_json::to_vec_pretty(state).map_err(|_| {
            AppError::new(ErrorCode::Internal, "snapshot de estado não pode ser serializado")
        })?;
        let temp = parent.join(format!(".{}.tmp", new_id()));
        let write_result = (|| -> Result<(), AppError> {
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temp)?;
            set_private_file(&temp)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, &self.path)?;
            #[cfg(unix)]
            File::open(parent)?.sync_all()?;
            Ok(())
        })();
        if write_result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        write_result
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

/// Store em memória para unit tests do actor. O Mutex existe só porque a trait
/// é `Sync`; o coordenador continua sendo o único writer lógico.
#[derive(Debug, Default)]
pub struct MemoryStateStore {
    state: Mutex<Option<StateSnapshot>>,
}

impl MemoryStateStore {
    pub fn new(state: StateSnapshot) -> Self {
        Self {
            state: Mutex::new(Some(state)),
        }
    }

    fn guard(&self) -> MutexGuard<'_, Option<StateSnapshot>> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl StateStore for MemoryStateStore {
    fn load(&self) -> Result<StateSnapshot, AppError> {
        self.guard()
            .clone()
            .ok_or_else(|| AppError::new(ErrorCode::NotInitialized, "store em memória vazio"))
    }

    fn initialize(&self, herd: &str) -> Result<StateSnapshot, AppError> {
        let mut guard = self.guard();
        if guard.is_none() {
            *guard = Some(StateSnapshot::new(herd, now_ms()));
        }
        guard.clone().ok_or_else(|| {
            AppError::new(ErrorCode::Internal, "falha ao inicializar store em memória")
        })
    }

    fn save(&self, state: &StateSnapshot) -> Result<(), AppError> {
        *self.guard() = Some(state.clone());
        Ok(())
    }

    fn path(&self) -> &Path {
        Path::new("memory://state")
    }
}

#[cfg(unix)]
pub fn verify_private_file(_path: &Path, metadata: &fs::Metadata) -> Result<(), AppError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let mode = metadata.permissions().mode();
    let current_uid = crate::util::current_uid();
    if mode & 0o077 != 0 || current_uid.is_some_and(|uid| metadata.uid() != uid) {
        return Err(AppError::new(
            ErrorCode::PermissionDenied,
            "arquivo de estado precisa ser privado e pertencer ao usuário atual",
        )
        .with_hint("revise as permissões do diretório de estado"));
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn verify_private_file(_path: &Path, _metadata: &fs::Metadata) -> Result<(), AppError> {
    Ok(())
}

#[cfg(unix)]
pub fn set_private_file(path: &Path) -> Result<(), AppError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(not(unix))]
pub fn set_private_file(_path: &Path) -> Result<(), AppError> {
    Ok(())
}

#[cfg(unix)]
pub fn set_private_dir(path: &Path) -> Result<(), AppError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

#[cfg(not(unix))]
pub fn set_private_dir(_path: &Path) -> Result<(), AppError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_salva_e_reabre_sem_criar_no_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let store = FileStateStore::new(&path);
        assert!(store.load().is_err());
        assert!(!path.exists());
        let state = store.initialize("default").unwrap();
        assert_eq!(store.load().unwrap(), state);
        assert!(path.exists());
    }

    #[test]
    fn save_substitui_atomicamente() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let store = FileStateStore::new(&path);
        let mut state = store.initialize("default").unwrap();
        state.herd = "alterado".to_owned();
        store.save(&state).unwrap();
        assert_eq!(store.load().unwrap().herd, "alterado");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    #[cfg(unix)]
    fn arquivo_e_diretorio_sao_privados() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let store = FileStateStore::new(&path);
        store.initialize("default").unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777, 0o700);
    }

    #[test]
    fn memoria_mantem_estado() {
        let store = MemoryStateStore::default();
        let state = store.initialize("h").unwrap();
        store.save(&state).unwrap();
        assert_eq!(store.load().unwrap().herd, "h");
    }
}
