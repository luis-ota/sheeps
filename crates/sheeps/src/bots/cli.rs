//! `sheeps bots`: register, list and archive the sheeps a chat can pin to a tile.
//!
//! Like `sheeps integrations`, writes are refused until onboarding has finished,
//! so a registry never exists before the owner has set the workspace up. Listing
//! is always allowed and reads without the writer lock, so it works while a chat
//! or the TUI is open.

use std::time::{SystemTime, UNIX_EPOCH};

use clap::{Args, Subcommand};
use serde_json::{Value, json};
use sheeps_core::config::SheepsConfig;
use sheeps_core::time::Timestamp;
use sheeps_store::model::BotRecord;
use sheeps_store::{ReaderStore, Store, StoreError};

use super::{ArchiveOutcome, BotsError, add, archive};
use crate::service::AppContext;

/// `sheeps bots` arguments.
#[derive(Debug, Args)]
pub struct BotsCommand {
    #[command(subcommand)]
    pub action: BotAction,
}

/// bot subcommands.
#[derive(Debug, Subcommand)]
pub enum BotAction {
    /// registers a sheep: a new active bot with its own id
    Add {
        /// the sheep's name; `sheeps chat --bot` must use exactly this name
        name: String,
        /// print one json object
        #[arg(long)]
        json: bool,
    },
    /// lists bots; archived ones only with --all
    List {
        /// include archived bots
        #[arg(long)]
        all: bool,
        /// print one json object
        #[arg(long)]
        json: bool,
    },
    /// archives a bot by name or id; nothing is deleted and pinned chats keep it
    Archive {
        /// the bot's name or its id
        reference: String,
        /// print one json object
        #[arg(long)]
        json: bool,
    },
}

/// A failed command: exit code and a fixed, secret-free message.
#[derive(Debug)]
pub struct BotsCliError {
    pub code: u8,
    pub message: String,
}

impl BotsCliError {
    fn new(code: u8, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl From<BotsError> for BotsCliError {
    fn from(error: BotsError) -> Self {
        match error {
            BotsError::InvalidName(reason) => Self::new(2, format!("invalid name: {reason}")),
            BotsError::NameInUse(name) => Self::new(
                5,
                format!("{name} is already an active bot; choose another name"),
            ),
            BotsError::NameArchived(name) => Self::new(
                5,
                format!("{name} belongs to an archived bot; archived names stay taken"),
            ),
            BotsError::NotFound(reference) => {
                Self::new(4, format!("no bot named or identified as {reference}"))
            }
            BotsError::Store(error) => Self::new(3, store_message(&error)),
        }
    }
}

/// Runs a `bots` subcommand.
pub fn run(command: BotsCommand) -> Result<(), BotsCliError> {
    let context = AppContext::default();
    match command.action {
        BotAction::List { all, json } => {
            // A store that does not exist yet has no bots. Listing never creates it.
            let bots = match ReaderStore::open(context.state_path.clone()) {
                Ok(reader) => reader.list_all_bots(all).map_err(store_error)?,
                Err(StoreError::NotInitialized(_)) => Vec::new(),
                Err(error) => return Err(store_error(error)),
            };
            if json {
                print_json(json!({
                    "bots": bots.iter().map(bot_json).collect::<Vec<_>>(),
                }));
            } else if bots.is_empty() {
                println!("no bots yet; register one with sheeps bots add <name>");
            } else {
                for bot in &bots {
                    println!(
                        "{:<26} {:<9} {}",
                        bot.bot_id.to_string(),
                        state_label(bot),
                        crate::sanitize::text(&bot.name)
                    );
                }
            }
            Ok(())
        }
        BotAction::Add { name, json } => {
            require_onboarded()?;
            let mut store = open_writer(&context)?;
            let bot = add(&mut store, &name, now())?;
            if json {
                print_json(json!({"result": "added", "bot": bot_json(&bot)}));
            } else {
                println!("added {} {}", crate::sanitize::text(&bot.name), bot.bot_id);
            }
            Ok(())
        }
        BotAction::Archive { reference, json } => {
            require_onboarded()?;
            let mut store = open_writer(&context)?;
            let (result, bot) = match archive(&mut store, &reference, now())? {
                ArchiveOutcome::Archived(bot) => ("archived", bot),
                ArchiveOutcome::AlreadyArchived(bot) => ("already_archived", bot),
            };
            if json {
                print_json(json!({"result": result, "bot": bot_json(&bot)}));
            } else if result == "archived" {
                println!(
                    "archived {} {}",
                    crate::sanitize::text(&bot.name),
                    bot.bot_id
                );
            } else {
                println!(
                    "{} was already archived {}",
                    crate::sanitize::text(&bot.name),
                    bot.bot_id
                );
            }
            Ok(())
        }
    }
}

/// Writes need a finished onboarding: the same rule `sheeps integrations` uses.
fn require_onboarded() -> Result<(), BotsCliError> {
    let path = crate::integrations::store::config_file();
    let config = crate::integrations::store::load(path.as_deref())
        .map_err(|message| BotsCliError::new(3, message))?;
    check_onboarded(&config)
}

fn check_onboarded(config: &SheepsConfig) -> Result<(), BotsCliError> {
    if config
        .setup
        .as_ref()
        .is_some_and(|setup| setup.is_confirmed())
    {
        Ok(())
    } else {
        Err(BotsCliError::new(
            6,
            "onboarding is not finished: run sheeps onboarding first",
        ))
    }
}

/// The writer lock is held by a running sheeps chat (or another writer process);
/// `Store::open` refuses at once instead of waiting.
fn open_writer(context: &AppContext) -> Result<Store, BotsCliError> {
    context.open_store().map_err(store_error)
}

fn store_error(error: StoreError) -> BotsCliError {
    BotsCliError::new(3, store_message(&error))
}

fn store_message(error: &StoreError) -> String {
    match error {
        StoreError::WriterAlreadyRunning { .. } => {
            "the store is busy: a running sheeps chat holds the writer; close it and try again"
                .to_owned()
        }
        other => other.to_string(),
    }
}

fn state_label(bot: &BotRecord) -> &'static str {
    if bot.archived_at_ms.is_some() {
        "archived"
    } else {
        "active"
    }
}

/// The stable json shape of one bot. Names pass through the terminal sanitizer.
fn bot_json(bot: &BotRecord) -> Value {
    json!({
        "id": bot.bot_id.to_string(),
        "name": crate::sanitize::text(&bot.name),
        "state": state_label(bot),
        "created_at_ms": bot.created_at_ms,
        "archived_at_ms": bot.archived_at_ms,
    })
}

fn now() -> Timestamp {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or_default();
    Timestamp::from_millis(millis)
}

fn print_json(value: Value) {
    println!("{value}");
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use sheeps_core::config::SetupConfig;
    use sheeps_core::onboarding::OnboardingState;

    use super::*;

    #[derive(Debug, Parser)]
    struct Harness {
        #[command(subcommand)]
        action: BotAction,
    }

    #[test]
    fn subcommands_parse() {
        for args in [
            vec!["sheeps", "add", "mimosa"],
            vec!["sheeps", "add", "mimosa", "--json"],
            vec!["sheeps", "list"],
            vec!["sheeps", "list", "--all", "--json"],
            vec!["sheeps", "archive", "mimosa"],
            vec!["sheeps", "archive", "01ARZ3NDEKTSV4RRFFQ69G5FAV"],
        ] {
            Harness::try_parse_from(args.clone()).unwrap_or_else(|error| {
                panic!("{args:?} must parse: {error}");
            });
        }
    }

    /// The rendered `sheeps bots --help`, from the localized command tree the
    /// binary uses: every line that starts at column 0 is lowercase.
    #[test]
    fn help_lists_the_three_actions_in_lowercase() {
        let mut root = crate::cli::localized_command();
        let help = root
            .find_subcommand_mut("bots")
            .expect("bots is a subcommand")
            .render_long_help()
            .to_string();
        for word in ["add", "list", "archive"] {
            assert!(help.contains(word), "help misses {word}: {help}");
        }
        for line in help
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with(' '))
        {
            assert!(
                !line.starts_with(char::is_uppercase),
                "uppercase help line: {line}"
            );
        }
    }

    #[test]
    fn writes_need_a_finished_onboarding() {
        let unfinished = SheepsConfig::default();
        let error = check_onboarded(&unfinished).expect_err("no setup means not onboarded");
        assert_eq!(error.code, 6);

        let done = SheepsConfig {
            setup: Some(SetupConfig::new(OnboardingState::Done)),
            ..SheepsConfig::default()
        };
        assert!(check_onboarded(&done).is_ok());
    }

    #[test]
    fn busy_store_says_so() {
        let error = store_error(StoreError::WriterAlreadyRunning {
            path: std::path::PathBuf::from("/tmp/state.sqlite3"),
            owner_pid: Some(7),
        });
        assert_eq!(error.code, 3);
        assert!(
            error.message.starts_with("the store is busy"),
            "{}",
            error.message
        );
    }

    #[test]
    fn json_shape_is_stable_and_the_name_is_sanitized() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = Store::open(directory.path().join("state.sqlite3")).unwrap();
        // The store accepts any name without NUL, so a control character can be
        // stored by a path other than `sheeps bots add`. The json must not carry it.
        let bot = store
            .create_bot(sheeps_store::model::NewBot {
                bot_id: sheeps_core::ids::BotId::from_ulid(ulid::Ulid::new()),
                name: "mi\u{1b}[2Jmosa".to_owned(),
                role: None,
                provider: None,
                workspace: None,
                policy_version: None,
                created_at_ms: 1,
            })
            .unwrap();

        let value = bot_json(&bot);
        let object = value.as_object().expect("one json object");
        assert_eq!(object.len(), 5, "{value}");
        assert_eq!(value["name"], "mi[2Jmosa");
        assert_eq!(value["state"], "active");
        assert_eq!(value["id"], bot.bot_id.to_string());
        assert_eq!(value["created_at_ms"], 1);
        assert!(value["archived_at_ms"].is_null());
        assert!(!value.to_string().contains('\u{1b}'));
    }
}
