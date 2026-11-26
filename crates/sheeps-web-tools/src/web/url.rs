//! Public URL canonicalization and DNS/SSRF classification for `web.*`.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use async_trait::async_trait;
use sheeps_core::hash::ContentHash;
use url::{Host, Url};

use crate::authorization::WebGrant;
use crate::error::{ToolError, ToolResult};

/// Canonical public URL with separate origin and digest fields.
#[derive(Clone, PartialEq, Eq)]
pub struct PublicUrl {
    /// Canonical URL without a fragment.
    pub text: String,
    /// Canonical `scheme://host` origin.
    pub origin: String,
    /// Lowercase host.
    pub host: String,
    /// Normalized path, without query or fragment.
    pub path: String,
    /// Public addresses pinned by validation; never model-supplied.
    pub addresses: Vec<IpAddr>,
    /// SHA-256 of the canonical URL.
    pub digest: ContentHash,
}

impl std::fmt::Debug for PublicUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PublicUrl")
            .field("origin", &self.origin)
            .field("path", &self.path)
            .field("digest", &self.digest)
            .finish()
    }
}

/// Resolves a hostname to every address that must be classified.
#[async_trait]
pub trait AddressResolver: Send + Sync {
    /// Resolve a host and port. Adapters fail closed on any error.
    async fn resolve(&self, host: &str, port: u16) -> ToolResult<Vec<IpAddr>>;
}

/// System DNS resolver used by the web cell.
pub struct SystemResolver;

#[async_trait]
impl AddressResolver for SystemResolver {
    async fn resolve(&self, host: &str, port: u16) -> ToolResult<Vec<IpAddr>> {
        Ok(tokio::net::lookup_host((host, port))
            .await
            .map_err(|_| ToolError::DnsDenied)?
            .map(|address| address.ip())
            .collect())
    }
}

/// Canonicalize a URL without performing DNS.
pub fn canonicalize(raw: &str, allow_http: bool) -> ToolResult<PublicUrl> {
    if raw.is_empty() || raw.len() > 2_048 || raw.chars().any(char::is_control) {
        return Err(ToolError::EgressDenied);
    }
    let mut parsed = Url::parse(raw).map_err(|_| ToolError::EgressDenied)?;
    if !matches!(parsed.scheme(), "https" | "http") {
        return Err(ToolError::EgressDenied);
    }
    if parsed.scheme() == "http" && !allow_http {
        return Err(ToolError::EgressDenied);
    }
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.port().is_some() {
        return Err(ToolError::EgressDenied);
    }
    let Host::Domain(host) = parsed.host().ok_or(ToolError::EgressDenied)? else {
        // IP literals are always refused, including IPv4-mapped IPv6.
        return Err(ToolError::EgressDenied);
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty()
        || !host.contains('.')
        || host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host.starts_with('.')
        || host.contains("..")
    {
        return Err(ToolError::EgressDenied);
    }
    if parsed.host_str() != Some(host.as_str()) {
        parsed
            .set_host(Some(&host))
            .map_err(|_| ToolError::EgressDenied)?;
    }
    parsed.set_fragment(None);
    let text = parsed.to_string();
    let origin = parsed.origin().ascii_serialization();
    let path = parsed.path().to_owned();
    Ok(PublicUrl {
        digest: ContentHash::compute_bytes(text.as_bytes()),
        text,
        origin,
        host,
        path,
        addresses: Vec::new(),
    })
}

/// Port implied by a canonical origin. Explicit ports are rejected upstream.
pub fn origin_port(origin: &str) -> u16 {
    if origin.starts_with("https://") {
        443
    } else {
        80
    }
}

/// Check syntactic safety, exact origin scope, and every DNS answer.
pub async fn validate_public(
    raw: &str,
    grant: &WebGrant,
    resolver: &dyn AddressResolver,
) -> ToolResult<PublicUrl> {
    let mut canonical = canonicalize(raw, grant.allow_http)?;
    if !grant.origins.contains(&canonical.origin) {
        return Err(ToolError::EgressDenied);
    }
    let addresses = resolver
        .resolve(&canonical.host, origin_port(&canonical.origin))
        .await?;
    if addresses.is_empty() || addresses.iter().any(|address| !is_public(*address)) {
        return Err(ToolError::DnsDenied);
    }
    let mut addresses = addresses;
    addresses.sort_unstable();
    canonical.addresses = addresses;
    Ok(canonical)
}

/// Revalidate a provider-reported final URL before its content is used. The
/// redirect target must stay inside the grant and keep the pinned addresses;
/// a changed answer means the target was resolved differently from the entry.
pub async fn validate_final_url(
    raw: &str,
    grant: &WebGrant,
    resolver: &dyn AddressResolver,
    pinned: &[IpAddr],
) -> ToolResult<PublicUrl> {
    let final_url = validate_public(raw, grant, resolver).await?;
    if pinned.is_empty() || final_url.addresses != pinned {
        return Err(ToolError::SubresourceDenied);
    }
    Ok(final_url)
}

/// Revalidate a URL discovered in provider content before returning it.
pub async fn validate_link(
    raw: &str,
    grant: &WebGrant,
    resolver: &dyn AddressResolver,
    same_origin: Option<&str>,
) -> ToolResult<PublicUrl> {
    let url = validate_public(raw, grant, resolver).await?;
    if same_origin.is_some_and(|origin| url.origin != origin) {
        return Err(ToolError::SubresourceDenied);
    }
    Ok(url)
}

/// Classify an IP address as globally public for this gateway.
pub fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => public_v4(address),
        IpAddr::V6(address) => public_v6(address),
    }
}

fn public_v4(address: Ipv4Addr) -> bool {
    let octets = address.octets();
    !(address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || address.is_multicast()
        || address.is_unspecified()
        || address.is_broadcast()
        || octets[0] == 0
        || octets[0] >= 224
        || (octets[0] == 100 && (64..=127).contains(&octets[1]))
        || (octets[0] == 192 && octets[1] == 0 && octets[2] == 2)
        || (octets[0] == 198 && octets[1] == 51 && octets[2] == 100)
        || (octets[0] == 203 && octets[1] == 0 && octets[2] == 113))
}

fn public_v6(address: Ipv6Addr) -> bool {
    let segments = address.segments();
    !(address.is_loopback()
        || address.is_unspecified()
        || address.is_multicast()
        || address.is_unicast_link_local()
        || (segments[0] & 0xfe00) == 0xfc00
        || address.to_ipv4_mapped().is_some()
        || (segments[0] == 0x64 && segments[1] == 0xff9b)
        || segments[0] == 0x2002
        || (segments[0] == 0x2001 && segments[1] == 0x0db8))
}

/// Test resolver with deterministic public answers.
#[cfg(test)]
pub struct FakeResolver {
    /// Addresses returned for every host.
    pub addresses: Vec<IpAddr>,
}

#[cfg(test)]
#[async_trait]
impl AddressResolver for FakeResolver {
    async fn resolve(&self, _host: &str, _port: u16) -> ToolResult<Vec<IpAddr>> {
        Ok(self.addresses.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv6Addr;

    #[test]
    fn canonicalization_rejects_credentials_ports_ip_literals_and_http_by_default() {
        for raw in [
            "https://user:pass@example.com/path",
            "https://example.com:8443/path",
            "https://127.0.0.1/path",
            "https://[::1]/path",
            "file:///etc/passwd",
            "http://example.com/path",
            "https://service.internal/path",
        ] {
            assert!(canonicalize(raw, false).is_err(), "{raw}");
        }
        let canonical = canonicalize("https://EXAMPLE.com./a/../b?q=1#fragment", false).unwrap();
        assert_eq!(canonical.origin, "https://example.com");
        assert_eq!(canonical.path, "/b");
        assert!(!canonical.text.contains("#fragment"));
    }

    #[tokio::test]
    async fn dns_and_origin_scope_fail_closed() {
        let grant = WebGrant::empty().allow_origin("https://example.com");
        let public = FakeResolver {
            addresses: vec!["93.184.216.34".parse().unwrap()],
        };
        assert!(
            validate_public("https://example.com/path", &grant, &public)
                .await
                .is_ok()
        );
        let private = FakeResolver {
            addresses: vec!["10.0.0.1".parse().unwrap()],
        };
        assert_eq!(
            validate_public("https://example.com/path", &grant, &private)
                .await
                .unwrap_err()
                .code(),
            "E_EGRESS_DENIED"
        );
        assert!(
            validate_public("https://other.example/path", &grant, &public)
                .await
                .is_err()
        );
    }

    #[test]
    fn special_address_ranges_are_not_public() {
        for raw in [
            "0.0.0.0",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "192.168.1.1",
            "224.0.0.1",
            "255.255.255.255",
        ] {
            assert!(!is_public(raw.parse::<IpAddr>().unwrap()), "{raw}");
        }
        for raw in ["::1", "fc00::1", "fe80::1", "ff02::1", "::ffff:127.0.0.1"] {
            assert!(!is_public(raw.parse::<Ipv6Addr>().unwrap().into()), "{raw}");
        }
        assert!(is_public(
            "2606:4700:4700::1111".parse::<Ipv6Addr>().unwrap().into()
        ));
    }
}
