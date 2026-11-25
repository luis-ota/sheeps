//! Rota de chat: composição real (`hc` + SQLite) e TUI.
//!
//! O adaptador real é construído aqui; nenhum adapter simulado entra no
//! caminho de produção. Sem `hc`, a sessão abre `disconnected` com motivo e a
//! fila segura — nada é inventado.

#![allow(dead_code)]

mod coordinator;
mod keys;
mod render;
mod tui;
mod view;

use std::sync::Arc;

pub use coordinator::{ChatCoordinator, ChatOptions};

use sheeps_herdr::chat::{ChatAdapterConfig, HerdrChatAdapter};
use sheeps_herdr::{HerdrClient, HerdrConfig, HerdrPort};

use crate::service::AppContext;

/// Abre o chat com o store durável e o `hc` reais.
pub fn run(options: ChatOptions) -> Result<(), String> {
    let store = AppContext::default()
        .open_store()
        .map_err(|error| format!("store: {error}"))?;
    let config = HerdrConfig {
        request_timeout: std::time::Duration::from_secs(10),
        ..Default::default()
    };
    let client: Arc<dyn HerdrPort> = Arc::new(HerdrClient::new(config));
    let adapter = HerdrChatAdapter::new(
        client,
        ChatAdapterConfig::opaque(&options.flock_id, &options.adapter_id),
    )
    .map_err(|error| format!("chat adapter: {error}"))?;
    let plain = options.plain;
    let coordinator = ChatCoordinator::open(options, Box::new(adapter), store)?;
    tui::run(coordinator, plain)
}
