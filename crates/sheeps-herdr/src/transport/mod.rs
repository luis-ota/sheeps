//! Transporte de mensagens JSON-RPC.

#[cfg(test)]
pub(crate) mod fake;
pub mod stdio;
use async_trait::async_trait;
use serde_json::Value;

use crate::error::HerdrError;

/// Transporte full-duplex de mensagens JSON.
#[async_trait]
pub trait Transport: Send + Sync + std::fmt::Debug {
    /// Envia uma mensagem.
    async fn send(&self, message: Value) -> Result<(), HerdrError>;

    /// Recebe a próxima mensagem ou EOF.
    async fn recv(&self) -> Result<Value, HerdrError>;

    /// Fecha somente este transporte.
    async fn close(&self) -> Result<(), HerdrError>;
}
