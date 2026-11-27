//! Coordinator-side ports that gate effects on verified external conditions.
//!
//! Neither port is ever supplied by the model. Both are injected by the
//! operator at composition time and are checked before any egress or effect.

use std::net::IpAddr;

use async_trait::async_trait;
use sheeps_core::hash::ContentHash;

use crate::error::{ToolError, ToolResult};
use crate::web::url::is_public;

/// A one-shot notification for an `a1` operation. Delivery must be reliable:
/// a failed notification makes the call fail instead of silently allowing an
/// unannounced mutation.
#[async_trait]
pub trait NotificationSink: Send + Sync {
    /// Deliver one content-free notification. `key` makes it idempotent.
    async fn notify(&self, key: &str, message: &str) -> ToolResult<()>;
}

/// No-op sink used only in tests; production injects a durable notifier.
#[cfg(test)]
#[derive(Debug, Default)]
pub struct NoopNotifications;

#[cfg(test)]
#[async_trait]
impl NotificationSink for NoopNotifications {
    async fn notify(&self, _key: &str, _message: &str) -> ToolResult<()> {
        Ok(())
    }
}

/// Verified description of the web cell's egress isolation.
///
/// The gateway does not accept "trust me": every web dispatch requires a
/// proof that the local reader runs inside the dedicated network namespace
/// and that all its traffic goes through the public-web proxy. The proof is
/// bound to the cell identity so a stale or foreign cell cannot satisfy it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgressProof {
    /// Name of the dedicated network namespace the web cell must run in. The
    /// production verifier resolves it under its netns root and compares the
    /// namespace identity with the calling process's own namespace.
    pub netns: String,
    /// Loopback-only proxy endpoint the cell must use for egress.
    pub proxy: String,
    /// Opaque cell identity digest, known only to the operator.
    pub cell_digest: ContentHash,
    /// Digest of the exact canonical-origin allowlist served by the proxy.
    pub allowlist_digest: ContentHash,
    /// Digest binding bot/run/workspace and the effective web grant to the proxy.
    pub execution_digest: ContentHash,
}

impl EgressProof {
    /// Build a proof. The netns must be a plain name; the proxy must be a
    /// loopback `http://` authority with an explicit port.
    pub fn new(
        netns: impl Into<String>,
        proxy: impl Into<String>,
        cell_digest: ContentHash,
    ) -> ToolResult<Self> {
        let netns = netns.into();
        let proxy = proxy.into();
        if !valid_netns_name(&netns) {
            return Err(ToolError::EgressCellUnverified);
        }
        // The proxy must be an explicit loopback authority; anything else is
        // either an open route or an unproven remote proxy.
        let parsed = url::Url::parse(&proxy).map_err(|_| ToolError::EgressCellUnverified)?;
        let loopback = match parsed.host_str() {
            Some("localhost") => true,
            Some(host) => host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|address| address.is_loopback()),
            None => false,
        };
        if !loopback || parsed.port().is_none() {
            return Err(ToolError::EgressCellUnverified);
        }
        Ok(Self {
            netns,
            proxy,
            cell_digest,
            allowlist_digest: ContentHash::compute_bytes(b"unbound-allowlist"),
            execution_digest: ContentHash::compute_bytes(b"unbound-execution"),
        })
    }

    /// Build a proof bound to the exact proxy allowlist and execution identity.
    pub fn with_binding(
        mut self,
        allowlist_digest: ContentHash,
        execution_digest: ContentHash,
    ) -> Self {
        self.allowlist_digest = allowlist_digest;
        self.execution_digest = execution_digest;
        self
    }

    /// Digest recorded in audit; never exposes the proof values themselves.
    pub fn digest(&self) -> ContentHash {
        let mut canonical = crate::canonical::Canonical::new("sheeps-web-tools/egress-proof/v1");
        canonical
            .text("netns", &self.netns)
            .text("proxy", &self.proxy)
            .text("cell", &self.cell_digest.to_string())
            .text("allowlist", &self.allowlist_digest.to_string())
            .text("execution", &self.execution_digest.to_string());
        canonical.finish()
    }
}

/// Whether `name` is a plain network-namespace name. The verifier joins it onto
/// the netns root, so separators, parent references, and dot-prefixed names are
/// refused.
pub(crate) fn valid_netns_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// Fail closed unless the addresses that will be connected to are exactly the
/// public addresses pinned during validation. Called again at connect time so
/// a DNS rebinding between validation and dispatch cannot change the target.
pub fn verify_pinned_addresses(expected: &[IpAddr], observed: &[IpAddr]) -> ToolResult<()> {
    if expected.is_empty() || observed.is_empty() {
        return Err(ToolError::DnsDenied);
    }
    if observed.iter().any(|address| !is_public(*address)) {
        return Err(ToolError::DnsDenied);
    }
    let mut expected = expected.to_vec();
    let mut observed = observed.to_vec();
    expected.sort_unstable();
    observed.sort_unstable();
    if expected != observed {
        return Err(ToolError::DnsDenied);
    }
    Ok(())
}

/// Verifies the live egress isolation of the web cell at dispatch time.
#[async_trait]
pub trait EgressVerifier: Send + Sync {
    /// Return `Ok(())` only when the cell currently matches `proof`.
    async fn verify(&self, proof: &EgressProof) -> ToolResult<()>;

    /// Return `Ok(())` only when the live connect answers still match the
    /// addresses pinned by validation. Production override inspects the
    /// connection; the default is the fail-closed DNS comparison.
    async fn verify_connect(&self, expected: &[IpAddr], observed: &[IpAddr]) -> ToolResult<()> {
        verify_pinned_addresses(expected, observed)
    }
}

/// Test verifier that accepts any well-formed proof. Production injects a
/// verifier that inspects the cell's netns, proxy configuration, and identity.
#[cfg(test)]
#[derive(Debug, Default)]
pub struct AcceptingVerifier;

#[cfg(test)]
#[async_trait]
impl EgressVerifier for AcceptingVerifier {
    async fn verify(&self, _proof: &EgressProof) -> ToolResult<()> {
        Ok(())
    }
}
