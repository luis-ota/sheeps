use super::codex::CodexError;
use sheeps_store::StoreError;

#[derive(Debug)]
pub struct AccountCliError {
    pub code: u8,
    pub message: String,
}

impl AccountCliError {
    pub(crate) fn new(code: u8, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for AccountCliError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl From<StoreError> for AccountCliError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::NotFound(_) => Self::new(4, "account resource not found"),
            StoreError::NotInitialized(_) => Self::new(3, "account store is not initialized"),
            StoreError::WriterAlreadyRunning { .. } => {
                Self::new(6, "another coordinator owns this flock")
            }
            StoreError::Conflict(message) => Self::new(6, message),
            StoreError::InvalidValue(message) => Self::new(2, message),
            StoreError::DiskFull => Self::new(3, "account state could not be persisted: disk full"),
            StoreError::PermissionDenied => Self::new(3, "account state permission denied"),
            StoreError::Corrupt => Self::new(3, "account state is corrupt"),
            _ => Self::new(3, "account operation failed"),
        }
    }
}

impl From<CodexError> for AccountCliError {
    fn from(error: CodexError) -> Self {
        Self::new(3, error.to_string())
    }
}
