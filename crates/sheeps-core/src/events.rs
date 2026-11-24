//! Eventos de domínio do Sheeps (placeholder).
//!
//! No alvo, cada run tem uma timeline com criação, provisionamento, status,
//! aprovações, artefatos e conclusão (docs/architecture/target.md §8).

use serde::{Deserialize, Serialize};
use ulid::Ulid;

/// Evento de domínio persistível.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DomainEvent {
    /// Identificador ordenável do evento.
    pub event_id: Ulid,
    /// Tipo do evento.
    pub kind: EventKind,
    /// Payload livre em JSON (placeholder até o schema ficar fechado).
    pub payload: serde_json::Value,
}

/// Tipos de evento do esqueleto.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    RunStateChanged,
    ApprovalRequested,
    Note,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evento_tem_roundtrip_json() {
        let event = DomainEvent {
            event_id: Ulid::new(),
            kind: EventKind::RunStateChanged,
            payload: serde_json::json!({ "from": "queued", "to": "running" }),
        };

        let text = serde_json::to_string(&event).expect("evento serializável");
        let back: DomainEvent = serde_json::from_str(&text).expect("evento desserializável");
        assert_eq!(back, event);
    }
}
