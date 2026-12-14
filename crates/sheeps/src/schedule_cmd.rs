//! Routine schedule CLI (`sheeps schedule`).

use std::io::IsTerminal;

use clap::{Args, Subcommand};
use serde_json::json;
use sheeps_core::ids::BotId;
use sheeps_core::scheduler::{CronExpression, IanaTimezone};
use sheeps_core::time::Timestamp;
use sheeps_store::{
    MarkScheduleFired, MissedPolicy, NewSchedule, ScheduleRecord, ScheduleState, SetScheduleState,
};

use crate::service::AppContext;

#[derive(Debug, Args)]
#[command(about = "create, list, pause, resume, and run recurring bot schedules")]
pub struct ScheduleCommand {
    #[command(subcommand)]
    pub action: ScheduleAction,
}

#[derive(Debug, Subcommand)]
pub enum ScheduleAction {
    /// list schedules
    List {
        /// filter by bot ULID
        #[arg(long)]
        bot: Option<String>,
        /// max rows to return
        #[arg(long, default_value_t = 50)]
        limit: u32,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// create a new cron schedule for a bot
    Create {
        /// bot ULID or registered bot name
        #[arg(long)]
        bot: String,
        /// schedule name
        #[arg(long)]
        name: String,
        /// 5-field cron expression (e.g. "0 9 * * *")
        #[arg(long)]
        cron: String,
        /// iana timezone (e.g. "UTC" or "America/Sao_Paulo")
        #[arg(long, default_value = "UTC")]
        tz: String,
        /// missed-fire policy (skip, fire_once, backfill)
        #[arg(long, default_value = "skip")]
        missed: String,
        /// json payload passed to the scheduled run
        #[arg(long, default_value = "{}")]
        payload: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// pause an enabled schedule
    Pause {
        /// schedule ULID
        schedule_id: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// resume a paused schedule
    Resume {
        /// schedule ULID
        schedule_id: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
    /// trigger a schedule immediately and advance next_fire_at_ms
    RunNow {
        /// schedule ULID
        schedule_id: String,
        /// emit json output
        #[arg(long)]
        json: bool,
    },
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn resolve_bot_id(store: &sheeps_store::Store, raw: &str) -> Result<BotId, String> {
    if let Ok(ulid) = raw.parse::<ulid::Ulid>() {
        return Ok(BotId::from_ulid(ulid));
    }
    store
        .active_bot_id_by_name(raw)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("bot '{raw}' not found"))
}

pub fn run(command: ScheduleCommand) -> Result<(), String> {
    let ctx = AppContext::default();
    match command.action {
        ScheduleAction::List { bot, limit, json } => {
            let schedules = if ctx.state_path.exists() {
                let store = ctx.open_store().map_err(|e| e.to_string())?;
                let bot_id = match bot {
                    Some(b) => Some(resolve_bot_id(&store, &b)?),
                    None => None,
                };
                store
                    .list_schedules(bot_id, limit)
                    .map_err(|e| e.to_string())?
            } else {
                Vec::new()
            };
            if json || !std::io::stdout().is_terminal() {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({ "schedules": schedules }))
                        .map_err(|e| e.to_string())?
                );
            } else if schedules.is_empty() {
                println!("no schedules registered.");
            } else {
                for s in schedules {
                    println!(
                        "{}  name={}  cron={:?}  tz={}  state={:?}  next_fire={:?}",
                        s.schedule_id, s.name, s.cron, s.timezone, s.state, s.next_fire_at_ms
                    );
                }
            }
            Ok(())
        }
        ScheduleAction::Create {
            bot,
            name,
            cron,
            tz,
            missed,
            payload,
            json,
        } => {
            let expr = CronExpression::parse(&cron).map_err(|e| e.to_string())?;
            let timezone = IanaTimezone::parse(&tz).map_err(|e| e.to_string())?;
            let now = now_ms();
            let next = expr
                .next_fire_after(
                    Timestamp::from_millis(u64::try_from(now).unwrap_or(0)),
                    &timezone,
                )
                .map_err(|e| e.to_string())?;
            let missed_policy = match missed.to_ascii_lowercase().as_str() {
                "skip" => MissedPolicy::Skip,
                "fire_once" | "fire-once" => MissedPolicy::FireOnce,
                "backfill" => MissedPolicy::Backfill,
                _ => {
                    return Err(format!(
                        "invalid --missed '{missed}'; expected skip|fire_once|backfill"
                    ));
                }
            };
            let payload_val: serde_json::Value = serde_json::from_str(&payload)
                .map_err(|e| format!("invalid --payload JSON: {e}"))?;

            let mut store = ctx.open_store().map_err(|e| e.to_string())?;
            let bot_id = resolve_bot_id(&store, &bot)?;
            let record = store
                .create_schedule(NewSchedule {
                    schedule_id: ulid::Ulid::new(),
                    bot_id,
                    name,
                    cron,
                    timezone: tz,
                    payload: payload_val,
                    state: ScheduleState::Enabled,
                    next_fire_at_ms: Some(
                        i64::try_from(next.as_millis())
                            .map_err(|_| "next fire timestamp overflow".to_owned())?,
                    ),
                    missed_policy,
                    created_at_ms: now,
                })
                .map_err(|e| e.to_string())?;
            emit_schedule(json, "created", &record)
        }
        ScheduleAction::Pause { schedule_id, json } => {
            let id: ulid::Ulid = schedule_id
                .parse()
                .map_err(|e| format!("invalid schedule ULID '{schedule_id}': {e}"))?;
            let mut store = ctx.open_store().map_err(|e| e.to_string())?;
            let record = store
                .set_schedule_state(SetScheduleState {
                    schedule_id: id,
                    expected_state: ScheduleState::Enabled,
                    state: ScheduleState::Paused,
                    updated_at_ms: now_ms(),
                })
                .map_err(|e| e.to_string())?;
            emit_schedule(json, "paused", &record)
        }
        ScheduleAction::Resume { schedule_id, json } => {
            let id: ulid::Ulid = schedule_id
                .parse()
                .map_err(|e| format!("invalid schedule ULID '{schedule_id}': {e}"))?;
            let mut store = ctx.open_store().map_err(|e| e.to_string())?;
            let record = store
                .set_schedule_state(SetScheduleState {
                    schedule_id: id,
                    expected_state: ScheduleState::Paused,
                    state: ScheduleState::Enabled,
                    updated_at_ms: now_ms(),
                })
                .map_err(|e| e.to_string())?;
            emit_schedule(json, "resumed", &record)
        }
        ScheduleAction::RunNow { schedule_id, json } => {
            let id: ulid::Ulid = schedule_id
                .parse()
                .map_err(|e| format!("invalid schedule ULID '{schedule_id}': {e}"))?;
            let mut store = ctx.open_store().map_err(|e| e.to_string())?;
            let current = store.get_schedule(id).map_err(|e| e.to_string())?;
            let expected_next = current
                .next_fire_at_ms
                .ok_or_else(|| "schedule has no next_fire_at_ms".to_owned())?;
            let expr = CronExpression::parse(&current.cron).map_err(|e| e.to_string())?;
            let timezone = IanaTimezone::parse(&current.timezone).map_err(|e| e.to_string())?;
            let now = now_ms();
            let next = expr
                .next_fire_after(
                    Timestamp::from_millis(u64::try_from(now).unwrap_or(0)),
                    &timezone,
                )
                .map_err(|e| e.to_string())?;
            let record = store
                .mark_schedule_fired(MarkScheduleFired {
                    schedule_id: id,
                    expected_next_fire_at_ms: expected_next,
                    fired_at_ms: now,
                    next_fire_at_ms: Some(
                        i64::try_from(next.as_millis())
                            .map_err(|_| "next fire timestamp overflow".to_owned())?,
                    ),
                })
                .map_err(|e| e.to_string())?;
            emit_schedule(json, "fired", &record)
        }
    }
}

fn emit_schedule(json: bool, action: &str, record: &ScheduleRecord) -> Result<(), String> {
    if json || !std::io::stdout().is_terminal() {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "action": action,
                "schedule": record,
            }))
            .map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "{action} schedule {} ({}) state={:?} next_fire={:?}",
            record.schedule_id, record.name, record.state, record.next_fire_at_ms
        );
    }
    Ok(())
}
