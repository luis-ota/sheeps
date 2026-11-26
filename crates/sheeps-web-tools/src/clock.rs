//! System clock for gateway composition and tests.
//!
//! Domain code receives [`Clock`]; this adapter is the only place that reads
//! the host clock.

use std::time::{SystemTime, UNIX_EPOCH};

use sheeps_core::ports::Clock;
use sheeps_core::time::Timestamp;

/// Host system clock in Unix milliseconds.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_millis(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
        )
    }
}

/// Deterministic clock for unit tests.
#[cfg(test)]
#[derive(Debug, Clone)]
pub struct TestClock(pub std::sync::Arc<std::sync::atomic::AtomicU64>);

#[cfg(test)]
impl TestClock {
    /// Create a clock at a fixed Unix millisecond value.
    pub fn new(value: u64) -> Self {
        Self(std::sync::Arc::new(std::sync::atomic::AtomicU64::new(
            value,
        )))
    }

    /// Advance the clock.
    pub fn set(&self, value: u64) {
        self.0.store(value, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(test)]
impl Clock for TestClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_millis(self.0.load(std::sync::atomic::Ordering::SeqCst))
    }
}
