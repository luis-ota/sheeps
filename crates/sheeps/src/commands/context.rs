//! Contexto explícito do binário: nada aqui usa `Default` global para serviços.
//! O composition root monta store, runtime e configuração por comando.

use std::sync::Arc;

use sheeps_herdr::StubHerdr;

use crate::{
    cli::output::Output,
    config::SheepsConfig,
    paths::Paths,
    runtime::{HerdrRuntimeAdapter, RuntimePort},
};

pub struct AppContext {
    pub output: Output,
    pub config: SheepsConfig,
    pub paths: Paths,
    pub runtime: Arc<dyn RuntimePort>,
}

impl AppContext {
    pub fn new(output: Output, config: SheepsConfig, paths: Paths) -> Self {
        let capabilities = sheeps_herdr::HerdrCapabilities::default();
        let runtime: Arc<dyn RuntimePort> = Arc::new(HerdrRuntimeAdapter::new(
            Arc::new(StubHerdr),
            capabilities,
        ));
        Self {
            output,
            config,
            paths,
            runtime,
        }
    }
}
