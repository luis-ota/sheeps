//! Domain ULID identities.
//!
//! ID creation goes through [`crate::ports::IdGenerator`]. The newtypes
//! remain parseable for persistence and external input, but do not offer
//! a public generator that escapes this contract.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ulid::Ulid;

macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(
            Debug,
            Clone,
            Copy,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            Serialize,
            Deserialize,
            JsonSchema,
        )]
        #[serde(transparent)]
        #[schemars(with = "String")]
        pub struct $name(Ulid);

        impl $name {
            /// Parses a canonical ULID (26 Crockford base32 characters).
            pub fn parse(raw: &str) -> Result<Self, ulid::DecodeError> {
                Ulid::from_string(raw).map(Self)
            }

            /// Rebuilds the ID from the ULID value used by the store/adapter.
            pub fn from_ulid(value: Ulid) -> Self {
                Self(value)
            }

            /// Exposes the ULID for integrations that already operate on this type.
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
    /// Persistent identity of a bot.
    BotId
);
id_type!(
    /// Identity of one execution of a task.
    RunId
);
id_type!(
    /// Identity of one execution attempt.
    AttemptId
);
id_type!(
    /// Identity of an approval request.
    ApprovalId
);
id_type!(
    /// Identity of an artifact produced by a run.
    ArtifactId
);
id_type!(
    /// Identity of a persistent memory.
    MemoryId
);
id_type!(
    /// Identity of a recurring or manual trigger.
    ScheduleId
);
id_type!(
    /// Identity of an append-only fact.
    EventId
);
id_type!(
    /// Correlates operations and events without carrying sensitive content.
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
                let encoded = serde_json::to_string(&value).expect("ID is serializable");
                assert_eq!(encoded, format!("\"{value}\""));
                let decoded: $ty = serde_json::from_str(&encoded).expect("ID is deserializable");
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
    fn ids_reject_invalid_ulid() {
        for raw in ["", "not-a-ulid", "0000000000000000000000000I"] {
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
