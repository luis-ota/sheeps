//! Re-export of the provider-neutral canonical accounting contract.
//!
//! The gateway reserves, settles, releases and debits only through this
//! contract. The implementation is `sheeps-store::accounting::StoreAccounting`,
//! which the composition root must inject. Migration 0013 is registered in
//! `migrations.rs`; the adapter refuses to start on a store that lacks it.
pub use sheeps_core::accounting::*;
