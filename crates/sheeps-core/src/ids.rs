//! Identidades ULID do domínio.
//!
//! A criação de IDs passa por [`crate::ports::IdGenerator`]. Os newtypes
//! continuam parseáveis para persistência e entrada externa, mas não oferecem
//! um gerador público que escape desse contrato.

use std::fmt;

use serde::{Deserialize, Serialize};
use ulid::Ulid;

macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(Ulid);

        impl $name {
            /// Interpreta um ULID canônico (26 caracteres Crockford base32).
            pub fn parse(raw: &str) -> Result<Self, ulid::DecodeError> {
                Ulid::from_string(raw).map(Self)
            }

            /// Reconstrói o ID a partir do valor ULID usado pelo store/adapter.
            pub fn from_ulid(value: Ulid) -> Self {
                Self(value)
            }

            /// Expõe o ULID para integrações que já operam esse tipo.
            pub fn as_ulid(self) -> Ulid {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }

        impl From<Ulid> for $name {
            fn from(value: Ulid) -> Self {
                Self::from_ulid(value)
            }
        }
    };
}

id_type!(
    /// Identidade persistente de um bot.
    BotId
);
id_type!(
    /// Identidade de uma execução de uma tarefa.
    RunId
);
id_type!(
    /// Identidade de uma tentativa de execução.
    AttemptId
);
id_type!(
    /// Identidade de um pedido de aprovação.
    ApprovalId
);
id_type!(
    /// Identidade de um artefato produzido por um run.
    ArtifactId
);
id_type!(
    /// Identidade de uma memória persistente.
    MemoryId
);
id_type!(
    /// Identidade de um gatilho recorrente ou manual.
    ScheduleId
);
id_type!(
    /// Identidade de um fato append-only.
    EventId
);
id_type!(
    /// Correlaciona operações e eventos sem carregar conteúdo sensível.
    CorrelationId
);

#[cfg(test)]
mod tests {
    use super::*;

    macro_rules! roundtrip_test {
        ($name:ident, $ty:ty) => {
            #[test]
            fn $name() {
                let value = <$ty>::from_ulid(Ulid::from_parts(1_700_000_000_000, 42));
                let encoded = serde_json::to_string(&value).expect("ID serializável");
                assert_eq!(encoded, format!("\"{value}\""));
                let decoded: $ty = serde_json::from_str(&encoded).expect("ID desserializável");
                assert_eq!(decoded, value);
                assert_eq!(<$ty>::parse(&value.to_string()).unwrap(), value);
            }
        };
    }

    roundtrip_test!(bot_id_roundtrip, BotId);
    roundtrip_test!(run_id_roundtrip, RunId);
    roundtrip_test!(attempt_id_roundtrip, AttemptId);
    roundtrip_test!(approval_id_roundtrip, ApprovalId);
    roundtrip_test!(artifact_id_roundtrip, ArtifactId);
    roundtrip_test!(memory_id_roundtrip, MemoryId);
    roundtrip_test!(schedule_id_roundtrip, ScheduleId);
    roundtrip_test!(event_id_roundtrip, EventId);
    roundtrip_test!(correlation_id_roundtrip, CorrelationId);

    #[test]
    fn ids_rejeitam_ulid_invalido() {
        for raw in ["", "nao-e-um-ulid", "0000000000000000000000000I"] {
            assert!(BotId::parse(raw).is_err());
            assert!(RunId::parse(raw).is_err());
            assert!(AttemptId::parse(raw).is_err());
            assert!(ApprovalId::parse(raw).is_err());
            assert!(ArtifactId::parse(raw).is_err());
            assert!(MemoryId::parse(raw).is_err());
            assert!(ScheduleId::parse(raw).is_err());
            assert!(EventId::parse(raw).is_err());
            assert!(CorrelationId::parse(raw).is_err());
        }
    }
}
