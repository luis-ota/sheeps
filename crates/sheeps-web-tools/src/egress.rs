//! Production egress for the public-web cell.
//!
//! Firecrawl Local dials public targets itself, so the gateway cannot pin a
//! connection it does not own. The cell routes that engine through this
//! loopback CONNECT proxy instead. For each tunnel the proxy:
//!
//! - accepts only `CONNECT <hostname>:443` (no plain HTTP, no IP literals);
//! - resolves the host exactly once and refuses any answer that is empty or
//!   contains a non-public address;
//! - dials only those validated addresses, by IP, in ascending order;
//! - forwards bytes without parsing them, so the TLS SNI and the inner
//!   `Host` header still name the original origin.
//!
//! A second lookup never happens, so a DNS rebinding between validation and
//! connect cannot change the target.

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use sheeps_core::hash::ContentHash;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::authorization::WebGrant;
use crate::error::{ToolError, ToolResult};
use crate::ports::{EgressProof, EgressVerifier, valid_netns_name};
use crate::web::url::{AddressResolver, canonicalize, is_public};

/// The only path the proxy answers without a tunnel. It returns the cell digest.
pub const HEALTH_PATH: &str = "/sheeps-egress/v1/health";

const HTTPS_PORT: u16 = 443;
const MAX_HEAD_BYTES: usize = 8 * 1024;
const MAX_HEALTH_BYTES: u64 = 4 * 1024;
const DIAL_TIMEOUT: Duration = Duration::from_secs(10);
const TUNNEL_LIFETIME: Duration = Duration::from_secs(300);
const VERIFY_TIMEOUT: Duration = Duration::from_secs(2);

/// An upstream connection. Production is TCP; tests use in-memory streams.
pub trait UpstreamStream: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> UpstreamStream for T {}

/// Opens an upstream connection to one already-validated address.
#[async_trait]
pub trait Dialer: Send + Sync {
    /// Connect to exactly `address`. Implementations must not resolve names.
    async fn dial(&self, address: SocketAddr) -> ToolResult<Box<dyn UpstreamStream>>;
}

/// Exact canonical origins a cell may tunnel to. The proxy refuses every
/// CONNECT outside this set, so a redirect or subresource discovered by the
/// provider cannot turn a narrow grant into arbitrary public egress.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OriginAllowlist {
    origins: BTreeSet<String>,
}

impl OriginAllowlist {
    /// Build an allowlist from canonical origin strings. An empty set is
    /// refused: a cell with no grant has no egress.
    pub fn new(origins: impl IntoIterator<Item = String>) -> ToolResult<Self> {
        let mut allowed = BTreeSet::new();
        for raw in origins {
            let canonical = canonicalize(&raw, true)?;
            allowed.insert(canonical.origin);
        }
        if allowed.is_empty() {
            return Err(ToolError::EgressDenied);
        }
        Ok(Self { origins: allowed })
    }

    /// Bind the proxy to the exact origins of one request's `WebGrant`.
    pub fn from_grant(grant: &WebGrant) -> ToolResult<Self> {
        Self::new(grant.origins.iter().cloned())
    }

    /// Whether a canonical origin was granted.
    pub fn contains(&self, origin: &str) -> bool {
        self.origins.contains(origin)
    }

    /// Stable digest of the exact canonical origins served by this proxy.
    pub fn digest(&self) -> ContentHash {
        let mut canonical =
            crate::canonical::Canonical::new("sheeps-web-tools/origin-allowlist/v1");
        canonical.list("origins", self.origins.iter().cloned().collect());
        canonical.finish()
    }
}

/// Production dialer: plain TCP to the pinned IP with a connect deadline.
#[derive(Debug, Default)]
pub struct TcpDialer;

#[async_trait]
impl Dialer for TcpDialer {
    async fn dial(&self, address: SocketAddr) -> ToolResult<Box<dyn UpstreamStream>> {
        let stream = tokio::time::timeout(DIAL_TIMEOUT, TcpStream::connect(address))
            .await
            .map_err(|_| ToolError::HttpTimeout)?
            .map_err(|_| ToolError::Http)?;
        let boxed: Box<dyn UpstreamStream> = Box::new(stream);
        Ok(boxed)
    }
}

/// Loopback CONNECT proxy that pins every tunnel to validated public addresses.
pub struct EgressProxy {
    cell_digest: ContentHash,
    execution_digest: ContentHash,
    resolver: Arc<dyn AddressResolver>,
    dialer: Arc<dyn Dialer>,
    allowlist: OriginAllowlist,
}

impl EgressProxy {
    /// Build a proxy for one web cell identity and one request's origin grant.
    pub(crate) fn new(
        cell_digest: ContentHash,
        execution_digest: ContentHash,
        resolver: Arc<dyn AddressResolver>,
        dialer: Arc<dyn Dialer>,
        allowlist: OriginAllowlist,
    ) -> Self {
        Self {
            cell_digest,
            execution_digest,
            resolver,
            dialer,
            allowlist,
        }
    }

    /// Accept connections until the listener fails. Each client runs on its own task.
    pub async fn serve(self: Arc<Self>, listener: TcpListener) -> std::io::Result<()> {
        loop {
            let (socket, _) = listener.accept().await?;
            let proxy = Arc::clone(&self);
            tokio::spawn(async move {
                let _ = proxy.handle(socket).await;
            });
        }
    }

    /// Serve one client connection. Every refusal writes a bodiless status and closes.
    pub async fn handle<S>(&self, mut client: S) -> ToolResult<()>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send,
    {
        let (head, leftover) = match read_head(&mut client).await {
            Ok(parts) => parts,
            Err(error) => {
                respond(&mut client, "400 Bad Request", "").await;
                return Err(error);
            }
        };
        let request_line = head.lines().next().unwrap_or_default();
        let mut parts = request_line.split(' ');
        let method = parts.next().unwrap_or_default();
        let target = parts.next().unwrap_or_default();
        let version = parts.next().unwrap_or_default();
        if parts.next().is_some() || version != "HTTP/1.1" {
            respond(&mut client, "400 Bad Request", "").await;
            return Err(ToolError::EgressDenied);
        }
        match method {
            "GET" if target == HEALTH_PATH => {
                let body = serde_json::json!({
                    "cell": self.cell_digest.to_string(),
                    "allowlist": self.allowlist.digest().to_string(),
                    "execution": self.execution_digest.to_string(),
                })
                .to_string();
                respond(&mut client, "200 OK", &body).await;
                Ok(())
            }
            "CONNECT" => self.tunnel(client, target, leftover).await,
            _ => {
                respond(&mut client, "405 Method Not Allowed", "").await;
                Err(ToolError::EgressDenied)
            }
        }
    }

    async fn tunnel<S>(&self, mut client: S, target: &str, leftover: Vec<u8>) -> ToolResult<()>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send,
    {
        let Some((host, port)) = target.rsplit_once(':') else {
            respond(&mut client, "400 Bad Request", "").await;
            return Err(ToolError::EgressDenied);
        };
        if port.parse::<u16>().ok() != Some(HTTPS_PORT) {
            respond(&mut client, "403 Forbidden", "").await;
            return Err(ToolError::EgressDenied);
        }
        // Same canonical rules as `web.*` targets: hostnames only, no IP
        // literals, no credentials, no local or internal suffixes.
        let canonical = match canonicalize(&format!("https://{host}/"), false) {
            Ok(canonical) => canonical,
            Err(error) => {
                respond(&mut client, "403 Forbidden", "").await;
                return Err(error);
            }
        };
        // A public address is not enough: the tunnel must stay inside the
        // request's explicit origin grant. Provider redirects and discovered
        // links are rechecked here, where the actual connection is made.
        if !self.allowlist.contains(&canonical.origin) {
            respond(&mut client, "403 Forbidden", "").await;
            return Err(ToolError::EgressDenied);
        }
        let answers = match self.resolver.resolve(&canonical.host, HTTPS_PORT).await {
            Ok(answers) => answers,
            Err(error) => {
                respond(&mut client, "403 Forbidden", "").await;
                return Err(error);
            }
        };
        if answers.is_empty() || answers.iter().any(|address| !is_public(*address)) {
            respond(&mut client, "403 Forbidden", "").await;
            return Err(ToolError::DnsDenied);
        }
        let mut validated: Vec<IpAddr> = answers;
        validated.sort_unstable();
        validated.dedup();
        let Some(mut upstream) = self.dial_pinned(&validated).await else {
            respond(&mut client, "502 Bad Gateway", "").await;
            return Err(ToolError::Http);
        };
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .map_err(|_| ToolError::Http)?;
        if !leftover.is_empty() {
            upstream
                .write_all(&leftover)
                .await
                .map_err(|_| ToolError::Http)?;
        }
        let copied = tokio::time::timeout(
            TUNNEL_LIFETIME,
            tokio::io::copy_bidirectional(&mut client, &mut upstream),
        )
        .await;
        match copied {
            Ok(Ok(_)) => Ok(()),
            _ => Err(ToolError::Http),
        }
    }

    /// Try the validated set in order. Only addresses from that set are dialed.
    async fn dial_pinned(&self, validated: &[IpAddr]) -> Option<Box<dyn UpstreamStream>> {
        for address in validated {
            if let Ok(stream) = self
                .dialer
                .dial(SocketAddr::new(*address, HTTPS_PORT))
                .await
            {
                return Some(stream);
            }
        }
        None
    }
}

async fn read_head<S>(client: &mut S) -> ToolResult<(String, Vec<u8>)>
where
    S: AsyncRead + Unpin,
{
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0_u8; 1024];
    loop {
        if let Some(end) = find_head_end(&buffer) {
            if end > MAX_HEAD_BYTES {
                return Err(ToolError::EgressDenied);
            }
            let leftover = buffer.split_off(end);
            let head = String::from_utf8(buffer).map_err(|_| ToolError::EgressDenied)?;
            return Ok((head, leftover));
        }
        if buffer.len() >= MAX_HEAD_BYTES {
            return Err(ToolError::EgressDenied);
        }
        let read = client.read(&mut chunk).await.map_err(|_| ToolError::Http)?;
        if read == 0 {
            return Err(ToolError::EgressDenied);
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
}

fn find_head_end(buffer: &[u8]) -> Option<usize> {
    buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|index| index + 4)
}

async fn respond<S>(client: &mut S, status: &str, body: &str)
where
    S: AsyncWrite + Unpin,
{
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    // The client may already be gone; there is nothing useful to do on failure.
    let _ = client.write_all(response.as_bytes()).await;
}

/// Directory where `ip netns add <name>` binds each named namespace.
const DEFAULT_NETNS_ROOT: &str = "/var/run/netns";

/// The calling process's own network namespace.
const CURRENT_NETNS: &str = "/proc/self/ns/net";

/// Production verifier. Every check runs on each web dispatch:
///
/// - the calling process is in the network namespace named by the proof, by
///   comparing the namespace identity (device and inode) of
///   `<netns root>/<name>` with `/proc/self/ns/net`;
/// - the proxy named by the proof is alive on loopback and reports the same
///   cell, allowlist, and execution identity.
#[derive(Debug, Clone)]
pub struct ProxyEgressVerifier {
    netns_root: PathBuf,
}

impl Default for ProxyEgressVerifier {
    fn default() -> Self {
        Self::with_netns_root(DEFAULT_NETNS_ROOT)
    }
}

impl ProxyEgressVerifier {
    /// Verifier that resolves named namespaces under `root`. Production uses
    /// the default root; tests point it at a directory they control.
    pub fn with_netns_root(root: impl Into<PathBuf>) -> Self {
        Self {
            netns_root: root.into(),
        }
    }

    /// Fail unless the proof's namespace is the one this process runs in.
    #[cfg(unix)]
    pub(crate) fn verify_netns(&self, name: &str) -> ToolResult<()> {
        use std::os::unix::fs::MetadataExt;

        if !valid_netns_name(name) {
            return Err(ToolError::EgressCellUnverified);
        }
        let named = std::fs::metadata(self.netns_root.join(name))
            .map_err(|_| ToolError::EgressCellUnverified)?;
        let current =
            std::fs::metadata(CURRENT_NETNS).map_err(|_| ToolError::EgressCellUnverified)?;
        if named.dev() == current.dev() && named.ino() == current.ino() {
            Ok(())
        } else {
            Err(ToolError::EgressCellUnverified)
        }
    }

    /// Namespaces cannot be compared on this platform, so nothing is proven.
    #[cfg(not(unix))]
    pub(crate) fn verify_netns(&self, _name: &str) -> ToolResult<()> {
        Err(ToolError::EgressCellUnverified)
    }
}

/// Verified runtime proof that local Firecrawl/Exa egress is confined to the
/// cell's network namespace, loopback proxy, local/private Firecrawl endpoint,
/// exact origin allowlist, and `FIRECRAWL_CLOUD=off`.
///
/// This type has no public constructor that skips verification: callers must
/// pass [`VerifiedEgressCell::verify`] or [`VerifiedEgressCell::verify_with_netns_root`].
#[derive(Debug, Clone)]
pub struct VerifiedEgressCell {
    proof: EgressProof,
    allowlist: OriginAllowlist,
    cell_digest: ContentHash,
    execution_digest: ContentHash,
    firecrawl_endpoint: String,
    netns_root: PathBuf,
}

impl VerifiedEgressCell {
    /// Verify egress confinement against the default production network
    /// namespace root (`/var/run/netns`).
    pub fn verify(
        proof: EgressProof,
        allowlist: OriginAllowlist,
        cell_digest: ContentHash,
        execution_digest: ContentHash,
        firecrawl_endpoint: impl Into<String>,
        firecrawl_cloud_setting: Option<&str>,
    ) -> ToolResult<Self> {
        Self::verify_with_netns_root(
            proof,
            allowlist,
            cell_digest,
            execution_digest,
            firecrawl_endpoint,
            firecrawl_cloud_setting,
            DEFAULT_NETNS_ROOT,
        )
    }

    /// Verify egress confinement against an explicit network namespace root.
    pub fn verify_with_netns_root(
        proof: EgressProof,
        allowlist: OriginAllowlist,
        cell_digest: ContentHash,
        execution_digest: ContentHash,
        firecrawl_endpoint: impl Into<String>,
        firecrawl_cloud_setting: Option<&str>,
        netns_root: impl Into<PathBuf>,
    ) -> ToolResult<Self> {
        crate::secrets::require_firecrawl_cloud_off(firecrawl_cloud_setting)?;
        loopback_address(&proof.proxy).ok_or(ToolError::EgressCellUnverified)?;
        let firecrawl_endpoint = firecrawl_endpoint.into().trim_end_matches('/').to_owned();
        verify_local_endpoint(&firecrawl_endpoint)?;
        let netns_root = netns_root.into();
        ProxyEgressVerifier::with_netns_root(&netns_root).verify_netns(&proof.netns)?;
        if proof.cell_digest != cell_digest
            || proof.allowlist_digest != allowlist.digest()
            || proof.execution_digest != execution_digest
        {
            return Err(ToolError::EgressCellUnverified);
        }
        Ok(Self {
            proof,
            allowlist,
            cell_digest,
            execution_digest,
            firecrawl_endpoint,
            netns_root,
        })
    }

    /// The verified egress proof.
    pub fn proof(&self) -> &EgressProof {
        &self.proof
    }

    /// The exact canonical origin allowlist bound to this cell.
    pub fn allowlist(&self) -> &OriginAllowlist {
        &self.allowlist
    }

    /// The verified cell identity digest.
    pub fn cell_digest(&self) -> ContentHash {
        self.cell_digest
    }

    /// The verified execution binding digest.
    pub fn execution_digest(&self) -> ContentHash {
        self.execution_digest
    }

    /// The verified local Firecrawl endpoint.
    pub fn firecrawl_endpoint(&self) -> &str {
        &self.firecrawl_endpoint
    }

    /// The network namespace root used for verification.
    pub fn netns_root(&self) -> &Path {
        &self.netns_root
    }

    /// Check that this verified cell matches the sealed composition inputs.
    pub(crate) fn matches(
        &self,
        proof: &EgressProof,
        cell_digest: ContentHash,
        allowlist_digest: ContentHash,
        execution_digest: ContentHash,
        firecrawl_endpoint: &str,
    ) -> bool {
        let normalized_endpoint = firecrawl_endpoint.trim_end_matches('/');
        &self.proof == proof
            && self.cell_digest == cell_digest
            && self.allowlist.digest() == allowlist_digest
            && self.execution_digest == execution_digest
            && self.firecrawl_endpoint == normalized_endpoint
    }
}

/// Returns `true` only for loopback or RFC1918/ULA private IP addresses.
/// Unspecified (`0.0.0.0`, `::`) and all public addresses return `false`.
pub fn is_local_or_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(addr) => !addr.is_unspecified() && (addr.is_loopback() || addr.is_private()),
        IpAddr::V6(addr) => {
            if addr.is_unspecified() {
                return false;
            }
            if addr.is_loopback() || addr == Ipv6Addr::LOCALHOST {
                return true;
            }
            if let Some(v4) = addr.to_ipv4_mapped() {
                return !v4.is_unspecified() && (v4.is_loopback() || v4.is_private());
            }
            // IPv6 Unique Local Addresses (fc00::/7)
            (addr.segments()[0] & 0xfe00) == 0xfc00
        }
    }
}

/// Verify that an operator-configured local engine endpoint is HTTP/HTTPS on
/// `localhost`, a loopback IP, or a private-range IP with no credentials,
/// query, fragment, or path.
pub fn verify_local_endpoint(endpoint: &str) -> ToolResult<()> {
    let parsed = url::Url::parse(endpoint).map_err(|_| ToolError::EgressCellUnverified)?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || (!parsed.path().is_empty() && parsed.path() != "/")
    {
        return Err(ToolError::EgressCellUnverified);
    }
    let host = parsed.host_str().ok_or(ToolError::EgressCellUnverified)?;
    if host.eq_ignore_ascii_case("localhost") {
        return Ok(());
    }
    let ip: IpAddr = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse()
        .map_err(|_| ToolError::EgressCellUnverified)?;
    if is_local_or_private_ip(ip) {
        Ok(())
    } else {
        Err(ToolError::EgressCellUnverified)
    }
}

#[async_trait]
impl EgressVerifier for ProxyEgressVerifier {
    async fn verify(&self, proof: &EgressProof) -> ToolResult<()> {
        self.verify_netns(&proof.netns)?;
        let address = loopback_address(&proof.proxy).ok_or(ToolError::EgressCellUnverified)?;
        let expected = proof.cell_digest.to_string();
        match tokio::time::timeout(VERIFY_TIMEOUT, probe_cell(address)).await {
            Ok(Some((cell, allowlist, execution)))
                if cell == expected
                    && allowlist == proof.allowlist_digest.to_string()
                    && execution == proof.execution_digest.to_string() =>
            {
                Ok(())
            }
            _ => Err(ToolError::EgressCellUnverified),
        }
    }
}

fn loopback_address(proxy: &str) -> Option<SocketAddr> {
    let url = url::Url::parse(proxy).ok()?;
    let port = url.port()?;
    let host = match url.host_str()? {
        "localhost" => "127.0.0.1",
        host => host,
    };
    let address: SocketAddr = format!("{host}:{port}").parse().ok()?;
    address.ip().is_loopback().then_some(address)
}

async fn probe_cell(address: SocketAddr) -> Option<(String, String, String)> {
    let mut stream = TcpStream::connect(address).await.ok()?;
    let request =
        format!("GET {HEALTH_PATH} HTTP/1.1\r\nHost: egress.invalid\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.ok()?;
    let mut response = Vec::new();
    (&mut stream)
        .take(MAX_HEALTH_BYTES)
        .read_to_end(&mut response)
        .await
        .ok()?;
    let text = String::from_utf8(response).ok()?;
    let (head, body) = text.split_once("\r\n\r\n")?;
    if !head.starts_with("HTTP/1.1 200") {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    Some((
        value.get("cell")?.as_str()?.to_owned(),
        value.get("allowlist")?.as_str()?.to_owned(),
        value.get("execution")?.as_str()?.to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use tokio::io::{DuplexStream, duplex};

    const INNER_REQUEST: &[u8] = b"GET / HTTP/1.1\r\nHost: example.com\r\n\r\n";

    fn public() -> IpAddr {
        "93.184.216.34".parse().unwrap()
    }

    fn public_b() -> IpAddr {
        "93.184.216.35".parse().unwrap()
    }

    fn private() -> IpAddr {
        "10.0.0.7".parse().unwrap()
    }

    fn cell() -> ContentHash {
        ContentHash::compute_bytes(b"cell-one")
    }

    /// Test proxy pinned to the same narrow grant as the web tests.
    fn test_proxy(
        cell_digest: ContentHash,
        resolver: Arc<dyn AddressResolver>,
        dialer: Arc<dyn Dialer>,
    ) -> EgressProxy {
        let allowlist = OriginAllowlist::new(["https://example.com".to_owned()]).unwrap();
        EgressProxy::new(
            cell_digest,
            ContentHash::compute_bytes(b"test-execution"),
            resolver,
            dialer,
            allowlist,
        )
    }

    fn test_proof(proxy: String) -> EgressProof {
        let allowlist = OriginAllowlist::new(["https://example.com".to_owned()]).unwrap();
        EgressProof::new("web-cell", proxy, cell())
            .unwrap()
            .with_binding(
                allowlist.digest(),
                ContentHash::compute_bytes(b"test-execution"),
            )
    }

    /// Netns root in which the proof's `web-cell` name is this process's own
    /// namespace. The returned directory must outlive the verifier.
    #[cfg(unix)]
    fn current_netns_root() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(CURRENT_NETNS, root.path().join("web-cell")).unwrap();
        root
    }

    /// DNS fake: answers in order, then answers private for every later lookup,
    /// which is what a rebinding attacker would publish.
    struct SequenceResolver {
        answers: Mutex<VecDeque<Vec<IpAddr>>>,
        calls: AtomicUsize,
    }

    impl SequenceResolver {
        fn new(answers: Vec<Vec<IpAddr>>) -> Arc<Self> {
            Arc::new(Self {
                answers: Mutex::new(answers.into()),
                calls: AtomicUsize::new(0),
            })
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl AddressResolver for SequenceResolver {
        async fn resolve(&self, _host: &str, _port: u16) -> ToolResult<Vec<IpAddr>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let next = self.answers.lock().unwrap().pop_front();
            Ok(next.unwrap_or_else(|| vec![private()]))
        }
    }

    /// Dialer fake: records every dial, refuses one address, and hands out one
    /// in-memory upstream.
    struct FakeDialer {
        refuse: Option<IpAddr>,
        dialed: Mutex<Vec<SocketAddr>>,
        upstream: Mutex<Option<DuplexStream>>,
    }

    impl FakeDialer {
        fn new(refuse: Option<IpAddr>, upstream: Option<DuplexStream>) -> Arc<Self> {
            Arc::new(Self {
                refuse,
                dialed: Mutex::new(Vec::new()),
                upstream: Mutex::new(upstream),
            })
        }

        fn dialed(&self) -> Vec<SocketAddr> {
            self.dialed.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl Dialer for FakeDialer {
        async fn dial(&self, address: SocketAddr) -> ToolResult<Box<dyn UpstreamStream>> {
            self.dialed.lock().unwrap().push(address);
            if self.refuse == Some(address.ip()) {
                return Err(ToolError::Http);
            }
            let stream = self
                .upstream
                .lock()
                .unwrap()
                .take()
                .ok_or(ToolError::Http)?;
            let boxed: Box<dyn UpstreamStream> = Box::new(stream);
            Ok(boxed)
        }
    }

    async fn read_head_text(stream: &mut DuplexStream) -> String {
        let mut bytes = Vec::new();
        let mut byte = [0_u8; 1];
        while !bytes.ends_with(b"\r\n\r\n") {
            if stream.read(&mut byte).await.unwrap() == 0 {
                break;
            }
            bytes.push(byte[0]);
        }
        String::from_utf8(bytes).unwrap()
    }

    /// Sends one request through a fresh proxy session and returns the status head.
    async fn status_of(proxy: Arc<EgressProxy>, request: &[u8]) -> String {
        let (mut client, server) = duplex(16 * 1024);
        tokio::spawn(async move {
            let _ = proxy.handle(server).await;
        });
        client.write_all(request).await.unwrap();
        read_head_text(&mut client).await
    }

    #[tokio::test]
    async fn tunnel_dials_only_the_validated_public_address() {
        let resolver = SequenceResolver::new(vec![vec![public()], vec![private()]]);
        let (mut upstream_client, upstream_server) = duplex(16 * 1024);
        let dialer = FakeDialer::new(None, Some(upstream_server));
        let proxy = Arc::new(test_proxy(cell(), resolver.clone(), dialer.clone()));
        let (mut client, server) = duplex(16 * 1024);
        let session = tokio::spawn(async move { proxy.handle(server).await });

        client
            .write_all(b"CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n")
            .await
            .unwrap();
        let status = read_head_text(&mut client).await;
        assert!(status.starts_with("HTTP/1.1 200"), "{status}");

        // Tunnel bytes, including the inner Host header, arrive unchanged.
        client.write_all(INNER_REQUEST).await.unwrap();
        let mut seen = vec![0_u8; INNER_REQUEST.len()];
        upstream_client.read_exact(&mut seen).await.unwrap();
        assert_eq!(seen, INNER_REQUEST);

        assert_eq!(dialer.dialed(), vec![SocketAddr::new(public(), 443)]);
        assert_eq!(
            resolver.calls(),
            1,
            "the host must be resolved exactly once"
        );
        drop(client);
        drop(upstream_client);
        let _ = session.await;
    }

    #[tokio::test]
    async fn redirect_to_an_ungranted_origin_is_refused_at_connect() {
        // The DNS fake answers "public" for any hostname, so only the origin
        // allowlist can stop a provider redirect out of the grant.
        let resolver = SequenceResolver::new(vec![vec![public()], vec![public()]]);
        let (_upstream_client, upstream_server) = duplex(1024);
        let dialer = FakeDialer::new(None, Some(upstream_server));
        let proxy = Arc::new(test_proxy(cell(), resolver.clone(), dialer.clone()));

        let granted = status_of(
            Arc::clone(&proxy),
            b"CONNECT example.com:443 HTTP/1.1\r\n\r\n",
        )
        .await;
        assert!(granted.starts_with("HTTP/1.1 200"), "{granted}");

        let redirected =
            status_of(proxy, b"CONNECT attacker.example.com:443 HTTP/1.1\r\n\r\n").await;
        assert!(redirected.starts_with("HTTP/1.1 403"), "{redirected}");
        assert_eq!(
            dialer.dialed(),
            vec![SocketAddr::new(public(), 443)],
            "the redirected origin must never be dialed"
        );
        assert_eq!(
            resolver.calls(),
            1,
            "an ungranted origin must be refused before any DNS lookup"
        );
    }

    #[tokio::test]
    async fn rebinding_to_private_after_validation_is_never_dialed() {
        // First lookup is public; every later lookup (the rebinding answer) is private.
        let resolver = SequenceResolver::new(vec![vec![public()]]);
        let dialer = FakeDialer::new(Some(public()), None);
        let proxy = Arc::new(test_proxy(cell(), resolver.clone(), dialer.clone()));
        let first = status_of(
            Arc::clone(&proxy),
            b"CONNECT example.com:443 HTTP/1.1\r\n\r\n",
        )
        .await;
        assert!(first.starts_with("HTTP/1.1 502"), "{first}");
        let second = status_of(proxy, b"CONNECT example.com:443 HTTP/1.1\r\n\r\n").await;
        assert!(second.starts_with("HTTP/1.1 403"), "{second}");
        assert_eq!(
            dialer.dialed(),
            vec![SocketAddr::new(public(), 443)],
            "only the validated public address may be dialed"
        );
        assert_eq!(resolver.calls(), 2);
    }

    #[tokio::test]
    async fn dial_failover_stays_inside_the_validated_public_set() {
        let resolver = SequenceResolver::new(vec![vec![public_b(), public()]]);
        let (_upstream_client, upstream_server) = duplex(1024);
        let dialer = FakeDialer::new(Some(public()), Some(upstream_server));
        let proxy = test_proxy(cell(), resolver, dialer.clone());
        let status = status_of(Arc::new(proxy), b"CONNECT example.com:443 HTTP/1.1\r\n\r\n").await;
        assert!(status.starts_with("HTTP/1.1 200"), "{status}");
        assert_eq!(
            dialer.dialed(),
            vec![
                SocketAddr::new(public(), 443),
                SocketAddr::new(public_b(), 443),
            ]
        );
    }

    #[tokio::test]
    async fn private_empty_or_mixed_answers_are_refused_before_any_dial() {
        for answers in [vec![private()], vec![public(), private()], vec![]] {
            let resolver = SequenceResolver::new(vec![answers]);
            let dialer = FakeDialer::new(None, None);
            let proxy = Arc::new(test_proxy(cell(), resolver, dialer.clone()));
            let status = status_of(proxy, b"CONNECT example.com:443 HTTP/1.1\r\n\r\n").await;
            assert!(status.starts_with("HTTP/1.1 403"), "{status}");
            assert!(dialer.dialed().is_empty());
        }
    }

    #[tokio::test]
    async fn only_https_hostnames_and_the_health_probe_are_served() {
        let cases = [
            ("CONNECT example.com:80 HTTP/1.1\r\n\r\n", "HTTP/1.1 403"),
            ("CONNECT 93.184.216.34:443 HTTP/1.1\r\n\r\n", "HTTP/1.1 403"),
            ("CONNECT localhost:443 HTTP/1.1\r\n\r\n", "HTTP/1.1 403"),
            ("CONNECT [::1]:443 HTTP/1.1\r\n\r\n", "HTTP/1.1 403"),
            ("GET http://example.com/ HTTP/1.1\r\n\r\n", "HTTP/1.1 405"),
            ("CONNECT example.com:443 HTTP/1.0\r\n\r\n", "HTTP/1.1 400"),
        ];
        for (request, expected) in cases {
            let resolver = SequenceResolver::new(vec![vec![public()]]);
            let dialer = FakeDialer::new(None, None);
            let proxy = Arc::new(test_proxy(cell(), resolver.clone(), dialer.clone()));
            let status = status_of(proxy, request.as_bytes()).await;
            assert!(status.starts_with(expected), "{request:?} -> {status}");
            assert!(dialer.dialed().is_empty(), "{request:?}");
        }
    }

    #[tokio::test]
    async fn health_reports_cell_allowlist_and_execution_bindings() {
        let proxy = Arc::new(test_proxy(
            cell(),
            SequenceResolver::new(vec![]),
            FakeDialer::new(None, None),
        ));
        let (mut client, server) = duplex(16 * 1024);
        tokio::spawn(async move {
            let _ = proxy.handle(server).await;
        });
        let request = format!("GET {HEALTH_PATH} HTTP/1.1\r\nHost: x\r\n\r\n");
        client.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).await.unwrap();
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.contains(&cell().to_string()));
        assert!(
            response.contains(
                &OriginAllowlist::new(["https://example.com".to_owned()])
                    .unwrap()
                    .digest()
                    .to_string()
            )
        );
        assert!(response.contains(&ContentHash::compute_bytes(b"test-execution").to_string()));
    }

    #[tokio::test]
    async fn production_verifier_accepts_only_the_live_cell_identity() {
        let proxy = Arc::new(test_proxy(
            cell(),
            SequenceResolver::new(vec![]),
            FakeDialer::new(None, None),
        ));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(Arc::clone(&proxy).serve(listener));

        let netns = current_netns_root();
        let verifier = ProxyEgressVerifier::with_netns_root(netns.path());
        let proof = test_proof(format!("http://127.0.0.1:{port}"));
        assert!(verifier.verify(&proof).await.is_ok());

        let localhost = test_proof(format!("http://localhost:{port}"));
        assert!(verifier.verify(&localhost).await.is_ok());

        let foreign = EgressProof::new(
            "web-cell",
            format!("http://127.0.0.1:{port}"),
            ContentHash::compute_bytes(b"another-cell"),
        )
        .unwrap()
        .with_binding(
            OriginAllowlist::new(["https://example.com".to_owned()])
                .unwrap()
                .digest(),
            ContentHash::compute_bytes(b"test-execution"),
        );
        assert_eq!(
            verifier.verify(&foreign).await.unwrap_err(),
            ToolError::EgressCellUnverified
        );
        server.abort();
    }

    #[tokio::test]
    async fn production_verifier_fails_closed_when_the_proxy_is_down() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let netns = current_netns_root();
        let verifier = ProxyEgressVerifier::with_netns_root(netns.path());
        let proof = test_proof(format!("http://127.0.0.1:{port}"));
        assert_eq!(
            verifier.verify(&proof).await.unwrap_err(),
            ToolError::EgressCellUnverified
        );
    }

    #[tokio::test]
    async fn live_proxy_does_not_prove_a_different_namespace() {
        // The proxy is alive and reports the right identity, but the named
        // namespace is a regular file, not this process's network namespace.
        let proxy = Arc::new(test_proxy(
            cell(),
            SequenceResolver::new(vec![]),
            FakeDialer::new(None, None),
        ));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(Arc::clone(&proxy).serve(listener));
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("web-cell"), b"not a namespace").unwrap();
        let verifier = ProxyEgressVerifier::with_netns_root(root.path());
        let proof = test_proof(format!("http://127.0.0.1:{port}"));
        assert_eq!(
            verifier.verify(&proof).await.unwrap_err(),
            ToolError::EgressCellUnverified
        );
        server.abort();
    }

    #[tokio::test]
    async fn missing_named_namespace_fails_closed() {
        let root = tempfile::tempdir().unwrap();
        let verifier = ProxyEgressVerifier::with_netns_root(root.path());
        let proof = test_proof("http://127.0.0.1:9".to_owned());
        assert_eq!(
            verifier.verify(&proof).await.unwrap_err(),
            ToolError::EgressCellUnverified
        );
    }

    #[test]
    fn netns_names_are_plain_names_only() {
        for name in ["web-cell", "net_1.a", "sheeps-web"] {
            assert!(valid_netns_name(name), "{name}");
        }
        for name in ["", ".hidden", "../web-cell", "a/b", "a\\b", "x y", "net\n"] {
            assert!(!valid_netns_name(name), "{name:?}");
            let proof = EgressProof::new(name, "http://127.0.0.1:3128", cell());
            assert_eq!(proof.unwrap_err(), ToolError::EgressCellUnverified);
        }
    }

    #[cfg(unix)]
    #[test]
    fn verified_egress_cell_enforces_local_confinement_and_cloud_off() {
        let netns = current_netns_root();
        let allowlist = OriginAllowlist::new(["https://example.com".to_owned()]).unwrap();
        let execution = ContentHash::compute_bytes(b"test-execution");
        let proof = test_proof("http://127.0.0.1:3128".to_owned());

        let verified = VerifiedEgressCell::verify_with_netns_root(
            proof.clone(),
            allowlist.clone(),
            cell(),
            execution,
            "http://127.0.0.1:3002",
            Some("off"),
            netns.path(),
        )
        .unwrap();
        assert!(verified.matches(
            &proof,
            cell(),
            allowlist.digest(),
            execution,
            "http://127.0.0.1:3002/"
        ));

        // Private-range Firecrawl endpoint is also accepted as local cell.
        assert!(
            VerifiedEgressCell::verify_with_netns_root(
                proof.clone(),
                allowlist.clone(),
                cell(),
                execution,
                "http://10.0.0.5:3002",
                Some("off"),
                netns.path(),
            )
            .is_ok()
        );

        // Public Firecrawl endpoint is refused.
        assert_eq!(
            VerifiedEgressCell::verify_with_netns_root(
                proof.clone(),
                allowlist.clone(),
                cell(),
                execution,
                "https://api.firecrawl.dev",
                Some("off"),
                netns.path(),
            )
            .unwrap_err(),
            ToolError::EgressCellUnverified
        );

        // FIRECRAWL_CLOUD != off is refused.
        assert_eq!(
            VerifiedEgressCell::verify_with_netns_root(
                proof.clone(),
                allowlist.clone(),
                cell(),
                execution,
                "http://127.0.0.1:3002",
                Some("on"),
                netns.path(),
            )
            .unwrap_err(),
            ToolError::CloudFallback
        );

        // Missing netns fails closed.
        let empty_netns = tempfile::tempdir().unwrap();
        assert_eq!(
            VerifiedEgressCell::verify_with_netns_root(
                proof,
                allowlist,
                cell(),
                execution,
                "http://127.0.0.1:3002",
                Some("off"),
                empty_netns.path(),
            )
            .unwrap_err(),
            ToolError::EgressCellUnverified
        );
    }
}
