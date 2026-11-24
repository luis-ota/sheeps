//! DTOs de wire tolerantes a campos novos.
//!
//! Nenhum tipo externo usa `deny_unknown_fields`: o protocolo 0.x pode crescer.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct HelloResult {
    pub(crate) generation: u32,
    pub(crate) version: String,
    pub(crate) core: CoreInfo,
    pub(crate) framed: bool,
    pub(crate) methods: Vec<String>,
    pub(crate) features: Vec<String>,
    #[serde(default)]
    pub(crate) keeps_running_after_logout: Option<bool>,
    #[serde(default)]
    pub(crate) logout_linger_user: Option<String>,
    #[serde(default)]
    pub(crate) login_session: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CoreInfo {
    pub(crate) id: String,
    pub(crate) name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TerminalWire {
    pub(crate) address: String,
    #[serde(default)]
    pub(crate) labels: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) argv: Vec<String>,
    #[serde(default)]
    pub(crate) cwd: String,
    pub(crate) state: String,
    pub(crate) created_ms: u64,
    #[serde(default)]
    pub(crate) screen: String,
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    #[serde(default)]
    pub(crate) status: Option<StatusWire>,
    #[serde(default)]
    pub(crate) records: BTreeMap<String, StatusWire>,
    #[serde(default)]
    pub(crate) reported: bool,
    #[serde(default)]
    pub(crate) turn: u64,
    #[serde(default)]
    pub(crate) parent: Option<String>,
    #[serde(default)]
    pub(crate) name: Option<String>,
    #[serde(default)]
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) reason: Option<String>,
    #[serde(default)]
    pub(crate) exit_code: Option<i32>,
    #[serde(default)]
    pub(crate) signal: Option<i32>,
    #[serde(default)]
    pub(crate) pid: Option<u32>,
    #[serde(default)]
    pub(crate) foreground: Option<ForegroundWire>,
    #[serde(default)]
    pub(crate) keep: bool,
    #[serde(default)]
    pub(crate) finished_ms: Option<u64>,
    #[serde(default)]
    pub(crate) status_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct StatusWire {
    pub(crate) state: String,
    #[serde(default)]
    pub(crate) kind: Option<String>,
    #[serde(default)]
    pub(crate) msg: Option<String>,
    #[serde(default)]
    pub(crate) app: Option<String>,
    #[serde(default)]
    pub(crate) progress: Option<u8>,
    #[serde(default)]
    pub(crate) title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ForegroundWire {
    pub(crate) pid: u32,
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) argv: Vec<String>,
    pub(crate) cwd: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ListResult {
    pub(crate) terminals: Vec<TerminalWire>,
    pub(crate) hidden_finished: u64,
    #[serde(default)]
    pub(crate) machines: Vec<MachineWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct MachineListResult {
    pub(crate) machines: Vec<MachineWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct MachineWire {
    pub(crate) id: String,
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) host: String,
    #[serde(default)]
    pub(crate) version: String,
    #[serde(default)]
    pub(crate) state: String,
    #[serde(default)]
    pub(crate) target: String,
    #[serde(default)]
    pub(crate) session: Option<String>,
    #[serde(default)]
    pub(crate) temporary: bool,
    #[serde(default)]
    pub(crate) via: bool,
    #[serde(default)]
    pub(crate) why: Option<String>,
    #[serde(default)]
    pub(crate) since_ms: Option<u64>,
    #[serde(default)]
    pub(crate) keeps_running_after_logout: Option<bool>,
    #[serde(default)]
    pub(crate) logout_linger_user: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SendResult {
    pub(crate) turn: u64,
    #[serde(default)]
    pub(crate) status: Option<String>,
    #[serde(default)]
    pub(crate) started: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ReadResult {
    pub(crate) text: String,
    pub(crate) complete: bool,
    pub(crate) how: String,
    #[serde(default)]
    pub(crate) why: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct WaitResult {
    pub(crate) terminal: String,
    pub(crate) ended: bool,
    pub(crate) reason: String,
    pub(crate) turn: u64,
    #[serde(default)]
    pub(crate) status: Option<String>,
    #[serde(default)]
    pub(crate) exit_code: Option<i32>,
    #[serde(default)]
    pub(crate) signal: Option<i32>,
    #[serde(default)]
    pub(crate) from: Option<String>,
    #[serde(default)]
    pub(crate) children: Vec<WaitResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct InterruptResult {
    pub(crate) outcome: String,
    pub(crate) key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SubscribeResult {
    pub(crate) seq: u64,
    pub(crate) terminals: Vec<TerminalWire>,
    #[serde(default)]
    pub(crate) channel: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct RpcErrorObject {
    pub(crate) code: i64,
    pub(crate) message: String,
    #[serde(default)]
    pub(crate) data: Option<ErrorData>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ErrorData {
    #[serde(default)]
    pub(crate) kind: Option<String>,
    #[serde(default)]
    pub(crate) hint: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_tolera_campos_ausentes_e_desconhecidos() {
        let value = serde_json::json!({
            "address": "t7",
            "labels": {},
            "argv": ["sh"],
            "cwd": "/tmp",
            "state": "live",
            "created_ms": 1,
            "screen": "exact",
            "cols": 120,
            "rows": 40,
            "future_field": {"anything": true}
        });
        let terminal: TerminalWire = serde_json::from_value(value).unwrap();
        assert_eq!(terminal.address, "t7");
        assert!(!terminal.keep);
        assert_eq!(terminal.turn, 0);
        assert!(terminal.status.is_none());
    }

    #[test]
    fn status_desconhecido_e_preservado() {
        let value = serde_json::json!({"state": "future-state", "future": 1});
        let status: StatusWire = serde_json::from_value(value).unwrap();
        assert_eq!(status.state, "future-state");
    }
}
