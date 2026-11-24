//! Portas de domínio: adaptadores ficam fora deste crate.

pub mod clock;
pub mod ids;
pub mod runtime;
pub mod store;

pub use clock::Clock;
pub use ids::{IdGenerator, UlidIdGenerator};
pub use runtime::{
    BlockedReason, RuntimeLabels, RuntimeObservation, RuntimePort, RuntimeStatus, SpawnRequest,
    TerminalRef,
};
pub use store::{StorePort, StoreTx};
