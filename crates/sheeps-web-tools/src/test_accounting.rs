//! Test-only accounting fixtures.
//!
//! These use the real canonical adapter, `sheeps_store::accounting::StoreAccounting`,
//! on a private SQLite file. `Store::open` applies the registered migrations,
//! including 0013, so no in-memory ledger exists anywhere in this crate.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use sheeps_core::accounting::{
    AccountingIdentity, AccountingResult, AccountingStore, BudgetReservation, QuotaDebit,
    ReservationStatus, SearchStatus,
};
use sheeps_store::Store;
use sheeps_store::accounting::StoreAccounting;

/// The adapter and the directory holding its file. Field order matters: the
/// adapter, and with it the store, drops before its directory is removed.
struct OwnedAccounting {
    adapter: StoreAccounting,
    _directory: tempfile::TempDir,
}

impl AccountingStore for OwnedAccounting {
    fn status(
        &self,
        identity: &AccountingIdentity,
        utc_day: u64,
    ) -> AccountingResult<SearchStatus> {
        self.adapter.status(identity, utc_day)
    }

    fn reserve(&self, request: &BudgetReservation) -> AccountingResult<ReservationStatus> {
        self.adapter.reserve(request)
    }

    fn settle(
        &self,
        identity: &AccountingIdentity,
        operation_id: &str,
        actual_micros: u64,
    ) -> AccountingResult<()> {
        self.adapter.settle(identity, operation_id, actual_micros)
    }

    fn release(&self, identity: &AccountingIdentity, operation_id: &str) -> AccountingResult<()> {
        self.adapter.release(identity, operation_id)
    }

    fn debit(&self, request: &QuotaDebit) -> AccountingResult<()> {
        self.adapter.debit(request)
    }
}

/// Fresh canonical accounting on a private file with the 0013 schema applied.
pub(crate) fn owned_accounting() -> Arc<dyn AccountingStore> {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("herd.sqlite3")).unwrap();
    let adapter = StoreAccounting::new(Arc::new(Mutex::new(store))).unwrap();
    Arc::new(OwnedAccounting {
        adapter,
        _directory: directory,
    })
}

/// Per-method call counts, shared with the test that inspects them.
#[derive(Default)]
pub(crate) struct AccountingCalls {
    pub(crate) reserve: AtomicUsize,
    pub(crate) debit: AtomicUsize,
    pub(crate) settle: AtomicUsize,
    pub(crate) release: AtomicUsize,
}

struct Spy {
    inner: Arc<dyn AccountingStore>,
    calls: Arc<AccountingCalls>,
}

impl AccountingStore for Spy {
    fn status(
        &self,
        identity: &AccountingIdentity,
        utc_day: u64,
    ) -> AccountingResult<SearchStatus> {
        self.inner.status(identity, utc_day)
    }

    fn reserve(&self, request: &BudgetReservation) -> AccountingResult<ReservationStatus> {
        self.calls.reserve.fetch_add(1, Ordering::SeqCst);
        self.inner.reserve(request)
    }

    fn settle(
        &self,
        identity: &AccountingIdentity,
        operation_id: &str,
        actual_micros: u64,
    ) -> AccountingResult<()> {
        self.calls.settle.fetch_add(1, Ordering::SeqCst);
        self.inner.settle(identity, operation_id, actual_micros)
    }

    fn release(&self, identity: &AccountingIdentity, operation_id: &str) -> AccountingResult<()> {
        self.calls.release.fetch_add(1, Ordering::SeqCst);
        self.inner.release(identity, operation_id)
    }

    fn debit(&self, request: &QuotaDebit) -> AccountingResult<()> {
        self.calls.debit.fetch_add(1, Ordering::SeqCst);
        self.inner.debit(request)
    }
}

/// Canonical accounting that counts every call, for dispatch proofs.
pub(crate) fn spied_accounting() -> (Arc<dyn AccountingStore>, Arc<AccountingCalls>) {
    let calls = Arc::new(AccountingCalls::default());
    let spy = Spy {
        inner: owned_accounting(),
        calls: Arc::clone(&calls),
    };
    (Arc::new(spy), calls)
}
