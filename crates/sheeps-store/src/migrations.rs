//! Migrations com `rusqlite_migration` — atômicas via `user_version`.
//!
//! Placeholder: lista vazia. O schema real (`bots`, `runs`, `run_events`,
//! `tasks`, `outbox`, `leases`, `artifacts`, `secret_refs`,
//! `plugin_installs`, `settings`) chega na fase de persistência
//! (docs/engineering/foundation.md §6).

use rusqlite_migration::Migrations;

/// Lista de migrations do banco de um rebanho.
pub fn migrations() -> Migrations<'static> {
    Migrations::new(Vec::new())
}
