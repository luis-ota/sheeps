//! Nomes e parâmetros dos métodos JSON-RPC usados pelo cliente.

pub(crate) const HELLO: &str = "hello";
pub(crate) const TERMINAL_RUN: &str = "terminal.run";
pub(crate) const TERMINAL_GET: &str = "terminal.get";
pub(crate) const TERMINAL_LIST: &str = "terminal.list";
pub(crate) const TERMINAL_SEND: &str = "terminal.send";
pub(crate) const TERMINAL_READ: &str = "terminal.read";
pub(crate) const TERMINAL_WAIT: &str = "terminal.wait";
pub(crate) const TERMINAL_LABEL: &str = "terminal.label";
pub(crate) const TERMINAL_KEEP: &str = "terminal.keep";
pub(crate) const TERMINAL_INTERRUPT: &str = "terminal.interrupt";
pub(crate) const TERMINAL_KILL: &str = "terminal.kill";
pub(crate) const EVENTS_SUBSCRIBE: &str = "events.subscribe";
pub(crate) const MACHINE_LIST: &str = "machine.list";
pub(crate) const RPC_DISCOVER: &str = "rpc.discover";

/// Métodos seguros para repetir depois de uma falha de transporte.
pub(crate) fn is_safe(method: &str) -> bool {
    matches!(
        method,
        HELLO | TERMINAL_GET | TERMINAL_LIST | TERMINAL_READ | MACHINE_LIST | RPC_DISCOVER
    )
}
