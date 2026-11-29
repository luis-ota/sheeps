//! Registry of sheeps: the bots a chat session can pin to a canvas tile.
//!
//! A bot is registered only here, by `sheeps bots add <name>`. Opening a chat
//! never creates one: an unregistered `--bot` runs without a canvas identity.
//! Names are the chat's `--bot` values, matched exactly and unique across active
//! and archived bots. Archiving deletes nothing, and a session that already pinned
//! the identity keeps it.

pub mod cli;
#[cfg(test)]
mod tests;

use std::fmt;

use sheeps_core::ids::BotId;
use sheeps_core::time::Timestamp;
use sheeps_store::model::{BotRecord, NewBot};
use sheeps_store::{Store, StoreError};
use ulid::Ulid;

/// Longest accepted name, in bytes: the bound the chat applies to `--bot`.
pub const MAX_NAME_BYTES: usize = 200;

/// Why a name is refused. Messages are lowercase, like every sheeps message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameError {
    Empty,
    TooLong,
    /// A control, zero-width or bidi format character: the terminal would show
    /// two different names as the same text.
    Invisible,
    Padded,
    /// The name parses as a bot id, so an id reference could mean this bot.
    LooksLikeId,
}

impl fmt::Display for NameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(formatter, "name is empty"),
            Self::TooLong => write!(formatter, "name is longer than {MAX_NAME_BYTES} bytes"),
            Self::Invisible => write!(formatter, "name contains a control or invisible character"),
            Self::Padded => write!(formatter, "name starts or ends with whitespace"),
            Self::LooksLikeId => write!(formatter, "name looks like a bot id"),
        }
    }
}

/// Checks a sheep name. The chat accepts any non-empty name without NUL up to
/// the same bound; this also refuses characters the terminal does not keep
/// (`sanitize::keeps`), padding, and names that parse as a bot id. The last rule
/// keeps `archive` unambiguous: an id reference always means that id.
pub fn validate_name(name: &str) -> Result<(), NameError> {
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(NameError::TooLong);
    }
    if name.chars().any(|ch| !crate::sanitize::keeps(ch)) {
        return Err(NameError::Invisible);
    }
    if name.trim() != name {
        return Err(NameError::Padded);
    }
    if looks_like_id(name) {
        return Err(NameError::LooksLikeId);
    }
    Ok(())
}

/// Whether the text parses as a bot id, in either letter case.
fn looks_like_id(name: &str) -> bool {
    BotId::parse(name).is_ok() || BotId::parse(&name.to_ascii_uppercase()).is_ok()
}

/// A failed bot operation, with the exit code the CLI reports for it.
#[derive(Debug)]
pub enum BotsError {
    InvalidName(NameError),
    /// An active bot already holds the name.
    NameInUse(String),
    /// An archived bot holds the name. Names stay taken after archiving, since
    /// there is no rename or delete yet.
    NameArchived(String),
    NotFound(String),
    Store(StoreError),
}

impl From<StoreError> for BotsError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

/// Result of archiving: the bot was archived now, or it already was.
#[derive(Debug, Clone, PartialEq)]
pub enum ArchiveOutcome {
    Archived(BotRecord),
    AlreadyArchived(BotRecord),
}

/// Registers a new active bot with a fresh id. Refuses a name that an active or
/// an archived bot already holds.
pub fn add(store: &mut Store, name: &str, now: Timestamp) -> Result<BotRecord, BotsError> {
    validate_name(name).map_err(BotsError::InvalidName)?;
    if let Some(existing) = store.bot_by_name(name)? {
        return Err(if existing.archived_at_ms.is_some() {
            BotsError::NameArchived(name.to_owned())
        } else {
            BotsError::NameInUse(name.to_owned())
        });
    }
    let created_at_ms = millis(now)?;
    store
        .create_bot(NewBot {
            bot_id: BotId::from_ulid(Ulid::new()),
            name: name.to_owned(),
            role: None,
            provider: None,
            workspace: None,
            policy_version: None,
            created_at_ms,
        })
        .map_err(BotsError::from)
}

/// Finds a bot by id or by exact name. An id is tried first when the reference
/// parses as one; a reference that is no bot's id is looked up as a name.
pub fn resolve(store: &Store, reference: &str) -> Result<BotRecord, BotsError> {
    if reference.is_empty() {
        return Err(BotsError::NotFound(reference.to_owned()));
    }
    if let Ok(bot_id) = BotId::parse(reference) {
        match store.get_bot(bot_id) {
            Ok(bot) => return Ok(bot),
            Err(StoreError::NotFound(_)) => {}
            Err(error) => return Err(BotsError::Store(error)),
        }
    }
    store
        .bot_by_name(reference)?
        .ok_or_else(|| BotsError::NotFound(reference.to_owned()))
}

/// Archives a bot. Nothing is deleted and no chat session loses its identity.
pub fn archive(
    store: &mut Store,
    reference: &str,
    now: Timestamp,
) -> Result<ArchiveOutcome, BotsError> {
    let bot = resolve(store, reference)?;
    if bot.archived_at_ms.is_some() {
        return Ok(ArchiveOutcome::AlreadyArchived(bot));
    }
    let archived = store.archive_bot(bot.bot_id, millis(now)?)?;
    Ok(ArchiveOutcome::Archived(archived))
}

fn millis(now: Timestamp) -> Result<i64, BotsError> {
    i64::try_from(now.as_millis())
        .map_err(|_| BotsError::Store(StoreError::InvalidValue("timestamp out of range".into())))
}
