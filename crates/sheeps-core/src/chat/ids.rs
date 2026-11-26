//! Chat identities, always carrying a type prefix and a canonical ULID.
//!
//! The prefix exists so an id is never confused with another one in logs,
//! exports and audit trails (`sess_`, `msg_`, `turn_`, `qi_`, `appr_`, `grt_`).

use std::fmt;

use serde::{Deserialize, Serialize};
use ulid::Ulid;

/// Chat id parsing error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatIdError {
    /// The type prefix does not match.
    Prefix,
    /// The suffix is not a canonical ULID.
    Format,
}

impl fmt::Display for ChatIdError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Prefix => "invalid id prefix",
            Self::Format => "invalid ULID",
        })
    }
}

impl std::error::Error for ChatIdError {}

macro_rules! chat_id {
    ($(#[$meta:meta])* $name:ident, $prefix:literal) => {
        $(#[$meta])*
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(Ulid);

        impl $name {
            /// Textual prefix of the type.
            pub const PREFIX: &'static str = $prefix;

            /// Parses a canonical `prefix_ULID` id.
            pub fn parse(raw: &str) -> Result<Self, ChatIdError> {
                let tail = raw
                    .strip_prefix(concat!($prefix, "_"))
                    .ok_or(ChatIdError::Prefix)?;
                let ulid = Ulid::from_string(tail).map_err(|_| ChatIdError::Format)?;
                if ulid.to_string() != tail {
                    return Err(ChatIdError::Format);
                }
                Ok(Self(ulid))
            }

            /// Rebuilds from a ULID already validated by the store.
            pub fn from_ulid(value: Ulid) -> Self {
                Self(value)
            }

            /// Exposes the ULID for persistence and integrations.
            pub fn as_ulid(self) -> Ulid {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "{}_{}", $prefix, self.0)
            }
        }

        impl From<Ulid> for $name {
            fn from(value: Ulid) -> Self {
                Self::from_ulid(value)
            }
        }
    };
}

chat_id!(
    /// Conversation between a human and a sheep.
    SessionId,
    "sess"
);
chat_id!(
    /// Durable timeline message.
    MessageId,
    "msg"
);
chat_id!(
    /// Typed part of a message.
    PartId,
    "part"
);
chat_id!(
    /// Turn: one delivery and everything the sheep did in response.
    TurnId,
    "turn"
);
chat_id!(
    /// Durable delivery queue item.
    QueueItemId,
    "qi"
);
chat_id!(
    /// Chat approval gate.
    ChatApprovalId,
    "appr"
);
chat_id!(
    /// Grant issued by a human decision.
    GrantId,
    "grt"
);
chat_id!(
    /// UI replay event.
    ChatEventId,
    "evt"
);
chat_id!(
    /// Audit trail record.
    AuditId,
    "aud"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_carry_prefix_and_roundtrip() {
        let ulid = Ulid::from_parts(1_700_000_000_000, 7);
        let cases = [
            SessionId::from_ulid(ulid).to_string(),
            MessageId::from_ulid(ulid).to_string(),
            PartId::from_ulid(ulid).to_string(),
            TurnId::from_ulid(ulid).to_string(),
            QueueItemId::from_ulid(ulid).to_string(),
            ChatApprovalId::from_ulid(ulid).to_string(),
            GrantId::from_ulid(ulid).to_string(),
            ChatEventId::from_ulid(ulid).to_string(),
            AuditId::from_ulid(ulid).to_string(),
        ];
        for raw in cases {
            assert!(raw.contains('_'));
        }
        assert!(SessionId::parse(&SessionId::from_ulid(ulid).to_string()).is_ok());
        assert_eq!(
            SessionId::parse(&MessageId::from_ulid(ulid).to_string()),
            Err(ChatIdError::Prefix)
        );
        assert_eq!(
            SessionId::parse("sess_not-an-ulid"),
            Err(ChatIdError::Format)
        );
        assert_eq!(SessionId::parse("sess_"), Err(ChatIdError::Format));
    }
}
