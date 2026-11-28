//! JSON-RPC message transport.

#[cfg(test)]
pub(crate) mod fake;
pub mod stdio;
use async_trait::async_trait;
use serde_json::Value;

use crate::error::HerdrError;

/// Full-duplex JSON message transport.
#[async_trait]
pub trait Transport: Send + Sync + std::fmt::Debug {
    /// Sends a message.
    async fn send(&self, message: Value) -> Result<(), HerdrError>;

    /// Receives the next message or EOF.
    async fn recv(&self) -> Result<Value, HerdrError>;

    /// Closes only this transport.
    async fn close(&self) -> Result<(), HerdrError>;
}
