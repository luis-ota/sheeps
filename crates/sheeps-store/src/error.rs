use thiserror::Error;

/// Erros de persistência do Sheeps.
///
/// A variante pública não carrega payload de comando/evento. Erros SQLite são
/// convertidos por categoria para evitar que mensagens do driver vazem dados.
#[derive(Debug, Error)]
pub enum StoreError {
    #[error("caminho de banco inválido: {0}")]
    InvalidPath(String),

    #[error("writer já está ativo para {path} (PID {owner_pid})", owner_pid = owner_pid.map(|pid| pid.to_string()).unwrap_or_else(|| "desconhecido".to_owned()))]
    WriterAlreadyRunning {
        path: std::path::PathBuf,
        owner_pid: Option<u32>,
    },

    #[error("banco ainda não inicializado: {0}")]
    NotInitialized(std::path::PathBuf),

    #[error("schema {found} é mais novo que o suportado ({supported}); atualize o coordenador")]
    SchemaVersionNewer { found: i64, supported: i64 },

    #[error(
        "schema {found} é mais antigo que o suportado ({supported}); abra com o coordenador para migrar"
    )]
    SchemaVersionOlder { found: i64, supported: i64 },

    #[error("SQLite {found} é mais antigo que o mínimo suportado ({minimum})")]
    UnsupportedSqliteVersion {
        found: String,
        minimum: &'static str,
    },

    #[error("SQLite não conseguiu ativar WAL neste caminho")]
    WalUnavailable,

    #[error("operação exige writer read-write")]
    ReadOnly,

    #[error("SQLite ocupado; tente novamente")]
    Busy,

    #[error("disco cheio ao persistir estado")]
    DiskFull,

    #[error("permissão negada ao acessar o estado")]
    PermissionDenied,

    #[error("banco SQLite corrompido ou inválido")]
    Corrupt,

    #[error("recurso não encontrado: {0}")]
    NotFound(&'static str),

    #[error("conflito de persistência: {0}")]
    Conflict(String),

    #[error("invariante violada: {0}")]
    InvariantViolation(String),

    #[error("chave de idempotência reutilizada com request diferente em {scope}/{key}")]
    IdempotencyConflict { scope: String, key: String },

    #[error("valor inválido: {0}")]
    InvalidValue(String),

    #[error("JSON inválido: {0}")]
    InvalidJson(String),

    #[error("falha de I/O: {0}")]
    Io(String),

    #[error("falha SQLite: {0}")]
    Sqlite(String),

    #[error("migration falhou: {0}")]
    Migration(String),

    #[error("backup falhou: {0}")]
    Backup(String),

    #[error("restore falhou: {0}")]
    Restore(String),
}

impl StoreError {
    pub(crate) fn from_sqlite(error: rusqlite::Error) -> Self {
        use rusqlite::ErrorCode;

        let Some(code) = error.sqlite_error_code() else {
            return Self::Sqlite("erro SQLite sem código".to_owned());
        };

        match code {
            ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => Self::Busy,
            ErrorCode::SystemIoFailure | ErrorCode::DiskFull => Self::DiskFull,
            ErrorCode::PermissionDenied | ErrorCode::ReadOnly => Self::PermissionDenied,
            ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt => Self::Corrupt,
            ErrorCode::ConstraintViolation => {
                Self::InvariantViolation("constraint do schema violada".to_owned())
            }
            _ => Self::Sqlite(format!("código SQLite {code:?}")),
        }
    }

    pub(crate) fn from_io(error: std::io::Error) -> Self {
        match error.kind() {
            std::io::ErrorKind::PermissionDenied => Self::PermissionDenied,
            std::io::ErrorKind::StorageFull => Self::DiskFull,
            std::io::ErrorKind::NotFound => {
                Self::Io("arquivo ou diretório não encontrado".to_owned())
            }
            std::io::ErrorKind::AlreadyExists => Self::Conflict("arquivo já existe".to_owned()),
            _ => Self::Io(error.to_string()),
        }
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::from_sqlite(error)
    }
}

impl From<std::io::Error> for StoreError {
    fn from(error: std::io::Error) -> Self {
        Self::from_io(error)
    }
}
