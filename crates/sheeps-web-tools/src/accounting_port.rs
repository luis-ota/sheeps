//! Compatibility export of the provider-neutral canonical accounting contract.
//!
//! The implementation lives in `sheeps-store::accounting::StoreAccounting`.
//! Neither that adapter nor this contract is wired into the gateway yet.
pub use sheeps_core::accounting::*;
