//! Lock exclusivo do diretório de estado: um coordenador por rebanho.

    use std::{fs, io::{Seek, Write}, path::Path, process};

use fs2::FileExt;

use crate::{
    error::{AppError, ErrorCode},
    state::{set_private_dir, set_private_file},
};

#[derive(Debug)]
pub struct StateLock {
    _file: fs::File,
    path: std::path::PathBuf,
}

impl StateLock {
    pub fn acquire(path: &Path) -> Result<Self, AppError> {
        let Some(parent) = path.parent() else {
            return Err(AppError::new(ErrorCode::InvalidConfig, "lock sem diretório"));
        };
        fs::create_dir_all(parent)?;
        set_private_dir(parent)?;
        let file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .read(true)
            .truncate(false)
            .open(path)?;
        set_private_file(path)?;

        match file.try_lock_exclusive() {
            Ok(()) => {
                let mut locked = file;
                locked.set_len(0)?;
                locked.seek(std::io::SeekFrom::Start(0))?;
                locked
                    .write_all(format!("{}\n", process::id()).as_bytes())?;
                locked.sync_all()?;
                tracing::info!(path=%path.display(), "lock exclusivo adquirido");
                Ok(Self {
                    _file: locked,
                    path: path.to_owned(),
                })
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                Err(AppError::new(
                    ErrorCode::CoordinatorBusy,
                    format!(
                        "outro coordenador já possui o lock (PID {})",
                        stored_pid(path).unwrap_or_else(|| "desconhecido".to_owned())
                    ),
                )
                .with_hint(
                    "confirme o processo com `ps` antes de parar; mutações exigem um único writer",
                ))
            }
            Err(error) => Err(AppError::from(error)),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn stored_pid(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| text.lines().next().map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn segunda_instancia_falha_e_lock_libera_no_drop() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("coordinator.lock");
        let first = StateLock::acquire(&path).unwrap();
        let second = StateLock::acquire(&path);
        assert_eq!(second.unwrap_err().code, ErrorCode::CoordinatorBusy);
        assert_eq!(
            stored_pid(&path).unwrap(),
            process::id().to_string()
        );
        drop(first);
        let again = StateLock::acquire(&path).unwrap();
        assert_eq!(again.path(), path);
    }
}
