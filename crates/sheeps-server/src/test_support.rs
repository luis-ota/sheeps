//! Test-only edge store: the canonical store with the production migrations,
//! opened in a temporary directory and lent through [`EdgeBackend`]. There is
//! no separate schema for tests.

use rusqlite::Connection;
use sheeps_store::Store;

use crate::store::{EdgeBackend, ServerStore};

struct TestBackend {
    // Field order matters: the store closes before its directory is removed.
    store: Store,
    _directory: tempfile::TempDir,
}

impl EdgeBackend for TestBackend {
    fn connection(&self) -> &Connection {
        self.store.connection()
    }

    fn connection_mut(&mut self) -> &mut Connection {
        self.store.connection_mut()
    }
}

/// Opens a fresh canonical store for one test.
pub(crate) fn open_store() -> ServerStore {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Store::open(directory.path().join("state.sqlite3")).expect("canonical store");
    ServerStore::from_backend(Box::new(TestBackend {
        store,
        _directory: directory,
    }))
}
