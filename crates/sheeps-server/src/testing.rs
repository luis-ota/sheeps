//! Test harness shared by unit and integration tests (one definition only).
//!
//! [`open_store`] opens the canonical store with the production migrations in
//! a temporary directory and lends its single writer through the same
//! [`EdgeBackend`] boundary the composition root uses. There is no test schema
//! and no second backend implementation: the only test-specific part is the
//! temporary directory that owns the file.

use rusqlite::Connection;
use sheeps_store::Store;

use crate::store::{EdgeBackend, ServerStore};

/// Canonical store plus the directory that owns its file.
///
/// Field order matters: the store closes before its directory is removed.
struct TempEdgeBackend {
    store: Store,
    _directory: tempfile::TempDir,
}

impl EdgeBackend for TempEdgeBackend {
    fn connection(&self) -> &Connection {
        self.store.connection()
    }

    fn connection_mut(&mut self) -> &mut Connection {
        self.store.connection_mut()
    }
}

/// Opens a fresh canonical store for one test.
pub fn open_store() -> ServerStore {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Store::open(directory.path().join("state.sqlite3")).expect("canonical store");
    ServerStore::from_backend(Box::new(TempEdgeBackend {
        store,
        _directory: directory,
    }))
}
