//! Migrations com `rusqlite_migration` — atômicas via `user_version`.
//!
//! As migrations são forward-only. Depois de publicadas, um arquivo antigo
//! nunca deve ser editado: uma correção exige uma migration nova.

use rusqlite_migration::{M, Migrations};

/// Número de migrations suportadas por este binário.
pub const SCHEMA_VERSION: i64 = 8;

/// Lista de migrations do banco de um rebanho.
pub fn migrations() -> Migrations<'static> {
    Migrations::new(vec![
        M::up(include_str!("migrations/0001_core.sql")),
        M::up(include_str!("migrations/0002_controls.sql")),
        M::up(include_str!("migrations/0003_memory.sql")),
        M::up(include_str!("migrations/0004_chat.sql")),
        M::up(include_str!("migrations/0005_chat_security.sql")),
        M::up(include_str!("migrations/0006_accounts.sql")),
        M::up(include_str!("migrations/0007_account_reconciliation.sql")),
        M::up(include_str!("migrations/0008_automation_edge.sql")),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrations_sao_validas() {
        migrations()
            .validate()
            .expect("migrations devem executar em ordem");
    }
}
