use super::*;

/// Whether a herdr runtime adapter is wired into this composition root. It is
/// not yet: while `false`, the worker claims no work and no run, attempt or
/// approval is created for it.
pub(super) const RUNTIME_ADAPTER_WIRED: bool = false;

/// Runtime port used until a real herdr adapter is wired: every spawn fails
/// closed instead of executing an unverified command.
#[derive(Debug, Clone, Copy)]
pub(super) struct DisabledRuntime;

fn runtime_failure(operation: &'static str) -> DomainError {
    DomainError::RuntimeFailure {
        operation,
        retryable: false,
    }
}

impl RuntimePort for DisabledRuntime {
    fn spawn(&self, _request: SpawnRequest) -> DomainResult<TerminalRef> {
        Err(runtime_failure("spawn"))
    }

    fn send(&self, _terminal: &TerminalRef, _input: &str) -> DomainResult<()> {
        Err(runtime_failure("send"))
    }

    fn observe(&self, _terminal: &TerminalRef) -> DomainResult<RuntimeObservation> {
        Err(runtime_failure("observe"))
    }

    fn stop(&self, _terminal: &TerminalRef) -> DomainResult<()> {
        Err(runtime_failure("stop"))
    }
}

/// Refuses to start sheeps while the runtime adapter is not wired. The worker
/// also checks `ready` before claiming, so a refused tick creates no state.
pub(super) struct GatedInvoker<I> {
    pub(super) inner: I,
    pub(super) runtime_enabled: bool,
}

impl<I: SheepInvoker> SheepInvoker for GatedInvoker<I> {
    fn ready(&self) -> ServerResult<()> {
        if self.runtime_enabled {
            self.inner.ready()
        } else {
            Err(ServerError::Runtime("runtime adapter is not wired"))
        }
    }

    fn invoke(&self, request: &InvocationRequest) -> ServerResult<InvocationReceipt> {
        self.ready()?;
        self.inner.invoke(request)
    }
}

/// Builds the shutdown-aware tick loop. Each tick runs on the single writer;
/// the loop ends as soon as the stop signal is sent.
async fn tick_loop(
    state: Arc<ServerState>,
    interval: Duration,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            () = tokio::time::sleep(interval) => {}
            _ = stop.changed() => break,
        }
        let invoker = GatedInvoker {
            inner: RuntimePortInvoker::new(
                DisabledRuntime,
                CanonicalCoordinator::new(Arc::clone(&state)),
            ),
            runtime_enabled: RUNTIME_ADAPTER_WIRED,
        };
        let now = sheeps_server::store::now_ms();
        if let Err(error) = state.tick(&invoker, now) {
            tracing::warn!(code = error.code(), "automation tick failed");
        }
    }
}

/// Runs the listener and the autonomy loop until `shutdown` resolves.
///
/// Shutdown order: the listener stops accepting, the stop signal ends the
/// tick loop after its current tick, and the canonical WAL is checkpointed on
/// the single writer. The function returns once all three are done. A bind or
/// accept error ends the run the same way.
pub async fn run<S>(config: AutomationServerConfig, store: Store, shutdown: S) -> ServerResult<()>
where
    S: Future<Output = ()>,
{
    if !config.enabled {
        tracing::info!("automation server disabled by default");
        return Ok(());
    }
    let policy = config.listener_policy()?;
    let state = Arc::new(config.build_state(store)?);
    let listener = tokio::net::TcpListener::bind(config.bind).await?;
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let ticks = tick_loop(
        Arc::clone(&state),
        Duration::from_millis(config.tick_ms),
        stop_rx,
    );
    let serving = async {
        let outcome = tokio::select! {
            result = serve(Arc::clone(&state), listener, policy) => result,
            () = shutdown => Ok(()),
        };
        let _ = stop_tx.send(true);
        outcome
    };
    let (outcome, ()) = tokio::join!(serving, ticks);
    if let Err(error) = state.with_store(|store| store.checkpoint()) {
        tracing::warn!(code = error.code(), "checkpoint on shutdown failed");
    }
    outcome
}

/// CLI entry point. Without an enabled listener nothing is bound, persisted or
/// opened. `env` and `open_store` are injected so the same path serves the
/// binary (process environment, the coordinator store) and tests.
pub async fn run_cli_with<S>(
    args: ServerArgs,
    env: &dyn Fn(&str) -> Option<String>,
    open_store: impl FnOnce() -> Result<Store, String>,
    shutdown: S,
) -> Result<(), String>
where
    S: Future<Output = ()>,
{
    let config = load_config(&args, env)?;
    if !config.enabled {
        println!("automation server is disabled; enable it in the config or pass --enable");
        return Ok(());
    }
    let store = open_store()?;
    run(config, store, shutdown)
        .await
        .map_err(|error| error.to_string())
}

/// CLI entry point used by `sheeps server`: process environment, the
/// coordinator store, and Ctrl-C as the shutdown signal.
pub async fn run_cli(args: ServerArgs) -> Result<(), String> {
    run_cli_with(
        args,
        &|name: &str| std::env::var(name).ok(),
        || {
            crate::service::AppContext::default()
                .open_store()
                .map_err(|error| error.to_string())
        },
        async {
            let _ = tokio::signal::ctrl_c().await;
        },
    )
    .await
}
