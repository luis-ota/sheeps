//! Protocolo IPC local versionado, newline JSON, sem TCP.

use serde::{Deserialize, Serialize};

use crate::{
    error::{AppError, ErrorCode},
    model::{FenceProfile, RunStatus},
    util::hash_json,
};

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestCommand {
    Health,
    ListSheep {
        #[serde(default)]
        state: Option<RunStatus>,
        #[serde(default)]
        machine: Option<String>,
    },
    ReadSheep {
        sheep: String,
        #[serde(default)]
        run: Option<String>,
    },
    ReadResult {
        sheep: String,
        #[serde(default)]
        run: Option<String>,
        #[serde(default)]
        artifact: Option<String>,
    },
    NewBot(NewBotPayload),
    SendTask(SendTaskPayload),
    Archive {
        sheep: String,
        yes: bool,
    },
    Accept {
        run: String,
        #[serde(default)]
        note: Option<String>,
    },
    Logs {
        sheep: String,
        #[serde(default)]
        run: Option<String>,
        #[serde(default)]
        since_ms: Option<u64>,
    },
    Stop {
        sheep: String,
        #[serde(default)]
        run: Option<String>,
        yes: bool,
    },
    ListEvents {
        #[serde(default)]
        after: Option<String>,
        #[serde(default)]
        limit: Option<usize>,
    },
    Handoff(HandoffPayload),
    ListApprovals {
        #[serde(default)]
        all: bool,
        #[serde(default)]
        expired: bool,
    },
    Approve {
        gate_id: String,
        scope: ApprovalScopeArg,
    },
    Deny {
        gate_id: String,
        reason: String,
    },
    ShowFence {
        sheep: String,
    },
    SetFence {
        sheep: String,
        profile: FenceProfile,
        yes: bool,
    },
    ListGrants {
        #[serde(default)]
        sheep: Option<String>,
    },
    RevokeGrant {
        id: String,
        yes: bool,
    },
    ListTemplates,
    ShowTemplate {
        name: String,
    },
    AddTemplate {
        source: String,
        #[serde(default)]
        version: Option<String>,
    },
    AddMachine {
        name: String,
        host: String,
        #[serde(default)]
        user: Option<String>,
        #[serde(default)]
        port: u16,
        #[serde(default)]
        identity_file: Option<String>,
    },
    AddPasture {
        path: String,
        #[serde(default)]
        name: Option<String>,
    },
    ListRoutines,
    RoutineRuns {
        routine: String,
    },
    AddRoutine(AddRoutinePayload),
    Bell {
        #[serde(default)]
        enabled: Option<bool>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewBotPayload {
    pub name: String,
    pub template: String,
    pub pasture: String,
    #[serde(default)]
    pub machine: Option<String>,
    #[serde(default)]
    pub task: Option<String>,
    #[serde(default)]
    pub fence: Option<FenceProfile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendTaskPayload {
    pub sheep: String,
    pub task: String,
    #[serde(default)]
    pub wait: bool,
    #[serde(default)]
    pub run: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffPayload {
    pub sheep: String,
    pub to: String,
    pub with: String,
    #[serde(default)]
    pub task: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddRoutinePayload {
    pub name: String,
    pub from: String,
    pub cron: String,
    #[serde(default = "default_timezone")]
    pub timezone: String,
    #[serde(default)]
    pub task: Option<String>,
    #[serde(default)]
    pub pasture: Option<String>,
    #[serde(default)]
    pub machine: Option<String>,
}

fn default_timezone() -> String {
    "UTC".to_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalScopeArg {
    Once,
    Run,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub v: u32,
    pub request_id: String,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    pub command: RequestCommand,
}

impl Request {
    pub fn new(command: RequestCommand, idempotency_key: Option<String>) -> Self {
        Self {
            v: PROTOCOL_VERSION,
            request_id: crate::model::new_id(),
            idempotency_key,
            command,
        }
    }

    pub fn is_mutation(&self) -> bool {
        matches!(
            self.command,
            RequestCommand::NewBot(_)
                | RequestCommand::SendTask(_)
                | RequestCommand::Archive { .. }
                | RequestCommand::Accept { .. }
                | RequestCommand::Stop { .. }
                | RequestCommand::Handoff(_)
                | RequestCommand::Approve { .. }
                | RequestCommand::Deny { .. }
                | RequestCommand::SetFence { .. }
                | RequestCommand::RevokeGrant { .. }
                | RequestCommand::AddTemplate { .. }
                | RequestCommand::AddMachine { .. }
                | RequestCommand::AddPasture { .. }
                | RequestCommand::AddRoutine(_)
                | RequestCommand::Bell { enabled: Some(_) }
        )
    }

    pub fn hash(&self) -> Result<String, AppError> {
        hash_json(&self.command)
    }

    pub fn validate(&self) -> Result<(), AppError> {
        if self.v != PROTOCOL_VERSION {
            return Err(AppError::new(
                ErrorCode::ProtocolIncompatible,
                "versão do protocolo IPC não é suportada",
            ));
        }
        if self.request_id.trim().is_empty() {
            return Err(AppError::usage("request_id é obrigatório"));
        }
        if self.is_mutation() && self.idempotency_key.is_none() {
            return Err(AppError::usage(
                "mutação IPC exige idempotency_key",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub v: u32,
    pub request_id: String,
    #[serde(default)]
    pub data: Option<serde_json::Value>,
    #[serde(default)]
    pub error: Option<AppError>,
}

impl Response {
    pub fn ok(request_id: String, data: serde_json::Value) -> Self {
        Self {
            v: PROTOCOL_VERSION,
            request_id,
            data: Some(data),
            error: None,
        }
    }

    pub fn error(request_id: String, error: AppError) -> Self {
        Self {
            v: PROTOCOL_VERSION,
            request_id,
            data: None,
            error: Some(error),
        }
    }

    pub fn into_result(self) -> Result<serde_json::Value, AppError> {
        if self.v != PROTOCOL_VERSION {
            return Err(AppError::new(
                ErrorCode::ProtocolIncompatible,
                "versão do protocolo IPC não é suportada",
            ));
        }
        match (self.data, self.error) {
            (Some(data), None) => Ok(data),
            (None, Some(error)) => Err(error),
            _ => Err(AppError::new(
                ErrorCode::Internal,
                "resposta IPC inválida",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_faz_roundtrip() {
        let request = Request::new(
            RequestCommand::SendTask(SendTaskPayload {
                sheep: "review".to_owned(),
                task: "revisar".to_owned(),
                wait: false,
                run: None,
            }),
            Some("key".to_owned()),
        );
        let line = serde_json::to_string(&request).unwrap();
        let back: Request = serde_json::from_str(&line).unwrap();
        assert_eq!(back, request);
        assert!(back.is_mutation());
    }

    #[test]
    fn mutacao_sem_chave_e_rejeitada() {
        let request = Request::new(
            RequestCommand::Archive {
                sheep: "review".to_owned(),
                yes: true,
            },
            None,
        );
        assert_eq!(request.validate().unwrap_err().code, ErrorCode::Usage);
    }

    #[test]
    fn leitura_nao_exige_chave() {
        let request = Request::new(RequestCommand::Health, None);
        assert!(request.validate().is_ok());
    }

    #[test]
    fn resposta_nao_pode_ter_data_e_erro() {
        let response = Response {
            v: PROTOCOL_VERSION,
            request_id: "r".to_owned(),
            data: Some(serde_json::json!({})),
            error: Some(AppError::internal()),
        };
        assert!(response.into_result().is_err());
    }
}
