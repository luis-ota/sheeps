//! Origin canonicalization and network policy.
//!
//! `allowedOrigins` in Browse limits top-level navigations only. The gateway
//! still canonicalizes every URL and applies its own policy so a page cannot
//! drive the bot to loopback, a private address, a metadata service, or a
//! non-HTTP scheme.

use std::collections::BTreeSet;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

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
        if contains_hidden_characters(input) {
            return Err(BrowserError::InvalidOrigin("hidden"));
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

/// Raw C0/DEL controls plus the bidi and zero-width code points that can make a
/// URL render as a different address than the one parsed.
fn contains_hidden_characters(input: &str) -> bool {
    input.chars().any(|character| {
        character.is_control()
            || matches!(
                character,
                '\u{200b}'..='\u{200f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{2060}'..='\u{2064}'
                    | '\u{2066}'..='\u{206f}'
                    | '\u{feff}'
            )
    }) || contains_percent_encoded_hidden(input)
}

/// Reject percent-encoded controls and bidi/zero-width sequences.
fn contains_percent_encoded_hidden(input: &str) -> bool {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = hex_value(bytes[index + 1]);
            let low = hex_value(bytes[index + 2]);
            if let (Some(high), Some(low)) = (high, low) {
                decoded.push((high << 4) | low);
                index += 3;
                continue;
            }
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    decoded.iter().any(|byte| *byte < 0x20 || *byte == 0x7f)
        || decoded.windows(3).any(|window| {
            matches!(
                window,
                [0xe2, 0x80, 0x8b..=0x8f]
                    | [0xe2, 0x80, 0xa8..=0xae]
                    | [0xe2, 0x81, 0xa0..=0xaf]
                    | [0xef, 0xbb, 0xbf]
            )
        })
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Egress policy applied before any navigation reaches Browse.
///
/// The public-web default rejects every IP literal, every numeric host form
/// (`2130706433`, `0x7f.1`, `127.1`), single-label names, and special-use
/// names. When literals are explicitly allowed they are still classified, so
/// loopback, private, CGNAT, mapped, NAT64, and 6to4 forms of a private
/// address stay denied unless that class is opened too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginPolicy {
    allow_ip_literals: bool,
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
    /// Default policy: public DNS names, ports 80 and 443 only.
    pub fn public_web() -> Self {
        Self {
            allow_ip_literals: false,
            allow_loopback: false,
            allow_private: false,
            allowed_ports: [80, 443].into_iter().collect(),
        }
    }

    /// Accept canonical IP literals, still classified by address range.
    pub fn with_ip_literals(mut self) -> Self {
        self.allow_ip_literals = true;
        self
    }

    /// Test-only or explicitly approved policy that allows loopback.
    pub fn with_loopback(mut self) -> Self {
        self.allow_ip_literals = true;
        self.allow_loopback = true;
        self
    }

    /// Explicitly allow private hosts. Never use this for untrusted sheep.
    pub fn with_private(mut self) -> Self {
        self.allow_ip_literals = true;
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
            if !self.allow_ip_literals {
                return Err(BrowserError::DeniedOrigin("ip_literal".to_owned()));
            }
            return match classify(address) {
                AddressScope::Public => Ok(()),
                AddressScope::Loopback if self.allow_loopback => Ok(()),
                AddressScope::Loopback => Err(BrowserError::DeniedOrigin("loopback".to_owned())),
                AddressScope::Private if self.allow_private => Ok(()),
                AddressScope::Private => Err(BrowserError::DeniedOrigin("private".to_owned())),
            };
        }
        if ends_in_a_number(host) {
            // Non-canonical IPv4 notation that a resolver may expand.
            return Err(BrowserError::DeniedOrigin("numeric_host".to_owned()));
        }
        if !host.contains('.') && !self.allow_private && !self.allows_loopback_name(host) {
            // A single-label name may resolve to an internal host.
            return Err(BrowserError::DeniedOrigin("internal_name".to_owned()));
        }
        Ok(())
    }

    /// Whether `host` is a loopback name this policy explicitly opened.
    fn allows_loopback_name(&self, host: &str) -> bool {
        self.allow_loopback && is_loopback_name(host)
    }

    /// Validate the origin and every address its name resolves to.
    ///
    /// DNS is resolved before a tab is opened so a public name that points at
    /// loopback, a private range, or a metadata service is refused. A name that
    /// resolves to a mix of public and private addresses is refused entirely,
    /// and a name that does not resolve is refused instead of guessed. The
    /// returned addresses are pinned on the session so no later observation
    /// resolves the name again.
    ///
    /// Browse resolves the name again when it navigates, so this narrows the
    /// window but is not a rebinding-proof pin. See `GAPS.md`.
    pub fn validate_resolved(
        &self,
        origin: &Origin,
        resolver: &dyn AddressResolver,
    ) -> BrowserResult<Vec<IpAddr>> {
        self.validate(origin)?;
        let host = origin.host();
        if let Ok(address) = host.parse::<IpAddr>() {
            // `validate` already classified the literal.
            return Ok(vec![address]);
        }
        let addresses = resolver
            .resolve(host, origin.effective_port())
            .map_err(|_| BrowserError::DeniedOrigin("unresolved".to_owned()))?;
        if addresses.len() > MAX_DNS_ANSWERS {
            return Err(BrowserError::DeniedOrigin("dns_answers".to_owned()));
        }
        self.validate_addresses(origin, &addresses)?;
        Ok(addresses)
    }

    /// Classify already-resolved addresses without any DNS lookup.
    ///
    /// This is the check used on every later landing: the answers were pinned
    /// when the tab opened, so a page cannot cause a new lookup.
    pub fn validate_addresses(&self, origin: &Origin, addresses: &[IpAddr]) -> BrowserResult<()> {
        self.validate(origin)?;
        if addresses.is_empty() {
            return Err(BrowserError::DeniedOrigin("unresolved".to_owned()));
        }
        for address in addresses {
            match classify(*address) {
                AddressScope::Public => {}
                AddressScope::Loopback if self.allow_loopback => {}
                AddressScope::Loopback => {
                    return Err(BrowserError::DeniedOrigin("loopback".to_owned()));
                }
                AddressScope::Private if self.allow_private => {}
                AddressScope::Private => {
                    return Err(BrowserError::DeniedOrigin("private".to_owned()));
                }
            }
        }
        Ok(())
    }
}

/// Resolves a host to its A/AAAA addresses before an origin is accepted.
pub trait AddressResolver: Send + Sync {
    /// Every address `host` resolves to.
    fn resolve(&self, host: &str, port: u16) -> BrowserResult<Vec<IpAddr>>;
}

/// Resolver backed by the operating system.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemResolver;

/// Most time one DNS lookup may take before the open fails closed.
const DNS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Hard cap on A/AAAA answers accepted from one lookup. A hostile resolver
/// cannot force unbounded allocations or classification work (F8).
pub const MAX_DNS_ANSWERS: usize = 16;

impl AddressResolver for SystemResolver {
    fn resolve(&self, host: &str, port: u16) -> BrowserResult<Vec<IpAddr>> {
        use std::net::ToSocketAddrs;
        let host = host.to_owned();
        resolve_within(DNS_TIMEOUT, move || {
            let addresses = (host.as_str(), port)
                .to_socket_addrs()
                .map_err(|_| BrowserError::Unavailable("dns"))?;
            let mut seen = BTreeSet::new();
            for address in addresses {
                if seen.len() >= MAX_DNS_ANSWERS {
                    return Err(BrowserError::Unavailable("dns_answers"));
                }
                seen.insert(address.ip());
            }
            Ok(seen.into_iter().collect())
        })
    }
}

/// Run one blocking lookup under a deadline.
///
/// The worker thread cannot be killed, but the caller stops waiting and the
/// origin is refused, so a stuck resolver never holds an open indefinitely.
pub(crate) fn resolve_within<T: Send + 'static>(
    timeout: std::time::Duration,
    task: impl FnOnce() -> BrowserResult<T> + Send + 'static,
) -> BrowserResult<T> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("sheeps-browser-dns".to_owned())
        .spawn(move || {
            let _ = sender.send(task());
        })
        .map_err(|_| BrowserError::Unavailable("dns"))?;
    match receiver.recv_timeout(timeout) {
        Ok(result) => result,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(BrowserError::Timeout("dns")),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            Err(BrowserError::Unavailable("dns"))
        }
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

/// WHATWG "ends in a number": the last label is decimal or `0x` hexadecimal.
fn ends_in_a_number(host: &str) -> bool {
    let last = host.rsplit('.').next().unwrap_or_default();
    if last.is_empty() {
        return false;
    }
    if last.bytes().all(|byte| byte.is_ascii_digit()) {
        return true;
    }
    last.strip_prefix("0x")
        .or_else(|| last.strip_prefix("0X"))
        .is_some_and(|rest| rest.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddressScope {
    Public,
    Loopback,
    Private,
}

fn classify(address: IpAddr) -> AddressScope {
    match address {
        IpAddr::V4(address) => classify_v4(address),
        IpAddr::V6(address) => classify_v6(address),
    }
}

fn classify_v4(address: Ipv4Addr) -> AddressScope {
    let octets = address.octets();
    if address.is_loopback() {
        return AddressScope::Loopback;
    }
    let special = address.is_private()
        || address.is_link_local()
        || address.is_broadcast()
        || address.is_multicast()
        || address.is_unspecified()
        || octets[0] == 0
        // 100.64.0.0/10 carrier-grade NAT.
        || (octets[0] == 100 && (octets[1] & 0xc0) == 0x40)
        // 192.0.0.0/24 IETF protocol assignments.
        || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0)
        // 192.0.2.0/24, 198.51.100.0/24, 203.0.113.0/24 documentation.
        || (octets[0] == 192 && octets[1] == 0 && octets[2] == 2)
        || (octets[0] == 198 && octets[1] == 51 && octets[2] == 100)
        || (octets[0] == 203 && octets[1] == 0 && octets[2] == 113)
        // 198.18.0.0/15 benchmarking.
        || (octets[0] == 198 && (octets[1] & 0xfe) == 18)
        // 240.0.0.0/4 reserved.
        || octets[0] >= 240;
    if special {
        AddressScope::Private
    } else {
        AddressScope::Public
    }
}

fn embedded_v4(high: u16, low: u16) -> Ipv4Addr {
    let [a, b] = high.to_be_bytes();
    let [c, d] = low.to_be_bytes();
    Ipv4Addr::new(a, b, c, d)
}

fn classify_v6(address: Ipv6Addr) -> AddressScope {
    if address.is_loopback() {
        return AddressScope::Loopback;
    }
    let segments = address.segments();
    // ::ffff:a.b.c.d
    if let Some(mapped) = address.to_ipv4_mapped() {
        return classify_v4(mapped);
    }
    // ::ffff:0:a.b.c.d IPv4-translated (deprecated) embeds an IPv4 in the
    // last 32 bits; treat it like the address it carries.
    if segments[..4].iter().all(|s| *s == 0) && segments[4] == 0xffff && segments[5] == 0 {
        return classify_v4(embedded_v4(segments[6], segments[7]));
    }
    // 64:ff9b::/96 NAT64 well-known prefix embeds a public-or-private IPv4.
    if segments[0] == 0x0064 && segments[1] == 0xff9b && segments[2..6].iter().all(|s| *s == 0) {
        return classify_v4(embedded_v4(segments[6], segments[7]));
    }
    // 64:ff9b:1::/48 local-use NAT64 is never public.
    if segments[0] == 0x0064 && segments[1] == 0xff9b && segments[2] == 0x0001 {
        return AddressScope::Private;
    }
    // 2002::/16 6to4 embeds an IPv4 in bits 16..48.
    if segments[0] == 0x2002 {
        return classify_v4(embedded_v4(segments[1], segments[2]));
    }
    // ::a.b.c.d IPv4-compatible (deprecated).
    if segments[..6].iter().all(|s| *s == 0) && !address.is_unspecified() {
        return classify_v4(embedded_v4(segments[6], segments[7]));
    }
    let special = address.is_unspecified()
        || address.is_multicast()
        // fc00::/7 unique local, fe80::/10 link local, fec0::/10 site local.
        || (segments[0] & 0xfe00) == 0xfc00
        || (segments[0] & 0xffc0) == 0xfe80
        || (segments[0] & 0xffc0) == 0xfec0
        // 2001::/32 Teredo and 2001:db8::/32 documentation.
        || (segments[0] == 0x2001 && (segments[1] == 0x0000 || segments[1] == 0x0db8));
    if special {
        AddressScope::Private
    } else {
        AddressScope::Public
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
        let name = Origin::parse("http://localhost:8080").unwrap();
        assert!(policy.validate(&name).is_ok());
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

    #[test]
    fn public_web_denies_every_ip_literal_and_numeric_host_form() {
        let policy = OriginPolicy::public_web();
        for raw in [
            "http://8.8.8.8",
            "http://[2001:4860:4860::8888]",
            "http://2130706433",
            "http://0x7f.1",
            "http://0x7f000001",
            "http://127.1",
            "http://017700000001",
            "http://[::ffff:127.0.0.1]",
            "http://[::ffff:10.0.0.1]",
            "http://[64:ff9b::7f00:1]",
            "http://[2002:7f00:1::]",
        ] {
            let origin = Origin::parse(raw).unwrap();
            assert!(policy.validate(&origin).is_err(), "allowed {raw}");
        }
    }

    #[test]
    fn cgnat_is_the_full_slash_ten_not_a_slash_twelve() {
        let policy = OriginPolicy::public_web().with_ip_literals();
        for raw in [
            "http://100.64.0.1",
            "http://100.100.100.100",
            "http://100.127.255.254",
        ] {
            let origin = Origin::parse(raw).unwrap();
            assert_eq!(
                policy.validate(&origin),
                Err(BrowserError::DeniedOrigin("private".to_owned())),
                "allowed {raw}"
            );
        }
        for raw in ["http://100.63.255.255", "http://100.128.0.1"] {
            let origin = Origin::parse(raw).unwrap();
            assert!(policy.validate(&origin).is_ok(), "denied {raw}");
        }
    }

    #[test]
    fn classified_literals_keep_mapped_nat64_and_6to4_private() {
        let policy = OriginPolicy::public_web().with_ip_literals();
        for raw in [
            "http://[::ffff:10.0.0.1]",
            "http://[::ffff:100.64.0.1]",
            "http://[64:ff9b::a00:1]",
            "http://[64:ff9b:1::1]",
            "http://[::ffff:0:a00:1]",
            "http://[2002:a00:1::]",
            "http://[fd00::1]",
            "http://[fe80::1]",
            "http://[2001:db8::1]",
        ] {
            let origin = Origin::parse(raw).unwrap();
            assert!(policy.validate(&origin).is_err(), "allowed {raw}");
        }
        let loopback = Origin::parse("http://[::ffff:127.0.0.1]").unwrap();
        assert_eq!(
            policy.validate(&loopback),
            Err(BrowserError::DeniedOrigin("loopback".to_owned()))
        );
        let public = Origin::parse("http://[64:ff9b::808:808]").unwrap();
        assert!(policy.validate(&public).is_ok());
    }

    #[test]
    fn deprecated_ipv6_site_local_addresses_are_private() {
        let policy = OriginPolicy::public_web();
        for raw in ["http://[fec0::1]", "http://[fec0:1234::abcd]"] {
            let origin = Origin::parse(raw).unwrap();
            assert!(policy.validate(&origin).is_err(), "allowed {raw}");
        }
    }

    #[test]
    fn unbounded_dns_answers_fail_closed() {
        let policy = OriginPolicy::public_web();
        let origin = Origin::parse("https://example.com").unwrap();
        let many = (1..=MAX_DNS_ANSWERS + 1)
            .map(|last| address(&format!("93.184.216.{last}")))
            .collect();
        assert_eq!(
            policy.validate_resolved(&origin, &Fixed(many)),
            Err(BrowserError::DeniedOrigin("dns_answers".to_owned()))
        );
    }

    #[test]
    fn numeric_hosts_stay_denied_even_when_literals_are_allowed() {
        let policy = OriginPolicy::public_web().with_loopback();
        for raw in ["http://2130706433", "http://0x7f.1", "http://127.1"] {
            let origin = Origin::parse(raw).unwrap();
            assert_eq!(
                policy.validate(&origin),
                Err(BrowserError::DeniedOrigin("numeric_host".to_owned())),
                "allowed {raw}"
            );
        }
    }

    #[test]
    fn controls_and_bidi_sequences_are_refused_in_urls() {
        for raw in [
            "https://example.com/\u{0}a",
            "https://example.com/\u{1b}[2J",
            "https://example.com/\u{202e}gpj.exe",
            "https://example.com/%00",
            "https://example.com/%1b",
            "https://example.com/%e2%80%ae",
            "https://example.com/%E2%80%8B",
            "https://example.com/%EF%BB%BF",
            "https://example.com/a%7f",
        ] {
            assert!(
                matches!(
                    PageUrl::parse(raw),
                    Err(BrowserError::InvalidOrigin(reason))
                        if reason == "hidden" || reason == "non_ascii"
                ),
                "accepted {raw:?}"
            );
        }
        assert!(PageUrl::parse("https://example.com/a%20b?q=1").is_ok());
    }

    struct Fixed(Vec<IpAddr>);

    impl AddressResolver for Fixed {
        fn resolve(&self, _host: &str, _port: u16) -> BrowserResult<Vec<IpAddr>> {
            Ok(self.0.clone())
        }
    }

    fn address(raw: &str) -> IpAddr {
        raw.parse().unwrap()
    }

    #[test]
    fn a_name_is_classified_by_every_resolved_address() {
        let policy = OriginPolicy::public_web();
        let origin = Origin::parse("https://example.com").unwrap();
        assert!(
            policy
                .validate_resolved(&origin, &Fixed(vec![address("93.184.216.34")]))
                .is_ok()
        );
        for hidden in ["127.0.0.1", "10.0.0.1", "169.254.169.254", "::1", "fd00::1"] {
            assert!(
                matches!(
                    policy.validate_resolved(&origin, &Fixed(vec![address(hidden)])),
                    Err(BrowserError::DeniedOrigin(reason))
                        if reason == "private" || reason == "loopback"
                ),
                "accepted {hidden}"
            );
        }
        // One private answer poisons the whole name.
        assert!(
            policy
                .validate_resolved(
                    &origin,
                    &Fixed(vec![address("93.184.216.34"), address("10.0.0.1")])
                )
                .is_err()
        );
        assert_eq!(
            policy.validate_resolved(&origin, &Fixed(Vec::new())),
            Err(BrowserError::DeniedOrigin("unresolved".to_owned()))
        );
    }

    #[test]
    fn resolution_failure_fails_closed() {
        struct Offline;
        impl AddressResolver for Offline {
            fn resolve(&self, _host: &str, _port: u16) -> BrowserResult<Vec<IpAddr>> {
                Err(BrowserError::Unavailable("dns"))
            }
        }
        let origin = Origin::parse("https://example.com").unwrap();
        assert_eq!(
            OriginPolicy::public_web().validate_resolved(&origin, &Offline),
            Err(BrowserError::DeniedOrigin("unresolved".to_owned()))
        );
    }

    #[test]
    fn a_stuck_resolver_times_out_instead_of_blocking() {
        let started = std::time::Instant::now();
        let result = resolve_within(std::time::Duration::from_millis(20), || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            Ok(1_u8)
        });
        assert_eq!(result, Err(BrowserError::Timeout("dns")));
        assert!(started.elapsed() < std::time::Duration::from_millis(250));
        assert_eq!(
            resolve_within(std::time::Duration::from_millis(100), || Ok(7_u8)),
            Ok(7)
        );
    }
}
