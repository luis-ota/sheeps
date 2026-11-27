//! Cost scope names shared with the canonical accounting contract.
//!
//! The run budget and quota ledgers that used to live here were in-memory
//! and file-snapshot fixtures. The gateway now uses only
//! [`sheeps_core::accounting::AccountingStore`], injected by the composition
//! and implemented on the canonical Store by `sheeps-store`.

pub use sheeps_core::accounting::BudgetScope;
