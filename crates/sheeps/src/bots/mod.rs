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
use unicode_normalization::UnicodeNormalization;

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
    /// A whitespace character other than the ASCII space, such as a line or
    /// paragraph separator or a no-break space.
    Whitespace,
    Padded,
    /// The name parses as a bot id, so an id reference could mean this bot.
    LooksLikeId,
    /// A character that is neither a letter of Latin, Greek or Cyrillic nor one
    /// of the common characters: digits, space, `-`, `_` and `.`.
    UnsupportedScript,
    /// Letters from two of Latin, Greek and Cyrillic in one name, such as a
    /// Cyrillic `а` inside a Latin word: the homoglyph case.
    MixedScripts,
    /// Not in Unicode NFC: a decomposed accent such as `e` + U+0301.
    NotNfc,
    /// Changes under NFKC: fullwidth, ordinal, long s, digraph, math letters.
    NotNfkc,
    /// A combining mark that does not follow a letter (start, digit, space, dot).
    MisplacedMark,
    /// More than two combining marks on one letter.
    StackedMarks,
    /// An overlay mark (U+0334 to U+0338), which draws a stroke over a letter to
    /// imitate another one, such as `o` with a solidus that reads as `ø`.
    OverlayMark,
}

impl fmt::Display for NameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(formatter, "name is empty"),
            Self::TooLong => write!(formatter, "name is longer than {MAX_NAME_BYTES} bytes"),
            Self::Invisible => write!(formatter, "name contains a control or invisible character"),
            Self::Whitespace => write!(
                formatter,
                "name contains a whitespace character other than the space"
            ),
            Self::Padded => write!(formatter, "name starts or ends with whitespace"),
            Self::LooksLikeId => write!(formatter, "name looks like a bot id"),
            Self::UnsupportedScript => write!(
                formatter,
                "name uses a character outside latin, greek and cyrillic letters, digits, space, '-', '_' and '.'"
            ),
            Self::MixedScripts => write!(
                formatter,
                "name mixes latin, greek and cyrillic letters in one word"
            ),
            Self::NotNfc => write!(
                formatter,
                "name is not in unicode nfc form; use precomposed letters, not a letter plus accent"
            ),
            Self::NotNfkc => write!(
                formatter,
                "name changes under nfkc (fullwidth, ordinal, math or compatibility letters)"
            ),
            Self::MisplacedMark => write!(formatter, "combining mark does not follow a letter"),
            Self::StackedMarks => write!(formatter, "more than two combining marks on one letter"),
            Self::OverlayMark => write!(
                formatter,
                "name uses an overlay combining mark, which can imitate another letter"
            ),
        }
    }
}

/// Checks a sheep name. The chat accepts any non-empty name without NUL up to
/// the same bound; this also refuses characters the terminal does not keep
/// (`sanitize::keeps`), whitespace other than the space, padding, names that
/// parse as a bot id, and names that mix scripts or use one outside the set.
/// The id rule keeps `archive` unambiguous: an id reference always means that id.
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
    if name.chars().any(|ch| ch.is_whitespace() && ch != ' ') {
        return Err(NameError::Whitespace);
    }
    if name.trim() != name {
        return Err(NameError::Padded);
    }
    if looks_like_id(name) {
        return Err(NameError::LooksLikeId);
    }
    // Compare with the normalized text: a name that changes is not the name typed.
    if !name.chars().nfc().eq(name.chars()) {
        return Err(NameError::NotNfc);
    }
    if !name.chars().nfkc().eq(name.chars()) {
        return Err(NameError::NotNfkc);
    }
    check_scripts(name)
}

/// The scripts a sheep name may use. Anything else is refused as unsupported,
/// so no name mixes a lookalike from another script into a familiar word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Script {
    Latin,
    Greek,
    Cyrillic,
}

/// Script of a letter, for the three scripts a name may use. `None` for every
/// other character, which the caller decides about.
fn script_of(ch: char) -> Option<Script> {
    match u32::from(ch) {
        // ASCII and Latin-1 letters, Latin Extended-A to D and Additional,
        // fullwidth Latin letters.
        0x41..=0x5A
        | 0x61..=0x7A
        | 0xAA
        | 0xBA
        | 0xC0..=0xD6
        | 0xD8..=0xF6
        | 0xF8..=0x24F
        | 0x1E00..=0x1EFF
        | 0x2C60..=0x2C7F
        | 0xA720..=0xA7FF
        | 0xFF21..=0xFF3A
        | 0xFF41..=0xFF5A => Some(Script::Latin),
        // Greek and Coptic without the Greek question mark (U+037E) and the
        // ano teleia (U+0387), which are common punctuation; Greek Extended.
        0x370..=0x37D | 0x37F..=0x386 | 0x388..=0x3FF | 0x1F00..=0x1FFF => Some(Script::Greek),
        // Cyrillic, Cyrillic Supplement, Extended-A/B and Extended-C.
        0x400..=0x52F | 0x1C80..=0x1C8F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F => {
            Some(Script::Cyrillic)
        }
        _ => None,
    }
}

/// Characters every name may use whatever its script.
fn is_common(ch: char) -> bool {
    ch.is_ascii_digit() || matches!(ch, ' ' | '-' | '_' | '.')
}

/// Most combining marks that may stack on one letter.
const MAX_MARKS_PER_LETTER: usize = 2;

/// Combining marks, which attach to the letter before them. U+034F (combining
/// grapheme joiner) is excluded: it joins letters without being visible.
fn is_mark(ch: char) -> bool {
    matches!(u32::from(ch), 0x300..=0x34E | 0x350..=0x36F | 0x483..=0x489)
}

/// Overlay marks draw a stroke across the letter.
fn is_overlay(ch: char) -> bool {
    matches!(u32::from(ch), 0x334..=0x338)
}

/// Requires one script among Latin, Greek and Cyrillic, plus common characters.
/// A combining mark must follow a letter or another mark of that letter, and at
/// most `MAX_MARKS_PER_LETTER` may stack on it.
fn check_scripts(name: &str) -> Result<(), NameError> {
    let mut script: Option<Script> = None;
    // Marks on the last letter; `None` when the previous character is not a letter.
    let mut marks: Option<usize> = None;
    for ch in name.chars() {
        if is_mark(ch) {
            if is_overlay(ch) {
                return Err(NameError::OverlayMark);
            }
            marks = match marks {
                None => return Err(NameError::MisplacedMark),
                Some(count) if count >= MAX_MARKS_PER_LETTER => {
                    return Err(NameError::StackedMarks);
                }
                Some(count) => Some(count + 1),
            };
            continue;
        }
        if is_common(ch) {
            marks = None;
            continue;
        }
        let Some(found) = script_of(ch) else {
            return Err(NameError::UnsupportedScript);
        };
        match script {
            None => script = Some(found),
            Some(first) if first != found => return Err(NameError::MixedScripts),
            Some(_) => {}
        }
        marks = Some(0);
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
