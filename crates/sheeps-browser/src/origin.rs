//! Origin canonicalization and network policy.
//!
//! `allowedOrigins` in Browse limits top-level navigations only. The gateway
//! still canonicalizes every URL and applies its own policy so a page cannot
//! drive the bot to loopback, a private address, a metadata service, or a
//! non-HTTP scheme.

use std::collections::BTreeSet;
use std::fmt;
use std::net::IpAddr;

use crate::error::{BrowserError, BrowserResult};

/// Canonical `scheme://host[:port]` origin.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Origin {
    scheme: String,
    host: String,
    port: Option<u16>,
}

impl Origin {
    /// Parse and canonicalize an absolute HTTP(S) origin.
    ///
    /// The input must be ASCII; use punycode for internationalized names so a
    /// homoglyph cannot silently change the origin.
    pub fn parse(input: &str) -> BrowserResult<Self> {
        let parsed = ParsedUrl::parse(input)?;
        Ok(parsed.origin)
    }

    /// URL scheme, always `http` or `https`.
    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    /// Lowercase canonical host.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Explicit non-default port.
    pub const fn port(&self) -> Option<u16> {
        self.port
    }

    /// Port including the scheme default.
    pub fn effective_port(&self) -> u16 {
        self.port
            .or_else(|| default_port(&self.scheme))
            .unwrap_or(0)
    }

    /// Exact origin comparison; no implicit subdomain or wildcard match.
    pub fn matches(&self, candidate: &Self) -> bool {
        self == candidate
    }

    fn authority(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        match self.port {
            Some(port) => format!("{host}:{port}"),
            None => host,
        }
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}://{}", self.scheme, self.authority())
    }
}

/// A fully canonical page URL inside a known origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageUrl {
    text: String,
    origin: Origin,
}

impl PageUrl {
    /// Parse a page URL and strip the fragment.
    pub fn parse(input: &str) -> BrowserResult<Self> {
        let parsed = ParsedUrl::parse(input)?;
        let tail = parsed.tail.split('#').next().unwrap_or_default();
        let tail = if tail.is_empty() {
            "/"
        } else if tail.starts_with('/') || tail.starts_with('?') {
            tail
        } else {
            return Err(BrowserError::InvalidOrigin("path"));
        };
        let text = format!(
            "{}://{}{}",
            parsed.origin.scheme,
            parsed.origin.authority(),
            tail
        );
        Ok(Self {
            text,
            origin: parsed.origin,
        })
    }

    /// Canonical origin of the page.
    pub fn origin(&self) -> BrowserResult<Origin> {
        Ok(self.origin.clone())
    }

    /// Full URL without a fragment.
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

impl fmt::Display for PageUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

struct ParsedUrl {
    origin: Origin,
    tail: String,
}

impl ParsedUrl {
    fn parse(input: &str) -> BrowserResult<Self> {
        if input.is_empty() {
            return Err(BrowserError::InvalidOrigin("empty"));
        }
        if !input.is_ascii() {
            return Err(BrowserError::InvalidOrigin("non_ascii"));
        }
        let (scheme, rest) = input
            .split_once("://")
            .ok_or(BrowserError::InvalidOrigin("scheme"))?;
        let scheme = scheme.to_ascii_lowercase();
        let default_port = default_port(&scheme).ok_or(BrowserError::InvalidOrigin("scheme"))?;
        let boundary = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..boundary];
        let tail = &rest[boundary..];
        if authority.is_empty() {
            return Err(BrowserError::InvalidOrigin("host"));
        }
        if authority.contains('@') {
            return Err(BrowserError::InvalidOrigin("userinfo"));
        }
        let (host, port) = split_authority(authority)?;
        let port = match port {
            Some(port) if port != default_port => Some(port),
            _ => None,
        };
        Ok(Self {
            origin: Origin { scheme, host, port },
            tail: tail.to_owned(),
        })
    }
}

fn split_authority(authority: &str) -> BrowserResult<(String, Option<u16>)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let close = rest.find(']').ok_or(BrowserError::InvalidOrigin("ipv6"))?;
        let host = &rest[..close];
        if host.parse::<std::net::Ipv6Addr>().is_err() {
            return Err(BrowserError::InvalidOrigin("ipv6"));
        }
        let after = &rest[close + 1..];
        let port = match after {
            "" => None,
            after => Some(parse_port(
                after
                    .strip_prefix(':')
                    .ok_or(BrowserError::InvalidOrigin("port"))?,
            )?),
        };
        return Ok((host.to_ascii_lowercase(), port));
    }
    if authority.matches(':').count() > 1 {
        return Err(BrowserError::InvalidOrigin("ipv6"));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(parse_port(port)?)),
        None => (authority, None),
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty()
        || host.contains(|character: char| character.is_whitespace())
        || host.starts_with('-')
        || host.ends_with('-')
        || host.contains('/')
        || host.contains('\\')
    {
        return Err(BrowserError::InvalidOrigin("host"));
    }
    Ok((host, port))
}

fn parse_port(raw: &str) -> BrowserResult<u16> {
    if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(BrowserError::InvalidOrigin("port"));
    }
    raw.parse::<u16>()
        .map_err(|_| BrowserError::InvalidOrigin("port"))
}

/// Egress policy applied before any navigation reaches Browse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginPolicy {
    allow_loopback: bool,
    allow_private: bool,
    allowed_ports: BTreeSet<u16>,
}

impl Default for OriginPolicy {
    fn default() -> Self {
        Self::public_web()
    }
}

impl OriginPolicy {
    /// Default policy: public HTTP(S), ports 80 and 443 only.
    pub fn public_web() -> Self {
        Self {
            allow_loopback: false,
            allow_private: false,
            allowed_ports: [80, 443].into_iter().collect(),
        }
    }

    /// Test-only or explicitly approved policy that allows loopback.
    pub fn with_loopback(mut self) -> Self {
        self.allow_loopback = true;
        self
    }

    /// Explicitly allow private hosts. Never use this for untrusted sheep.
    pub fn with_private(mut self) -> Self {
        self.allow_private = true;
        self
    }

    /// Allow an extra port, for a declared local fixture.
    pub fn with_port(mut self, port: u16) -> Self {
        self.allowed_ports.insert(port);
        self
    }

    /// Validate the origin against the egress policy.
    pub fn validate(&self, origin: &Origin) -> BrowserResult<()> {
        if !self.allowed_ports.contains(&origin.effective_port()) {
            return Err(BrowserError::DeniedOrigin("port".to_owned()));
        }
        let host = origin.host();
        if is_blocked_name(host) && !(self.allow_loopback && is_loopback_name(host)) {
            return Err(BrowserError::DeniedOrigin("host".to_owned()));
        }
        if let Ok(address) = host.parse::<IpAddr>() {
            if is_loopback(address) {
                if !self.allow_loopback {
                    return Err(BrowserError::DeniedOrigin("loopback".to_owned()));
                }
            } else if is_private(address) && !self.allow_private {
                return Err(BrowserError::DeniedOrigin("private".to_owned()));
            }
        } else if !host.contains('.') && !self.allow_private {
            // A single-label name may resolve to an internal host.
            return Err(BrowserError::DeniedOrigin("internal_name".to_owned()));
        }
        Ok(())
    }
}

fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    }
}

fn is_loopback_name(host: &str) -> bool {
    host == "localhost" || host.ends_with(".localhost")
}

fn is_blocked_name(host: &str) -> bool {
    is_loopback_name(host)
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host == "metadata.google.internal"
        || host == "metadata"
}

fn is_loopback(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => address.is_loopback(),
        IpAddr::V6(address) => address.is_loopback(),
    }
}

fn is_private(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            let octets = address.octets();
            address.is_private()
                || address.is_link_local()
                || address.is_broadcast()
                || address.is_multicast()
                || address.is_unspecified()
                || octets[0] == 0
                || (octets[0] == 100 && (16..32).contains(&octets[1]))
        }
        IpAddr::V6(address) => {
            let segments = address.segments();
            address.is_loopback()
                || address.is_unspecified()
                || address.is_multicast()
                || (segments[0] & 0xfe00) == 0xfc00
                || (segments[0] & 0xffc0) == 0xfe80
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonicalizes_case_and_default_ports() {
        let origin = Origin::parse("https://Example.COM:443/path?q=1").unwrap();
        assert_eq!(origin.to_string(), "https://example.com");
        assert_eq!(origin.effective_port(), 443);

        let origin = Origin::parse("http://example.com:80").unwrap();
        assert_eq!(origin.to_string(), "http://example.com");
        assert_eq!(origin.effective_port(), 80);
    }

    #[test]
    fn keeps_explicit_non_default_port() {
        let origin = Origin::parse("https://example.com:8443").unwrap();
        assert_eq!(origin.port(), Some(8443));
        assert_eq!(origin.to_string(), "https://example.com:8443");
    }

    #[test]
    fn strips_trailing_dot_and_fragment() {
        let origin = Origin::parse("https://example.com./a").unwrap();
        assert_eq!(origin.host(), "example.com");
        let page = PageUrl::parse("https://example.com/a#secret").unwrap();
        assert!(!page.as_str().contains('#'));
        assert_eq!(page.origin().unwrap(), origin);
    }

    #[test]
    fn rejects_non_http_userinfo_and_non_ascii() {
        for raw in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,x",
            "https://user@example.com",
            "https://user:pass@example.com",
            "https://exämple.com",
            "https://example.com:abc",
            "https://example.com:",
            "https://[::1",
        ] {
            assert!(Origin::parse(raw).is_err(), "accepted {raw}");
        }
    }

    #[test]
    fn default_policy_blocks_loopback_private_and_odd_ports() {
        let policy = OriginPolicy::public_web();
        for raw in [
            "http://127.0.0.1",
            "http://[::1]",
            "http://10.0.0.8",
            "http://192.168.1.2",
            "http://169.254.169.254",
            "http://metadata.google.internal",
            "http://intranet",
            "https://example.com:8443",
        ] {
            let origin = Origin::parse(raw).unwrap();
            assert!(policy.validate(&origin).is_err(), "allowed {raw}");
        }
        assert!(
            policy
                .validate(&Origin::parse("https://example.com").unwrap())
                .is_ok()
        );
    }

    #[test]
    fn explicit_policy_can_allow_a_local_fixture() {
        let policy = OriginPolicy::public_web().with_loopback().with_port(8080);
        let origin = Origin::parse("http://127.0.0.1:8080").unwrap();
        assert!(policy.validate(&origin).is_ok());
    }

    #[test]
    fn wildcard_and_subdomain_do_not_match() {
        let allowed = Origin::parse("https://example.com").unwrap();
        assert!(!allowed.matches(&Origin::parse("https://api.example.com").unwrap()));
        assert!(!allowed.matches(&Origin::parse("https://example.com.evil.test").unwrap()));
    }

    #[test]
    fn punycode_is_canonical_and_raw_idn_is_rejected() {
        let origin = Origin::parse("https://xn--bcher-kva.example").unwrap();
        assert_eq!(origin.host(), "xn--bcher-kva.example");
        assert!(Origin::parse("https://bücher.example").is_err());
    }
}
