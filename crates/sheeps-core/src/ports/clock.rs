//! Injectable clock; the domain never reads the system clock directly.

use crate::time::Timestamp;

/// Provides the current instant in milliseconds since the Unix epoch.
pub trait Clock {
    /// Returns the current instant.
    fn now(&self) -> Timestamp;
}
