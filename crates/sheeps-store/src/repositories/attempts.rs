//! Attempt repository.
//!
//! Attempt operations live in [`super::runs`] because creation,
//! finalization, event and outbox must share exactly the same
//! run transaction. This module remains a conceptual boundary for when the
//! `sheeps-core` ports are introduced.
