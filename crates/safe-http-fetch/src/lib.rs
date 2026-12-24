#![forbid(unsafe_code)]
#![deny(warnings)]
#![deny(clippy::all)]

//! SSRF-hardened outbound URL validation, DNS-pinned resolution, and bounded HTTP fetching.
//!
//! Defends against:
//! - Non-HTTPS downgrade (`http://`, `file://`, `ftp://`, `gopher://`)
//! - Trailing-dot FQDN filter bypasses (`https://metadata.google.internal./`, `https://svc.run.app./`)
//! - Internal Swarm/GCP domains (`swarm.tips`, `shillbot.org`, `coordination.game`, bare `run.app`
//!   and own-project Cloud Run hosts, `*.internal`, `*.googleapis.com`) including uppercase,
//!   trailing-dot, and IDNA variants
//! - Cloud metadata (`169.254.169.254`, `metadata.google.internal`), loopback, RFC1918, CGNAT,
//!   multicast, benchmarking, unique-local (`fc00::/7`), link-local (`fe80::/10`),
//!   NAT64 (`64:ff9b::/96` and `64:ff9b:1::/48`), 6to4 (`2002::/16`), Teredo (`2001::/32`),
//!   and IPv4-mapped IPv6 (`::ffff:0:0/96`)
//! - DNS rebinding TOCTOU between resolution check and socket connect (via `PinnedPublicTarget`)
//! - Open redirect chains (`301`/`302`/`307`/`308` to internal or non-allowlisted hosts)
//! - Unbounded request/response-body memory exhaustion (pre-send request ceiling + streamed chunk ceiling)

pub mod external;

pub use external::{
    is_forbidden_caller_header, path_matches_allowed_prefix, resolve_and_pin_external_url,
    resolve_and_pin_external_url_before, validate_allowed_host_pattern, validate_external_url,
    ExternalFetchError, ExternalProviderPolicy, DEFAULT_EXTERNAL_CONNECT_TIMEOUT,
    DEFAULT_EXTERNAL_MAX_REQUEST_BYTES, DEFAULT_EXTERNAL_MAX_RESPONSE_BYTES,
    DEFAULT_EXTERNAL_TIMEOUT, HARD_MAX_EXTERNAL_REQUEST_BYTES, HARD_MAX_EXTERNAL_RESPONSE_BYTES,
};

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;
use url::{Host, Url};

pub const DEFAULT_MAX_URL_BYTES: usize = 2048;
pub const DEFAULT_MAX_REDIRECTS: usize = 3;
pub const DEFAULT_ALLOWED_PORTS: &[u16] = &[443];
pub const DEFAULT_FORBIDDEN_HOSTS: &[&str] = &[
    "localhost",
    "localdomain",
    "metadata.google.internal",
    "metadata.goog",
    "metadata",
    "instance-data",
    "run.app",
    "googleapis.com",
    "internal",
    "local",
    "svc",
    "swarm.tips",
    "shillbot.org",
    "coordination.game",
];
pub const DEFAULT_FORBIDDEN_HOST_SUFFIXES: &[&str] = &[
    ".googleapis.com",
    ".metadata.goog",
    ".internal",
    ".localhost",
    ".localdomain",
    ".local",
    ".svc",
    ".nip.io",
    ".sslip.io",
    ".xip.io",
    ".swarm.tips",
    ".shillbot.org",
    ".coordination.game",
];

/// Complete defense-in-depth internal-domain denylist enforced unconditionally by
/// `ExternalProviderPolicy` and `is_internal_domain_host` (cannot be overridden by allowlists).
pub const INTERNAL_DENYLIST_DOMAINS: &[&str] = &[
    "swarm.tips",
    "shillbot.org",
    "coordination.game",
    "internal",
    "googleapis.com",
    "metadata.goog",
    "localhost",
    "localdomain",
    "local",
    "svc",
    "metadata",
    "instance-data",
    "nip.io",
    "sslip.io",
    "xip.io",
];

/// Core internal Swarm/GCP domains ALWAYS blocked by `validate_public_url` regardless of
/// custom `FetchPolicy::with_forbidden_hosts` / `with_forbidden_host_suffixes` overrides.
const ALWAYS_FORBIDDEN_INTERNAL_DOMAINS: &[&str] = &[
    "swarm.tips",
    "shillbot.org",
    "coordination.game",
    "internal",
    "metadata.goog",
    "localhost",
    "localdomain",
    "local",
    "svc",
    "metadata",
    "instance-data",
];

#[derive(Debug, Clone)]
pub struct FetchPolicy {
    pub max_url_bytes: usize,
    pub max_redirects: usize,
    pub allow_public_ip_literals: bool,
    pub allowed_ports: &'static [u16],
    pub forbidden_hosts: &'static [&'static str],
    pub forbidden_host_suffixes: &'static [&'static str],
    pub connect_timeout: Duration,
    pub total_timeout: Duration,
    pub max_response_bytes: usize,
}

impl Default for FetchPolicy {
    fn default() -> Self {
        Self::strict_domain_only(1024 * 1024)
    }
}

impl FetchPolicy {
    /// Strict policy for untrusted external proof/context/listing URLs:
    /// HTTPS on port 443, registered domain names only (no raw IP literals),
    /// DNS-pinned public IPs, up to 3 validated HTTPS redirects, and bounded body reads.
    pub const fn strict_domain_only(max_response_bytes: usize) -> Self {
        Self {
            max_url_bytes: DEFAULT_MAX_URL_BYTES,
            max_redirects: DEFAULT_MAX_REDIRECTS,
            allow_public_ip_literals: false,
            allowed_ports: DEFAULT_ALLOWED_PORTS,
            forbidden_hosts: DEFAULT_FORBIDDEN_HOSTS,
            forbidden_host_suffixes: DEFAULT_FORBIDDEN_HOST_SUFFIXES,
            connect_timeout: Duration::from_secs(5),
            total_timeout: Duration::from_secs(15),
            max_response_bytes,
        }
    }

    /// Policy for agent webhook endpoints: HTTPS on port 443, public domain or
    /// public IP literal allowed, trailing-dot and internal suffixes blocked,
    /// DNS-pinned public IPs, up to 3 validated HTTPS redirects, and bounded handshake response reads.
    pub const fn webhook(max_response_bytes: usize, timeout_secs: u64) -> Self {
        Self {
            max_url_bytes: DEFAULT_MAX_URL_BYTES,
            max_redirects: DEFAULT_MAX_REDIRECTS,
            allow_public_ip_literals: true,
            allowed_ports: DEFAULT_ALLOWED_PORTS,
            forbidden_hosts: DEFAULT_FORBIDDEN_HOSTS,
            forbidden_host_suffixes: DEFAULT_FORBIDDEN_HOST_SUFFIXES,
            connect_timeout: Duration::from_secs(5),
            total_timeout: Duration::from_secs(timeout_secs),
            max_response_bytes,
        }
    }

    /// Override the maximum number of validated, DNS-pinned HTTPS redirect hops (`0` disables redirects).
    pub const fn with_max_redirects(mut self, max_redirects: usize) -> Self {
        self.max_redirects = max_redirects;
        self
    }

    /// Override the exact forbidden host list for callers with an explicit allowlist policy.
    pub const fn with_forbidden_hosts(mut self, hosts: &'static [&'static str]) -> Self {
        self.forbidden_hosts = hosts;
        self
    }

    /// Override the forbidden host suffix list for callers with an explicit allowlist policy.
    pub const fn with_forbidden_host_suffixes(mut self, suffixes: &'static [&'static str]) -> Self {
        self.forbidden_host_suffixes = suffixes;
        self
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SafeFetchError {
    #[error("url is required")]
    EmptyUrl,
    #[error("url exceeds {max} bytes")]
    UrlTooLong { max: usize },
    #[error("invalid url: {0}")]
    InvalidUrl(String),
    #[error("url scheme must be https")]
    NonHttpsScheme,
    #[error("url must not embed credentials")]
    EmbeddedCredentials,
    #[error("url must have a host")]
    MissingHost,
    #[error("port {0} is not allowed")]
    DisallowedPort(u16),
    #[error("ip literal hosts are not allowed")]
    IpLiteralDisallowed,
    #[error("host {0:?} is not a valid public target")]
    ForbiddenHost(String),
    #[error("address {0} is not a valid public target")]
    ForbiddenAddress(IpAddr),
    #[error("dns resolution failed: {0}")]
    DnsResolutionFailed(String),
    #[error("host resolved to no addresses")]
    EmptyDnsResolution,
    #[error("redirect limit exceeded (max {max})")]
    TooManyRedirects { max: usize },
    #[error("invalid redirect location: {0}")]
    InvalidRedirectLocation(String),
    #[error("http client error: {0}")]
    HttpClient(String),
    #[error("response body exceeds {max} bytes")]
    ResponseTooLarge { max: usize },
}

#[derive(Debug, Clone)]
pub struct ValidatedUrl {
    pub url: Url,
    pub host: String,
    pub port: u16,
    pub is_domain: bool,
}

#[derive(Debug, Clone)]
pub struct PinnedPublicTarget {
    pub url: Url,
    pub host: String,
    pub port: u16,
    pub addrs: Vec<SocketAddr>,
    pub needs_dns_pin: bool,
}

/// Returns `true` for any IPv4 address that is not globally routable on the public internet.
pub fn ipv4_is_non_global(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local() // 169.254.0.0/16 (includes GCP/AWS metadata 169.254.169.254)
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast() // 224.0.0.0/4
        || o[0] == 0 // 0.0.0.0/8 ("this network")
        || (o[0] == 100 && (o[1] & 0xC0) == 64) // 100.64.0.0/10 (CGNAT RFC 6598)
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0.0/24 (IETF protocol assignments)
        || (o[0] == 192 && o[1] == 0 && o[2] == 2) // 192.0.2.0/24 (TEST-NET-1)
        || (o[0] == 192 && o[1] == 88 && o[2] == 99) // 192.88.99.0/24 (deprecated 6to4 relay)
        || (o[0] == 198 && (o[1] & 0xFE) == 18) // 198.18.0.0/15 (benchmarking RFC 2544)
        || (o[0] == 198 && o[1] == 51 && o[2] == 100) // 198.51.100.0/24 (TEST-NET-2)
        || (o[0] == 203 && o[1] == 0 && o[2] == 113) // 203.0.113.0/24 (TEST-NET-3)
        || o[0] >= 240 // 240.0.0.0/4 (reserved / future use)
}

/// Returns `true` for any IPv6 address that is not globally routable on the public internet.
pub fn ipv6_is_non_global(ip: Ipv6Addr) -> bool {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return ipv4_is_non_global(mapped);
    }
    let s = ip.segments();
    // Strict IANA global unicast allowlist: reject everything outside `2000::/3`
    // (covers loopback, unspecified, multicast, ULA `fc00::/7`, link-local `fe80::/10`,
    // deprecated site-local `fec0::/10`, NAT64 `64:ff9b::/96` & `64:ff9b:1::/48`,
    // IPv4-compatible `::/96`, IPv4-translated `::ffff:0:0:0/96`, discard `100::/64`,
    // and all reserved space).
    if (s[0] & 0xe000) != 0x2000 {
        return true;
    }
    // 6to4 `2002::/16` embeds IPv4 in `s[1..=2]`
    if s[0] == 0x2002 {
        let embedded = Ipv4Addr::new(
            (s[1] >> 8) as u8,
            (s[1] & 0xff) as u8,
            (s[2] >> 8) as u8,
            (s[2] & 0xff) as u8,
        );
        if ipv4_is_non_global(embedded) {
            return true;
        }
    }
    (s[0] == 0x2001
        && (
            (s[1] & 0xfe00) == 0x0000 // 2001::/23 IETF protocol assignments (Teredo, benchmarking, ORCHID/ORCHIDv2)
            || s[1] == 0x0db8
            // 2001:db8::/32 documentation (RFC 3849)
        ))
        || (s[0] == 0x3fff && (s[1] & 0xf000) == 0x0000) // 3fff::/20 documentation (RFC 9637)
}

/// Returns `true` when `ip` is loopback, private, link-local/metadata, CGNAT, ULA,
/// documentation, multicast, or otherwise non-global.
pub fn ip_is_non_global(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => ipv4_is_non_global(v4),
        IpAddr::V6(v6) => ipv6_is_non_global(v6),
    }
}

fn is_domain_dot(c: char) -> bool {
    matches!(c, '.' | '\u{3002}' | '\u{ff0e}' | '\u{ff61}')
}

/// Normalize a domain hostname via UTS #46 / IDNA (`url::Host::parse`), trimming outer
/// whitespace and trailing ASCII/Unicode dots, and lowercasing to canonical ASCII/punycode.
/// Returns `None` for empty inputs, IP literals, embedded whitespace/control characters, or
/// syntactically invalid hostnames.
pub fn normalize_host_for_denylist(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let stripped = trimmed.trim_end_matches(is_domain_dot);
    if stripped.is_empty() {
        return None;
    }
    match Host::parse(stripped) {
        Ok(Host::Domain(domain)) => {
            let lower = domain.to_ascii_lowercase();
            let final_stripped = lower.trim_end_matches('.');
            if final_stripped.is_empty() {
                None
            } else {
                Some(final_stripped.to_string())
            }
        }
        _ => None,
    }
}

/// Exact apex or strict label-boundary subdomain match (never matches partial suffixes
/// like `notswarm.tips` against `swarm.tips`).
pub fn host_matches_domain_or_subdomain(normalized_host: &str, domain: &str) -> bool {
    normalized_host == domain
        || (normalized_host.len() > domain.len()
            && normalized_host.ends_with(domain)
            && normalized_host.as_bytes()[normalized_host.len() - domain.len() - 1] == b'.')
}

const DEFAULT_OWN_CLOUD_RUN_HASH: &str = "wjucctfqta";
const DEFAULT_OWN_GCP_PROJECT_NUMBER: &str = "405408074827";

fn matches_cloud_run_hash(before_run_app: &str, hash: &str) -> bool {
    let hash = hash.trim().to_ascii_lowercase();
    if hash.is_empty() {
        return false;
    }
    let Some(before_a) = before_run_app.strip_suffix(".a") else {
        return false;
    };
    let needle = format!("-{hash}-");
    before_a.contains(&needle)
}

fn matches_cloud_run_project_number(before_run_app: &str, project_number: &str) -> bool {
    let project_number = project_number.trim().to_ascii_lowercase();
    if project_number.is_empty() {
        return false;
    }
    // Cloud Run v2 deterministic URLs:
    //   <service>-<project_number>.<region>.run.app
    //   <service>.<project_number>.<region>.run.app
    //   <project_number>.<region>.run.app (e.g. stripped wildcard `*.<project>.<region>.run.app`)
    let Some((prefix, region)) = before_run_app.rsplit_once('.') else {
        return false;
    };
    if region.is_empty() || prefix.is_empty() {
        return false;
    }
    prefix == project_number
        || prefix
            .strip_suffix(&project_number)
            .is_some_and(|head| head.ends_with('-') || head.ends_with('.'))
}

fn is_own_cloud_run_host_with(
    normalized_host: &str,
    extra_hash: Option<&str>,
    extra_project_number: Option<&str>,
) -> bool {
    let host = normalized_host
        .trim()
        .trim_end_matches(is_domain_dot)
        .to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    if host == "run.app" {
        return true;
    }
    let Some(before_run_app) = host.strip_suffix(".run.app") else {
        return false;
    };
    if matches_cloud_run_hash(before_run_app, DEFAULT_OWN_CLOUD_RUN_HASH)
        || extra_hash.is_some_and(|h| matches_cloud_run_hash(before_run_app, h))
    {
        return true;
    }
    matches_cloud_run_project_number(before_run_app, DEFAULT_OWN_GCP_PROJECT_NUMBER)
        || extra_project_number.is_some_and(|p| matches_cloud_run_project_number(before_run_app, p))
}

/// Returns `true` when `normalized_host` targets bare `run.app` or a Cloud Run service
/// belonging to our own GCP project (legacy `-<hash>-<region>.a.run.app` or v2
/// `-<project_number>.<region>.run.app` / `.<project_number>.<region>.run.app`),
/// while permitting third-party agents hosted on their own Cloud Run projects.
///
/// Always blocks the default Swarm Tips GCP project identifiers (`wjucctfqta` and
/// `405408074827`) plus optional runtime overrides `OWN_CLOUD_RUN_HASH` and
/// `OWN_GCP_PROJECT_NUMBER` when non-empty.
pub fn is_own_cloud_run_host(normalized_host: &str) -> bool {
    let env_hash = std::env::var("OWN_CLOUD_RUN_HASH").ok();
    let env_proj = std::env::var("OWN_GCP_PROJECT_NUMBER").ok();
    is_own_cloud_run_host_with(normalized_host, env_hash.as_deref(), env_proj.as_deref())
}

/// Returns `true` when `raw_host` (case-insensitive, stripping whitespace, leading wildcard
/// `*.` / Unicode-dot wildcard prefix, & trailing dots, and normalizing IDNA/punycode) resolves
/// to an apex or subdomain of any Swarm, own-project Cloud Run, GCP, or local internal domain
/// (`swarm.tips`, `shillbot.org`, `coordination.game`, bare `run.app` & own-project Cloud Run
/// hosts, `*.internal`, `*.googleapis.com`, `metadata.goog`, `*.svc`, `*.localdomain`,
/// `localhost`, etc.).
pub fn is_internal_domain_host(raw_host: &str) -> bool {
    let trimmed = raw_host.trim();
    if trimmed.is_empty() {
        return false;
    }
    let candidate = if let Some(rest) = trimmed.strip_prefix('*') {
        if rest.starts_with(is_domain_dot) {
            rest.trim_start_matches(is_domain_dot)
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    if let Some(norm) = normalize_host_for_denylist(candidate) {
        return is_own_cloud_run_host(&norm)
            || INTERNAL_DENYLIST_DOMAINS
                .iter()
                .any(|denied| host_matches_domain_or_subdomain(&norm, denied));
    }
    let fallback = candidate
        .trim()
        .trim_end_matches(is_domain_dot)
        .to_ascii_lowercase();
    !fallback.is_empty()
        && (is_own_cloud_run_host(&fallback)
            || INTERNAL_DENYLIST_DOMAINS
                .iter()
                .any(|denied| host_matches_domain_or_subdomain(&fallback, denied)))
}

/// Pure, synchronous URL boundary validation (no DNS I/O).
pub fn validate_public_url(
    raw: &str,
    policy: &FetchPolicy,
) -> Result<ValidatedUrl, SafeFetchError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(SafeFetchError::EmptyUrl);
    }
    if raw.len() > policy.max_url_bytes {
        return Err(SafeFetchError::UrlTooLong {
            max: policy.max_url_bytes,
        });
    }
    let parsed = Url::parse(raw).map_err(|e| SafeFetchError::InvalidUrl(e.to_string()))?;
    if parsed.scheme() != "https" {
        return Err(SafeFetchError::NonHttpsScheme);
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(SafeFetchError::EmbeddedCredentials);
    }
    let port = parsed.port_or_known_default().unwrap_or(443);
    let effective_ports = if policy.allowed_ports.is_empty() {
        DEFAULT_ALLOWED_PORTS
    } else {
        policy.allowed_ports
    };
    if !effective_ports.contains(&port) {
        return Err(SafeFetchError::DisallowedPort(port));
    }

    match parsed.host() {
        None => Err(SafeFetchError::MissingHost),
        Some(Host::Domain(domain)) => {
            let lower = domain.to_ascii_lowercase();
            // Reject trailing-dot FQDNs (`metadata.google.internal.`, `svc.run.app.`, `.`)
            // AND evaluate forbidden host/suffix rules against the dot-stripped label.
            let stripped = lower.trim_end_matches('.');
            if stripped.is_empty() || lower.ends_with('.') {
                return Err(SafeFetchError::ForbiddenHost(lower));
            }
            let always_internal = is_own_cloud_run_host(stripped)
                || ALWAYS_FORBIDDEN_INTERNAL_DOMAINS
                    .iter()
                    .any(|denied| host_matches_domain_or_subdomain(stripped, denied));
            let forbidden = always_internal
                || policy.forbidden_hosts.contains(&stripped)
                || policy
                    .forbidden_host_suffixes
                    .iter()
                    .any(|suffix| stripped.ends_with(suffix));
            if forbidden {
                return Err(SafeFetchError::ForbiddenHost(lower));
            }
            // Catch decimal/hex/octal IPv4 encodings that `url` parsed or left as Domain.
            if let Ok(ip) = stripped.parse::<IpAddr>() {
                if !policy.allow_public_ip_literals {
                    return Err(SafeFetchError::IpLiteralDisallowed);
                }
                if ip_is_non_global(ip) {
                    return Err(SafeFetchError::ForbiddenAddress(ip));
                }
            }
            Ok(ValidatedUrl {
                url: parsed,
                host: stripped.to_string(),
                port,
                is_domain: true,
            })
        }
        Some(Host::Ipv4(v4)) => {
            if !policy.allow_public_ip_literals {
                return Err(SafeFetchError::IpLiteralDisallowed);
            }
            if ipv4_is_non_global(v4) {
                return Err(SafeFetchError::ForbiddenAddress(IpAddr::V4(v4)));
            }
            Ok(ValidatedUrl {
                url: parsed,
                host: v4.to_string(),
                port,
                is_domain: false,
            })
        }
        Some(Host::Ipv6(v6)) => {
            if !policy.allow_public_ip_literals {
                return Err(SafeFetchError::IpLiteralDisallowed);
            }
            if ipv6_is_non_global(v6) {
                return Err(SafeFetchError::ForbiddenAddress(IpAddr::V6(v6)));
            }
            Ok(ValidatedUrl {
                url: parsed,
                host: format!("[{v6}]"),
                port,
                is_domain: false,
            })
        }
    }
}

/// Resolve a redirect `Location` header relative to `base_url` without validating policy yet,
/// returning `InvalidRedirectLocation` if `location` is empty or unparseable.
pub fn join_redirect_location(base_url: &Url, location: &str) -> Result<Url, SafeFetchError> {
    let trimmed = location.trim();
    if trimmed.is_empty() {
        return Err(SafeFetchError::InvalidRedirectLocation(
            "empty Location header".to_string(),
        ));
    }
    base_url
        .join(trimmed)
        .map_err(|e| SafeFetchError::InvalidRedirectLocation(e.to_string()))
}

pub(crate) fn pin_resolved_addrs(
    validated: ValidatedUrl,
    resolved: impl IntoIterator<Item = SocketAddr>,
) -> Result<PinnedPublicTarget, SafeFetchError> {
    let mut addrs = Vec::with_capacity(16);
    for addr in resolved.into_iter().take(16) {
        if ip_is_non_global(addr.ip()) {
            return Err(SafeFetchError::ForbiddenAddress(addr.ip()));
        }
        addrs.push(addr);
    }
    if addrs.is_empty() {
        return Err(SafeFetchError::EmptyDnsResolution);
    }
    Ok(PinnedPublicTarget {
        url: validated.url,
        host: validated.host,
        port: validated.port,
        addrs,
        needs_dns_pin: true,
    })
}

/// Validate `raw_url`, resolve DNS once under `policy.connect_timeout` (clamped by
/// `policy.total_timeout`), verify every returned address is globally routable, and
/// return socket addresses ready for pinning.
pub async fn resolve_and_pin_public_url(
    raw_url: &str,
    policy: &FetchPolicy,
) -> Result<PinnedPublicTarget, SafeFetchError> {
    let deadline = tokio::time::Instant::now() + policy.total_timeout;
    resolve_and_pin_public_url_before(raw_url, policy, deadline).await
}

/// Validate `raw_url` and resolve/pin DNS before a shared wall-clock `deadline`.
pub async fn resolve_and_pin_public_url_before(
    raw_url: &str,
    policy: &FetchPolicy,
    deadline: tokio::time::Instant,
) -> Result<PinnedPublicTarget, SafeFetchError> {
    let validated = validate_public_url(raw_url, policy)?;
    if !validated.is_domain {
        let ip: IpAddr = match validated.url.host() {
            Some(Host::Ipv4(v4)) => IpAddr::V4(v4),
            Some(Host::Ipv6(v6)) => IpAddr::V6(v6),
            _ => return Err(SafeFetchError::MissingHost),
        };
        return Ok(PinnedPublicTarget {
            url: validated.url,
            host: validated.host,
            port: validated.port,
            addrs: vec![SocketAddr::new(ip, validated.port)],
            needs_dns_pin: false,
        });
    }

    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    if remaining.is_zero() {
        return Err(SafeFetchError::HttpClient(
            "total fetch timeout exceeded".to_string(),
        ));
    }
    let dns_budget = policy.connect_timeout.min(remaining);
    let lookup_fut = tokio::net::lookup_host((validated.host.as_str(), validated.port));
    let resolved: Vec<SocketAddr> = tokio::time::timeout(dns_budget, lookup_fut)
        .await
        .map_err(|_| SafeFetchError::DnsResolutionFailed("dns lookup timed out".to_string()))?
        .map_err(|e| SafeFetchError::DnsResolutionFailed(e.to_string()))?
        .take(16)
        .collect();

    pin_resolved_addrs(validated, resolved)
}

#[cfg(feature = "reqwest")]
pub mod reqwest_client {
    use super::{
        join_redirect_location, resolve_and_pin_public_url_before, FetchPolicy, PinnedPublicTarget,
        SafeFetchError,
    };
    pub use crate::external::reqwest_ext::{
        safe_get_with_policy, safe_post_mcp_json_or_single_sse_tracked, safe_post_with_policy,
        safe_request_with_policy, safe_request_with_policy_tracked, McpFetchError,
        McpStreamBodyMode, SafeMcpResponse,
    };
    use reqwest::header::{HeaderMap, HeaderValue, ACCEPT_ENCODING, CONTENT_ENCODING};
    use std::future::Future;
    use std::net::SocketAddr;
    use std::sync::Arc;

    #[derive(Debug)]
    pub struct SafeResponse {
        pub status: u16,
        pub headers: reqwest::header::HeaderMap,
        pub body: Vec<u8>,
    }

    /// Fail-closed DNS resolver pinned strictly to a single validated hostname and its
    /// pre-screened socket addresses. Any lookup for a different hostname is refused
    /// unconditionally (zero fallback to unpinned system DNS).
    #[derive(Debug, Clone)]
    pub(crate) struct PinnedHostResolver {
        expected_host: String,
        addrs: Vec<SocketAddr>,
    }

    impl PinnedHostResolver {
        pub(crate) fn new(host: &str, addrs: &[SocketAddr]) -> Self {
            Self {
                expected_host: host.trim().to_ascii_lowercase(),
                addrs: addrs.to_vec(),
            }
        }
    }

    impl reqwest::dns::Resolve for PinnedHostResolver {
        fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
            let requested = name.as_str().to_ascii_lowercase();
            if requested == self.expected_host && !self.addrs.is_empty() {
                let addrs: reqwest::dns::Addrs = Box::new(self.addrs.clone().into_iter());
                Box::pin(std::future::ready(Ok(addrs)))
            } else {
                let err: Box<dyn std::error::Error + Send + Sync> = Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!(
                        "fail-closed DNS pin refused unpinned lookup for {requested:?} (pinned to {:?})",
                        self.expected_host
                    ),
                ));
                Box::pin(std::future::ready(Err(err)))
            }
        }
    }

    /// Fail-closed DNS resolver for direct IP-literal targets that refuses every hostname lookup.
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct DenyAllDnsResolver;

    impl reqwest::dns::Resolve for DenyAllDnsResolver {
        fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
            let requested = name.as_str().to_ascii_lowercase();
            let err: Box<dyn std::error::Error + Send + Sync> = Box::new(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("fail-closed DNS resolver refused hostname lookup for {requested:?}"),
            ));
            Box::pin(std::future::ready(Err(err)))
        }
    }

    pub(crate) fn apply_fail_closed_dns_pin(
        builder: reqwest::ClientBuilder,
        target: &PinnedPublicTarget,
    ) -> reqwest::ClientBuilder {
        if target.needs_dns_pin {
            builder.dns_resolver(Arc::new(PinnedHostResolver::new(
                &target.host,
                &target.addrs,
            )))
        } else {
            builder.dns_resolver(Arc::new(DenyAllDnsResolver))
        }
    }

    /// Build a redirect-disabled, decompression-disabled, timeout-bounded, fail-closed DNS-pinned `reqwest::Client`.
    /// Fails closed on builder error (never falls back to an unpinned client or system DNS).
    pub fn build_pinned_client(
        target: &PinnedPublicTarget,
        policy: &FetchPolicy,
        user_agent: Option<&str>,
    ) -> Result<reqwest::Client, SafeFetchError> {
        let bounded_connect = policy.connect_timeout.min(policy.total_timeout);
        let mut default_headers = HeaderMap::new();
        default_headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));

        let mut builder = reqwest::Client::builder()
            .no_proxy()
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .default_headers(default_headers)
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(bounded_connect)
            .read_timeout(bounded_connect)
            .timeout(policy.total_timeout);
        if let Some(ua) = user_agent {
            builder = builder.user_agent(ua);
        }
        builder = apply_fail_closed_dns_pin(builder, target);
        builder
            .build()
            .map_err(|e| SafeFetchError::HttpClient(e.to_string()))
    }

    /// Stream response chunks with a hard ceiling of `max_bytes` (rejecting compressed
    /// `Content-Encoding` responses, oversize `Content-Length` headers, and chunked streams
    /// before allocating unbounded buffers).
    pub async fn read_response_bounded(
        mut resp: reqwest::Response,
        max_bytes: usize,
    ) -> Result<SafeResponse, SafeFetchError> {
        for enc in resp.headers().get_all(CONTENT_ENCODING) {
            let val = enc.to_str().map_err(|_| {
                SafeFetchError::HttpClient("non-ASCII Content-Encoding header".to_string())
            })?;
            let trimmed = val.trim();
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("identity") {
                return Err(SafeFetchError::HttpClient(format!(
                    "compressed response Content-Encoding {trimmed:?} is not allowed"
                )));
            }
        }
        if let Some(len) = resp.content_length() {
            if len > max_bytes as u64 {
                return Err(SafeFetchError::ResponseTooLarge { max: max_bytes });
            }
        }
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let initial_cap = resp
            .content_length()
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(4096)
            .min(max_bytes.min(64 * 1024));
        let mut body = Vec::with_capacity(initial_cap);
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| SafeFetchError::HttpClient(e.to_string()))?
        {
            let next_len = body
                .len()
                .checked_add(chunk.len())
                .ok_or(SafeFetchError::ResponseTooLarge { max: max_bytes })?;
            if next_len > max_bytes {
                return Err(SafeFetchError::ResponseTooLarge { max: max_bytes });
            }
            body.extend_from_slice(&chunk);
        }
        Ok(SafeResponse {
            status,
            headers,
            body,
        })
    }

    fn is_redirect_status(status: u16) -> bool {
        matches!(status, 301 | 302 | 303 | 307 | 308)
    }

    #[cfg(test)]
    pub(crate) async fn execute_hop_loop<R, RFut, S, SFut>(
        raw_url: &str,
        policy: &FetchPolicy,
        resolve_fn: R,
        send_fn: S,
    ) -> Result<SafeResponse, SafeFetchError>
    where
        R: FnMut(String) -> RFut,
        RFut: Future<Output = Result<PinnedPublicTarget, SafeFetchError>>,
        S: FnMut(PinnedPublicTarget) -> SFut,
        SFut: Future<Output = Result<SafeResponse, SafeFetchError>>,
    {
        let deadline = tokio::time::Instant::now() + policy.total_timeout;
        execute_hop_loop_with_deadline(raw_url, policy, deadline, resolve_fn, send_fn).await
    }

    async fn execute_hop_loop_with_deadline<R, RFut, S, SFut>(
        raw_url: &str,
        policy: &FetchPolicy,
        deadline: tokio::time::Instant,
        mut resolve_fn: R,
        mut send_fn: S,
    ) -> Result<SafeResponse, SafeFetchError>
    where
        R: FnMut(String) -> RFut,
        RFut: Future<Output = Result<PinnedPublicTarget, SafeFetchError>>,
        S: FnMut(PinnedPublicTarget) -> SFut,
        SFut: Future<Output = Result<SafeResponse, SafeFetchError>>,
    {
        let mut current_url = raw_url.to_string();
        for hop in 0..=policy.max_redirects {
            let remaining_resolve = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining_resolve.is_zero() {
                return Err(SafeFetchError::HttpClient(
                    "total fetch timeout exceeded".to_string(),
                ));
            }
            let target = tokio::time::timeout(remaining_resolve, resolve_fn(current_url))
                .await
                .map_err(|_| {
                    SafeFetchError::HttpClient("total fetch timeout exceeded".to_string())
                })??;
            let target_url = target.url.clone();
            let remaining_send = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining_send.is_zero() {
                return Err(SafeFetchError::HttpClient(
                    "total fetch timeout exceeded".to_string(),
                ));
            }
            let resp = tokio::time::timeout(remaining_send, send_fn(target))
                .await
                .map_err(|_| {
                    SafeFetchError::HttpClient("total fetch timeout exceeded".to_string())
                })??;
            if is_redirect_status(resp.status) {
                if hop == policy.max_redirects {
                    return Err(SafeFetchError::TooManyRedirects {
                        max: policy.max_redirects,
                    });
                }
                let loc_val = resp.headers.get(reqwest::header::LOCATION).ok_or_else(|| {
                    SafeFetchError::InvalidRedirectLocation("missing Location header".to_string())
                })?;
                let loc_str = loc_val.to_str().map_err(|_| {
                    SafeFetchError::InvalidRedirectLocation("non-ASCII Location header".to_string())
                })?;
                let next = join_redirect_location(&target_url, loc_str)?;
                current_url = next.to_string();
                continue;
            }
            return Ok(resp);
        }
        Err(SafeFetchError::TooManyRedirects {
            max: policy.max_redirects,
        })
    }

    /// Perform an SSRF-screened, DNS-pinned `GET` with bounded body read, following
    /// up to `policy.max_redirects` validated HTTPS redirect hops (with reqwest's own
    /// automatic redirect following strictly disabled so every hop is re-validated
    /// and DNS-pinned before socket connect) under a single shared `policy.total_timeout`
    /// wall-clock deadline across all DNS lookups and redirect hops.
    pub async fn safe_get_bytes(
        raw_url: &str,
        policy: &FetchPolicy,
        user_agent: Option<&str>,
    ) -> Result<SafeResponse, SafeFetchError> {
        let deadline = tokio::time::Instant::now() + policy.total_timeout;
        execute_hop_loop_with_deadline(
            raw_url,
            policy,
            deadline,
            |url| async move { resolve_and_pin_public_url_before(&url, policy, deadline).await },
            |target| async move {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    return Err(SafeFetchError::HttpClient(
                        "total fetch timeout exceeded".to_string(),
                    ));
                }
                let mut hop_policy = policy.clone();
                hop_policy.total_timeout = remaining;
                hop_policy.connect_timeout = policy.connect_timeout.min(remaining);
                let client = build_pinned_client(&target, &hop_policy, user_agent)?;
                let resp = client
                    .get(target.url.as_str())
                    .send()
                    .await
                    .map_err(|e| SafeFetchError::HttpClient(e.to_string()))?;
                if is_redirect_status(resp.status().as_u16()) {
                    Ok(SafeResponse {
                        status: resp.status().as_u16(),
                        headers: resp.headers().clone(),
                        body: Vec::new(),
                    })
                } else {
                    read_response_bounded(resp, policy.max_response_bytes).await
                }
            },
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailing_dots_and_internal_suffixes_are_rejected() {
        let webhook_policy = FetchPolicy::webhook(16 * 1024, 10);
        let rejected = [
            "http://example.com/hook",
            "https://example.com./hook",
            "https://metadata.google.internal./computeMetadata/v1/",
            "https://mcp-server-xyz.a.run.app./hook",
            "https://shillbot-api-wjucctfqta-uc.a.run.app/tasks",
            "https://shillbot-api-wjucctfqta-uc.a.run.app./tasks",
            "https://localhost./hook",
            "https://foo.local./hook",
            "https://127.0.0.1.nip.io/hook",
            "https://169.254.169.254.sslip.io/hook",
            "https://example.com:8443/hook",
            "https://user:pass@example.com/hook",
            "https://169.254.169.254/latest",
            "https://100.64.0.1/hook",
            "https://198.18.0.1/hook",
            "https://192.0.2.1/hook",
            "https://[::ffff:169.254.169.254]/hook",
            "https://[64:ff9b::a9fe:a9fe]/hook",
            "https://[2002:a9fe:a9fe::1]/hook",
            "https://[fc00::1]/hook",
            "https://[fe80::1]/hook",
            "https://[2001:db8::1]/hook",
        ];
        for raw in rejected {
            assert!(
                validate_public_url(raw, &webhook_policy).is_err(),
                "{raw} must be rejected"
            );
        }

        let strict_policy = FetchPolicy::strict_domain_only(1024 * 1024);
        assert_eq!(
            validate_public_url("https://8.8.8.8/data.json", &strict_policy).unwrap_err(),
            SafeFetchError::IpLiteralDisallowed
        );
        assert!(validate_public_url("https://8.8.8.8/hook", &webhook_policy).is_ok());
        assert!(validate_public_url("https://agent.example.com/hook", &strict_policy).is_ok());
    }

    #[test]
    fn own_cloud_run_and_googleapis_blocked_while_third_party_cloud_run_allowed() {
        let webhook_policy = FetchPolicy::webhook(16 * 1024, 10);
        let strict_policy = FetchPolicy::strict_domain_only(1024 * 1024);
        let custom_empty_policy = FetchPolicy::strict_domain_only(1024 * 1024)
            .with_forbidden_hosts(&[])
            .with_forbidden_host_suffixes(&[]);

        // Own-project Cloud Run hosts (both legacy hash & v2 project-number) and bare run.app
        // remain unconditionally blocked even under custom empty overrides.
        for own_cloud_run in [
            "https://shillbot-api-wjucctfqta-uc.a.run.app/tasks",
            "https://shillbot-api-wjucctfqta-uc.a.run.app/internal/tasks",
            "https://mcp-server-wjucctfqta-uc.a.run.app/mcp",
            "https://game-api-wjucctfqta-uc.a.run.app./health",
            "https://SHILLBOT-API-WJUCCtfQTA-UC.A.RUN.APP/hook",
            "https://mcp-server-405408074827.us-central1.run.app/mcp",
            "https://svc.405408074827.us-central1.run.app/hook",
            "https://run.app/hook",
        ] {
            for policy in [&webhook_policy, &strict_policy, &custom_empty_policy] {
                assert!(
                    matches!(
                        validate_public_url(own_cloud_run, policy),
                        Err(SafeFetchError::ForbiddenHost(_))
                    ),
                    "{own_cloud_run} must unconditionally fail with ForbiddenHost"
                );
            }
        }

        // Third-party Cloud Run hosts are ALLOWED for external agent webhooks and proof fetches.
        for allowed_third_party in [
            "https://my-agent-abc-uc.a.run.app/webhook",
            "https://external-service.run.app/proof.lean",
            "https://partner-svc-999999999999.us-central1.run.app/hook",
        ] {
            assert!(
                validate_public_url(allowed_third_party, &webhook_policy).is_ok(),
                "{allowed_third_party} must be allowed under webhook policy"
            );
            assert!(
                validate_public_url(allowed_third_party, &strict_policy).is_ok(),
                "{allowed_third_party} must be allowed under strict policy"
            );
            let host = Url::parse(allowed_third_party)
                .expect("url")
                .host_str()
                .expect("host")
                .to_string();
            assert!(
                !is_own_cloud_run_host(&host),
                "is_own_cloud_run_host must allow third-party host {host}"
            );
            assert!(
                !is_internal_domain_host(&host),
                "is_internal_domain_host must allow third-party host {host}"
            );
        }

        // Runtime override helper supports additional project hash / project number.
        assert!(is_own_cloud_run_host_with(
            "custom-svc-xyz9876543-uc.a.run.app",
            Some("xyz9876543"),
            None,
        ));
        assert!(is_own_cloud_run_host_with(
            "custom-svc-123456789012.europe-west1.run.app",
            None,
            Some("123456789012"),
        ));
        assert!(is_own_cloud_run_host_with(
            "custom.123456789012.europe-west1.run.app",
            None,
            Some("123456789012"),
        ));
        assert!(!is_own_cloud_run_host_with(
            "other-agent-abc-uc.a.run.app",
            Some("xyz9876543"),
            Some("123456789012"),
        ));

        // googleapis.com stays blocked by default for webhook/egress safety.
        for blocked in [
            "https://storage.googleapis.com/bucket/proof.lean",
            "https://secretmanager.googleapis.com/v1/projects/p",
            "https://googleapis.com/v1",
        ] {
            assert!(
                matches!(
                    validate_public_url(blocked, &webhook_policy),
                    Err(SafeFetchError::ForbiddenHost(_))
                ),
                "{blocked} must fail with ForbiddenHost under webhook policy"
            );
            assert!(
                matches!(
                    validate_public_url(blocked, &strict_policy),
                    Err(SafeFetchError::ForbiddenHost(_))
                ),
                "{blocked} must fail with ForbiddenHost under strict policy"
            );
        }

        // Callers with an explicit custom allowlist/blocklist hook can still narrow googleapis suffixes.
        let custom_policy = FetchPolicy::strict_domain_only(1024 * 1024)
            .with_forbidden_hosts(&["localhost", "metadata.google.internal"])
            .with_forbidden_host_suffixes(&[".internal", ".local"]);
        assert!(validate_public_url(
            "https://storage.googleapis.com/public/proof.lean",
            &custom_policy
        )
        .is_ok());
    }

    #[test]
    fn ipv6_3fff_20_and_2001_23_reserved_ranges_are_rejected_with_exact_boundaries() {
        let webhook_policy = FetchPolicy::webhook(16 * 1024, 10);

        // RFC 9637 documentation prefix: 3fff::/20 (3fff:0000:: ..= 3fff:0fff:ffff:...)
        for blocked_v6 in [
            "3fff::",
            "3fff::1",
            "3fff:0fff:ffff:ffff:ffff:ffff:ffff:ffff",
            // RFC 2928 IETF protocol assignments: 2001::/23 (2001:0000:: ..= 2001:01ff:ffff:...)
            "2001::1",
            "2001:1::1",
            "2001:2::1",
            "2001:10::1",
            "2001:20::1",
            "2001:1ff:ffff:ffff:ffff:ffff:ffff:ffff",
            // RFC 3849 documentation prefix still blocked
            "2001:db8::1",
        ] {
            let ip: Ipv6Addr = blocked_v6.parse().expect("valid ipv6");
            assert!(
                ipv6_is_non_global(ip),
                "{blocked_v6} must be classified non-global"
            );
            let url = format!("https://[{blocked_v6}]/hook");
            assert!(
                matches!(
                    validate_public_url(&url, &webhook_policy),
                    Err(SafeFetchError::ForbiddenAddress(_))
                ),
                "{url} must fail with ForbiddenAddress"
            );
        }

        // Just past each boundary (still inside 2000::/3 global unicast) must remain routable.
        for allowed_v6 in ["3fff:1000::1", "2001:200::1", "2606:4700:4700::1111"] {
            let ip: Ipv6Addr = allowed_v6.parse().expect("valid ipv6");
            assert!(
                !ipv6_is_non_global(ip),
                "{allowed_v6} must remain globally routable"
            );
            let url = format!("https://[{allowed_v6}]/hook");
            assert!(
                validate_public_url(&url, &webhook_policy).is_ok(),
                "{url} must be accepted under webhook policy"
            );
        }
    }

    #[cfg(feature = "reqwest")]
    #[tokio::test]
    async fn bounded_reader_enforces_hard_byte_ceiling() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'x'; 2048]))
            .mount(&server)
            .await;

        let resp = reqwest::get(server.uri()).await.expect("get");
        let err = reqwest_client::read_response_bounded(resp, 1024)
            .await
            .expect_err("must reject > 1024 bytes");
        assert_eq!(err, SafeFetchError::ResponseTooLarge { max: 1024 });
    }

    #[cfg(feature = "reqwest")]
    #[tokio::test]
    async fn hop_by_hop_redirects_pin_each_hop_and_block_ssrf_downgrades() {
        use reqwest::header::{HeaderMap, HeaderValue, LOCATION};
        use std::net::Ipv4Addr;

        let public_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)), 443);
        let strict = FetchPolicy::strict_domain_only(64 * 1024);
        assert_eq!(strict.max_redirects, 3);

        let resolve_public = |url: String| {
            let policy = strict.clone();
            async move {
                let validated = validate_public_url(&url, &policy)?;
                pin_resolved_addrs(validated, [public_addr])
            }
        };

        // 1. Valid 3-hop chain (gist -> relative -> external domain -> final 200) succeeds.
        let mut seen_urls = Vec::new();
        let ok_resp = reqwest_client::execute_hop_loop(
            "https://gist.github.com/user/abc/raw",
            &strict,
            resolve_public,
            |target| {
                seen_urls.push(target.url.to_string());
                async move {
                    let mut headers = HeaderMap::new();
                    match target.url.as_str() {
                        "https://gist.github.com/user/abc/raw" => {
                            headers.insert(LOCATION, HeaderValue::from_static("/user/abc/raw/v2"));
                            Ok(reqwest_client::SafeResponse {
                                status: 302,
                                headers,
                                body: Vec::new(),
                            })
                        }
                        "https://gist.github.com/user/abc/raw/v2" => {
                            headers.insert(
                                LOCATION,
                                HeaderValue::from_static(
                                    "https://cdn.agent.example.org/proof.lean",
                                ),
                            );
                            Ok(reqwest_client::SafeResponse {
                                status: 301,
                                headers,
                                body: Vec::new(),
                            })
                        }
                        "https://cdn.agent.example.org/proof.lean" => {
                            headers.insert(
                                LOCATION,
                                HeaderValue::from_static(
                                    "https://raw.githubusercontent.com/user/abc/Proof.lean",
                                ),
                            );
                            Ok(reqwest_client::SafeResponse {
                                status: 307,
                                headers,
                                body: Vec::new(),
                            })
                        }
                        "https://raw.githubusercontent.com/user/abc/Proof.lean" => {
                            Ok(reqwest_client::SafeResponse {
                                status: 200,
                                headers,
                                body: b"theorem proof : True := trivial".to_vec(),
                            })
                        }
                        other => panic!("unexpected hop url: {other}"),
                    }
                }
            },
        )
        .await
        .expect("3 safe HTTPS redirect hops must succeed");
        assert_eq!(ok_resp.status, 200);
        assert_eq!(ok_resp.body, b"theorem proof : True := trivial");
        assert_eq!(seen_urls.len(), 4);

        // 2. Redirect to http:// fails closed with NonHttpsScheme.
        let http_downgrade = reqwest_client::execute_hop_loop(
            "https://example.com/start",
            &strict,
            resolve_public,
            |_| async move {
                let mut headers = HeaderMap::new();
                headers.insert(
                    LOCATION,
                    HeaderValue::from_static("http://169.254.169.254/latest/meta-data/"),
                );
                Ok(reqwest_client::SafeResponse {
                    status: 302,
                    headers,
                    body: Vec::new(),
                })
            },
        )
        .await
        .expect_err("http:// redirect must fail");
        assert_eq!(http_downgrade, SafeFetchError::NonHttpsScheme);

        // 3. Redirect to https://127.0.0.1 or https://169.254.169.254 fails closed under both strict & webhook policies.
        let webhook = FetchPolicy::webhook(16 * 1024, 10);
        for bad_loc in ["https://127.0.0.1/admin", "https://169.254.169.254/latest"] {
            let strict_err = reqwest_client::execute_hop_loop(
                "https://example.com/start",
                &strict,
                resolve_public,
                |_| async move {
                    let mut headers = HeaderMap::new();
                    headers.insert(LOCATION, HeaderValue::from_str(bad_loc).unwrap());
                    Ok(reqwest_client::SafeResponse {
                        status: 302,
                        headers,
                        body: Vec::new(),
                    })
                },
            )
            .await
            .expect_err("strict policy must reject IP redirect");
            assert_eq!(strict_err, SafeFetchError::IpLiteralDisallowed);

            let webhook_err = reqwest_client::execute_hop_loop(
                "https://example.com/start",
                &webhook,
                |url| {
                    let policy = webhook.clone();
                    async move {
                        let validated = validate_public_url(&url, &policy)?;
                        if !validated.is_domain {
                            let ip: IpAddr = validated.host.parse().unwrap();
                            return Ok(PinnedPublicTarget {
                                url: validated.url,
                                host: validated.host,
                                port: validated.port,
                                addrs: vec![SocketAddr::new(ip, validated.port)],
                                needs_dns_pin: false,
                            });
                        }
                        pin_resolved_addrs(validated, [public_addr])
                    }
                },
                |_| async move {
                    let mut headers = HeaderMap::new();
                    headers.insert(LOCATION, HeaderValue::from_str(bad_loc).unwrap());
                    Ok(reqwest_client::SafeResponse {
                        status: 302,
                        headers,
                        body: Vec::new(),
                    })
                },
            )
            .await
            .expect_err("webhook policy must reject loopback/metadata IP redirect");
            assert!(matches!(webhook_err, SafeFetchError::ForbiddenAddress(_)));
        }

        // 4. Redirect to domain whose DNS resolves to non-global IP (DNS rebinding hop) fails with ForbiddenAddress.
        let dns_rebind_err = reqwest_client::execute_hop_loop(
            "https://example.com/start",
            &strict,
            |url| {
                let policy = strict.clone();
                async move {
                    let validated = validate_public_url(&url, &policy)?;
                    let ip = if validated.host == "rebind.example.org" {
                        Ipv4Addr::new(169, 254, 169, 254)
                    } else {
                        Ipv4Addr::new(93, 184, 216, 34)
                    };
                    pin_resolved_addrs(validated, [SocketAddr::new(IpAddr::V4(ip), 443)])
                }
            },
            |_| async move {
                let mut headers = HeaderMap::new();
                headers.insert(
                    LOCATION,
                    HeaderValue::from_static("https://rebind.example.org/secret"),
                );
                Ok(reqwest_client::SafeResponse {
                    status: 302,
                    headers,
                    body: Vec::new(),
                })
            },
        )
        .await
        .expect_err("redirect target resolving to metadata IP must fail");
        assert_eq!(
            dns_rebind_err,
            SafeFetchError::ForbiddenAddress(IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)))
        );

        // 5. Exceeding max_redirects fails with TooManyRedirects.
        let capped = strict.clone().with_max_redirects(2);
        let too_many = reqwest_client::execute_hop_loop(
            "https://example.com/hop0",
            &capped,
            |url| {
                let policy = capped.clone();
                async move {
                    let validated = validate_public_url(&url, &policy)?;
                    pin_resolved_addrs(validated, [public_addr])
                }
            },
            |target| async move {
                let mut headers = HeaderMap::new();
                let next_path = format!("{}x", target.url.path());
                headers.insert(LOCATION, HeaderValue::from_str(&next_path).unwrap());
                Ok(reqwest_client::SafeResponse {
                    status: 302,
                    headers,
                    body: Vec::new(),
                })
            },
        )
        .await
        .expect_err("3rd redirect under max_redirects=2 must fail");
        assert_eq!(too_many, SafeFetchError::TooManyRedirects { max: 2 });

        // 6. Missing Location header on redirect fails with InvalidRedirectLocation.
        let missing_loc = reqwest_client::execute_hop_loop(
            "https://example.com/start",
            &strict,
            resolve_public,
            |_| async move {
                Ok(reqwest_client::SafeResponse {
                    status: 302,
                    headers: HeaderMap::new(),
                    body: Vec::new(),
                })
            },
        )
        .await
        .expect_err("302 without Location must fail");
        assert!(matches!(
            missing_loc,
            SafeFetchError::InvalidRedirectLocation(_)
        ));
    }

    #[cfg(feature = "reqwest")]
    #[tokio::test]
    async fn hop_loop_enforces_single_wall_clock_total_timeout_across_hops() {
        use reqwest::header::{HeaderMap, HeaderValue, LOCATION};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let public_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)), 443);
        let mut policy = FetchPolicy::strict_domain_only(64 * 1024).with_max_redirects(3);
        policy.total_timeout = Duration::from_millis(120);
        policy.connect_timeout = Duration::from_millis(120);

        let resolve_calls = Arc::new(AtomicUsize::new(0));
        let send_calls = Arc::new(AtomicUsize::new(0));
        let started = tokio::time::Instant::now();

        let err = reqwest_client::execute_hop_loop(
            "https://example.com/hop0",
            &policy,
            {
                let policy = policy.clone();
                let resolve_calls = Arc::clone(&resolve_calls);
                move |url| {
                    let policy = policy.clone();
                    let resolve_calls = Arc::clone(&resolve_calls);
                    async move {
                        resolve_calls.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(45)).await;
                        let validated = validate_public_url(&url, &policy)?;
                        pin_resolved_addrs(validated, [public_addr])
                    }
                }
            },
            {
                let send_calls = Arc::clone(&send_calls);
                move |target| {
                    let send_calls = Arc::clone(&send_calls);
                    async move {
                        send_calls.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(45)).await;
                        let mut headers = HeaderMap::new();
                        let next_path = format!("{}x", target.url.path());
                        headers.insert(LOCATION, HeaderValue::from_str(&next_path).unwrap());
                        Ok(reqwest_client::SafeResponse {
                            status: 302,
                            headers,
                            body: Vec::new(),
                        })
                    }
                }
            },
        )
        .await
        .expect_err("slow multi-hop redirect chain must fail under shared total_timeout");

        let elapsed = started.elapsed();
        assert!(
            matches!(err, SafeFetchError::HttpClient(ref msg) if msg.contains("timeout")),
            "expected timeout error, got: {err:?}"
        );
        assert!(
            elapsed < Duration::from_millis(300),
            "redirect tarpit exceeded single total_timeout budget: elapsed={elapsed:?}"
        );
        assert!(
            send_calls.load(Ordering::SeqCst) < 4,
            "all 4 hops should not complete when each hop burns 90ms of a 120ms budget"
        );
        assert!(resolve_calls.load(Ordering::SeqCst) <= 3);

        // Zero total_timeout fails closed immediately before calling resolve or send.
        let mut zero_policy = FetchPolicy::strict_domain_only(64 * 1024);
        zero_policy.total_timeout = Duration::ZERO;
        let zero_err = reqwest_client::execute_hop_loop(
            "https://example.com/start",
            &zero_policy,
            |_| async { panic!("resolve must not run on zero budget") },
            |_| async { panic!("send must not run on zero budget") },
        )
        .await
        .expect_err("zero total_timeout must fail closed");
        assert!(matches!(zero_err, SafeFetchError::HttpClient(_)));
    }

    #[test]
    fn internal_swarm_and_gcp_domains_blocked_across_apex_subdomain_case_trailing_dot_and_idna() {
        let strict = FetchPolicy::strict_domain_only(64 * 1024);
        let webhook = FetchPolicy::webhook(16 * 1024, 10);

        let blocked_hosts = [
            "swarm.tips",
            "api.swarm.tips",
            "a.b.swarm.tips",
            "SWARM.TIPS",
            "API.SWARM.TIPS.",
            "swarm.tips.",
            "  swarm.tips.  ",
            "shillbot.org",
            "api.shillbot.org",
            "api.shillbot.org.",
            "API.SHILLBOT.ORG.",
            "coordination.game",
            "sub.coordination.game",
            "sub.coordination.game.",
            "SUB.COORDINATION.GAME.",
            "run.app",
            "shillbot-api-wjucctfqta-uc.a.run.app",
            "shillbot-api-wjucctfqta-uc.a.run.app.",
            "MCP-SERVER-405408074827.US-CENTRAL1.RUN.APP.",
            "svc.405408074827.us-central1.run.app",
            "internal",
            "foo.internal",
            "metadata.google.internal",
            "metadata.google.internal.",
            "METADATA.GOOGLE.INTERNAL.",
            "googleapis.com",
            "storage.googleapis.com",
            "storage.googleapis.com.",
            // Fullwidth / IDNA dot variants normalized by UTS #46
            "\u{ff53}\u{ff57}\u{ff41}\u{ff52}\u{ff4d}.\u{ff54}\u{ff49}\u{ff50}\u{ff53}",
            "api\u{3002}shillbot\u{3002}org\u{3002}",
            "sub\u{ff0e}coordination\u{ff0e}game\u{ff0e}",
        ];

        for host in blocked_hosts {
            assert!(
                is_internal_domain_host(host),
                "is_internal_domain_host must block {host:?}"
            );
            let url = format!("https://{}/secret", host.trim());
            assert!(
                matches!(
                    validate_public_url(&url, &strict),
                    Err(SafeFetchError::ForbiddenHost(_))
                ),
                "strict validate_public_url must reject {url:?}"
            );
            assert!(
                matches!(
                    validate_public_url(&url, &webhook),
                    Err(SafeFetchError::ForbiddenHost(_))
                ),
                "webhook validate_public_url must reject {url:?}"
            );

            // Even if a broken caller tries to allowlist the host in ExternalProviderPolicy,
            // the internal-domain denylist ALWAYS overrides the allowlist.
            let hostile_policy = ExternalProviderPolicy::new(vec![host.trim().to_string()]);
            assert!(
                matches!(
                    validate_external_url(&url, &hostile_policy),
                    Err(ExternalFetchError::SafeFetch(
                        SafeFetchError::ForbiddenHost(_)
                    ))
                ),
                "ExternalProviderPolicy must never permit internal host {url:?}"
            );
        }

        // Non-internal lookalikes must NOT be falsely classified as internal.
        for allowed in [
            "api.github.com",
            "notswarm.tips",
            "myshillbot.org",
            "mycoordination.game",
            "notrun.app",
            "my-agent-abc-uc.a.run.app",
            "external-service.run.app",
            "example.internal-docs.org",
        ] {
            assert!(
                !is_internal_domain_host(allowed),
                "must not false-positive on public host {allowed:?}"
            );
        }
    }

    #[test]
    fn private_loopback_link_local_cgnat_nat64_and_mapped_ips_are_blocked() {
        let webhook = FetchPolicy::webhook(16 * 1024, 10);
        let ext_policy = ExternalProviderPolicy::new(vec!["api.example.com".to_string()]);

        let blocked_ips = [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "100.64.0.1",
            "100.127.255.254",
            "169.254.169.254",
            "0.0.0.0",
            "224.0.0.1",
            "::1",
            "::",
            "fc00::1",
            "fd12:3456:789a::1",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
            "3fff::1",
            "64:ff9b::a9fe:a9fe",
            "64:ff9b::8.8.8.8",
            "64:ff9b:1::a9fe:a9fe",
            "64:ff9b:1::1",
            "::ffff:169.254.169.254",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:100.64.0.1",
        ];

        for ip_str in blocked_ips {
            let ip: IpAddr = ip_str.parse().expect("valid ip literal");
            assert!(
                ip_is_non_global(ip),
                "{ip_str} must be classified as non-global"
            );
            let url = match ip {
                IpAddr::V4(_) => format!("https://{ip_str}/meta"),
                IpAddr::V6(_) => format!("https://[{ip_str}]/meta"),
            };
            assert!(
                matches!(
                    validate_public_url(&url, &webhook),
                    Err(SafeFetchError::ForbiddenAddress(_))
                ),
                "validate_public_url must reject {url}"
            );
            assert!(
                matches!(
                    validate_external_url(&url, &ext_policy),
                    Err(ExternalFetchError::SafeFetch(
                        SafeFetchError::ForbiddenAddress(_)
                    ))
                ),
                "validate_external_url must reject {url}"
            );
        }
    }

    #[test]
    fn external_provider_allowlist_matching_and_denylist_override() {
        let policy = ExternalProviderPolicy::new(vec![
            "api.github.com".to_string(),
            "*.example.com".to_string(),
        ]);
        assert!(policy.validate().is_ok());

        // Exact & wildcard allowlist hits succeed (case-insensitive).
        assert!(validate_external_url("https://api.github.com/repos/a/b", &policy).is_ok());
        assert!(validate_external_url("https://API.GITHUB.COM/repos/a/b", &policy).is_ok());
        assert!(validate_external_url("https://sub.example.com/v1", &policy).is_ok());
        assert!(validate_external_url("https://a.b.example.com/v1", &policy).is_ok());

        // Non-allowlisted hosts fail closed with HostNotAllowlisted.
        assert_eq!(
            validate_external_url("https://gist.github.com/u/1", &policy).unwrap_err(),
            ExternalFetchError::HostNotAllowlisted("gist.github.com".to_string())
        );
        assert_eq!(
            validate_external_url("https://example.com/apex", &policy).unwrap_err(),
            ExternalFetchError::HostNotAllowlisted("example.com".to_string())
        );
        assert_eq!(
            validate_external_url("https://notexample.com/v1", &policy).unwrap_err(),
            ExternalFetchError::HostNotAllowlisted("notexample.com".to_string())
        );

        // Trailing dot and HTTP downgrade fail closed.
        assert!(matches!(
            validate_external_url("https://api.github.com./repos/a/b", &policy),
            Err(ExternalFetchError::SafeFetch(
                SafeFetchError::ForbiddenHost(_)
            ))
        ));
        assert_eq!(
            validate_external_url("http://api.github.com/repos/a/b", &policy).unwrap_err(),
            ExternalFetchError::SafeFetch(SafeFetchError::NonHttpsScheme)
        );

        // Internal-domain wildcards or exact entries cannot be registered in policy.
        for bad_pattern in [
            "swarm.tips",
            "*.swarm.tips",
            "*.shillbot.org",
            "*.coordination.game",
            "*.run.app",
            "*.internal",
            "*.googleapis.com",
            "metadata.google.internal",
            "*.com",
        ] {
            let bad = ExternalProviderPolicy::new(vec![bad_pattern.to_string()]);
            assert!(
                bad.validate().is_err(),
                "policy with {bad_pattern:?} must fail validation"
            );
        }
    }

    #[cfg(feature = "reqwest")]
    #[tokio::test]
    async fn external_redirect_hop_validates_denylist_allowlist_ips_and_strips_cross_origin_secrets(
    ) {
        use reqwest::header::{HeaderMap, HeaderValue, LOCATION};
        use reqwest::Method;

        let public_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)), 443);
        let policy = ExternalProviderPolicy::new(vec!["*.example.com".to_string()])
            .with_injected_header("Authorization", "Bearer provider-secret");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);

        let resolve_public = |url: String| {
            let policy = policy.clone();
            async move {
                let validated = validate_external_url(&url, &policy)?;
                Ok(pin_resolved_addrs(validated, [public_addr])?)
            }
        };

        // 1. Redirect to internal Swarm / GCP domains is blocked immediately.
        for internal_loc in [
            "https://swarm.tips/admin",
            "https://api.shillbot.org./tasks",
            "https://sub.coordination.game/internal",
            "https://run.app/secret",
            "https://shillbot-api-wjucctfqta-uc.a.run.app/secret",
            "https://mcp-server-405408074827.us-central1.run.app/secret",
            "https://svc.405408074827.us-central1.run.app/secret",
            "https://metadata.google.internal/computeMetadata/v1/",
            "https://storage.googleapis.com/private",
        ] {
            let err = external::reqwest_ext::execute_external_hop_loop_with_deadline(
                Method::GET,
                "https://api.example.com/start",
                &policy,
                None,
                deadline,
                resolve_public,
                |_, _, _, _| async move {
                    let mut headers = HeaderMap::new();
                    headers.insert(LOCATION, HeaderValue::from_str(internal_loc).unwrap());
                    Ok(reqwest_client::SafeResponse {
                        status: 302,
                        headers,
                        body: Vec::new(),
                    })
                },
            )
            .await
            .expect_err("redirect to internal domain must fail");
            assert!(
                matches!(
                    err,
                    ExternalFetchError::SafeFetch(SafeFetchError::ForbiddenHost(_))
                ),
                "expected ForbiddenHost for redirect to {internal_loc}, got {err:?}"
            );
        }

        // 2. Redirect to non-allowlisted external host is blocked with HostNotAllowlisted.
        let unlisted_err = external::reqwest_ext::execute_external_hop_loop_with_deadline(
            Method::GET,
            "https://api.example.com/start",
            &policy,
            None,
            deadline,
            resolve_public,
            |_, _, _, _| async move {
                let mut headers = HeaderMap::new();
                headers.insert(
                    LOCATION,
                    HeaderValue::from_static("https://evil.other-domain.org/exfil"),
                );
                Ok(reqwest_client::SafeResponse {
                    status: 302,
                    headers,
                    body: Vec::new(),
                })
            },
        )
        .await
        .expect_err("redirect to non-allowlisted host must fail");
        assert_eq!(
            unlisted_err,
            ExternalFetchError::HostNotAllowlisted("evil.other-domain.org".to_string())
        );

        // 3. Redirect to allowlisted subdomain resolving to NAT64/metadata IP fails with ForbiddenAddress.
        let rebind_err = external::reqwest_ext::execute_external_hop_loop_with_deadline(
            Method::GET,
            "https://api.example.com/start",
            &policy,
            None,
            deadline,
            |url| {
                let policy = policy.clone();
                async move {
                    let validated = validate_external_url(&url, &policy)?;
                    let ip: IpAddr = if validated.host == "rebind.example.com" {
                        "64:ff9b:1::a9fe:a9fe".parse().unwrap()
                    } else {
                        IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))
                    };
                    Ok(pin_resolved_addrs(validated, [SocketAddr::new(ip, 443)])?)
                }
            },
            |_, _, _, _| async move {
                let mut headers = HeaderMap::new();
                headers.insert(
                    LOCATION,
                    HeaderValue::from_static("https://rebind.example.com/secret"),
                );
                Ok(reqwest_client::SafeResponse {
                    status: 302,
                    headers,
                    body: Vec::new(),
                })
            },
        )
        .await
        .expect_err("redirect to NAT64 IP must fail");
        assert!(matches!(
            rebind_err,
            ExternalFetchError::SafeFetch(SafeFetchError::ForbiddenAddress(_))
        ));

        // 4. Redirect to another allowlisted subdomain succeeds AND marks same_origin=false so
        // injected credentials are not leaked cross-origin.
        let mut hop_origins = Vec::new();
        let ok = external::reqwest_ext::execute_external_hop_loop_with_deadline(
            Method::POST,
            "https://api.example.com/start",
            &policy,
            Some(b"{}".to_vec()),
            deadline,
            resolve_public,
            |method, target, body, same_origin| {
                hop_origins.push((
                    target.host.clone(),
                    method.clone(),
                    body.is_some(),
                    same_origin,
                ));
                async move {
                    if target.host == "api.example.com" {
                        let mut headers = HeaderMap::new();
                        headers.insert(
                            LOCATION,
                            HeaderValue::from_static("https://cdn.example.com/result"),
                        );
                        Ok(reqwest_client::SafeResponse {
                            status: 302,
                            headers,
                            body: Vec::new(),
                        })
                    } else {
                        Ok(reqwest_client::SafeResponse {
                            status: 200,
                            headers: HeaderMap::new(),
                            body: b"ok".to_vec(),
                        })
                    }
                }
            },
        )
        .await
        .expect("allowlisted redirect hop must succeed");
        assert_eq!(ok.status, 200);
        assert_eq!(
            hop_origins,
            vec![
                ("api.example.com".to_string(), Method::POST, true, true),
                ("cdn.example.com".to_string(), Method::GET, false, false),
            ]
        );
    }

    #[cfg(feature = "reqwest")]
    #[tokio::test]
    async fn external_bounded_post_streaming_response_and_header_isolation() {
        use wiremock::matchers::{header, header_exists, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let port = server.address().port();

        let policy = ExternalProviderPolicy::new(vec!["127.0.0.1".to_string()])
            .with_allow_loopback_for_tests(port)
            .with_max_response_bytes(1024)
            .with_injected_header("X-Provider-Key", "super-secret-provider-key");

        // Debug representation must never leak injected secret values.
        let dbg = format!("{policy:?}");
        assert!(!dbg.contains("super-secret-provider-key"));
        assert!(dbg.contains("X-Provider-Key"));

        // 1. Oversized POST (> 64 KiB default) rejected BEFORE touching the wire.
        let oversized = vec![b'a'; HARD_MAX_EXTERNAL_REQUEST_BYTES + 1];
        let req_err = reqwest_client::safe_post_with_policy(
            &format!("{}/submit", server.uri()),
            &policy,
            &[],
            &oversized,
            Some("application/json"),
            Some("safe-http-fetch-test"),
        )
        .await
        .expect_err("oversized POST must be rejected before send");
        assert_eq!(
            req_err,
            ExternalFetchError::RequestTooLarge {
                max: HARD_MAX_EXTERNAL_REQUEST_BYTES
            }
        );
        assert!(
            server.received_requests().await.unwrap().is_empty(),
            "oversized POST must send zero bytes on the wire"
        );

        // 2. Caller Authorization/Cookie/Swarm/Proxy headers are stripped, provider header injected.
        Mock::given(method("POST"))
            .and(path("/echo"))
            .and(header("x-provider-key", "super-secret-provider-key"))
            .and(header("accept", "application/json"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"{\"ok\":true}"))
            .mount(&server)
            .await;

        let caller_headers = vec![
            (
                "Authorization".to_string(),
                "Bearer leaked-user-jwt".to_string(),
            ),
            ("Cookie".to_string(), "session=secret".to_string()),
            ("X-Swarm-Internal".to_string(), "admin".to_string()),
            ("X-Forwarded-For".to_string(), "127.0.0.1".to_string()),
            ("Proxy-Authorization".to_string(), "Basic abc".to_string()),
            ("Accept".to_string(), "application/json".to_string()),
        ];
        let ok = reqwest_client::safe_post_with_policy(
            &format!("{}/echo", server.uri()),
            &policy,
            &caller_headers,
            b"{\"q\":\"rust\"}",
            Some("application/json"),
            None,
        )
        .await
        .expect("bounded POST with sanitized headers must succeed");
        assert_eq!(ok.status, 200);
        assert_eq!(ok.body, b"{\"ok\":true}");

        let recorded = server.received_requests().await.unwrap();
        assert_eq!(recorded.len(), 1);
        for forbidden in [
            "authorization",
            "cookie",
            "x-swarm-internal",
            "x-forwarded-for",
            "proxy-authorization",
        ] {
            assert!(
                !recorded[0].headers.contains_key(forbidden),
                "forbidden caller header {forbidden} must not be sent upstream"
            );
        }

        // 3. Oversized streaming response (> max_response_bytes) is rejected cleanly.
        Mock::given(method("GET"))
            .and(path("/big"))
            .and(header_exists("x-provider-key"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'z'; 2048]))
            .mount(&server)
            .await;
        let big_err = reqwest_client::safe_get_with_policy(
            &format!("{}/big", server.uri()),
            &policy,
            &[],
            None,
        )
        .await
        .expect_err("response > 1024 bytes must fail");
        assert_eq!(
            big_err,
            ExternalFetchError::SafeFetch(SafeFetchError::ResponseTooLarge { max: 1024 })
        );

        // 4. Hard 1 MiB ceiling clamps even an explicitly huge policy max_response_bytes.
        let huge_policy = ExternalProviderPolicy::new(vec!["127.0.0.1".to_string()])
            .with_allow_loopback_for_tests(port)
            .with_max_response_bytes(10 * 1024 * 1024);
        assert_eq!(
            huge_policy.effective_max_response_bytes(),
            HARD_MAX_EXTERNAL_RESPONSE_BYTES
        );
        Mock::given(method("GET"))
            .and(path("/over-1mib"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![
                b'y';
                HARD_MAX_EXTERNAL_RESPONSE_BYTES
                    + 1
            ]))
            .mount(&server)
            .await;
        let cap_err = reqwest_client::safe_get_with_policy(
            &format!("{}/over-1mib", server.uri()),
            &huge_policy,
            &[],
            None,
        )
        .await
        .expect_err("response > 1 MiB hard ceiling must fail");
        assert_eq!(
            cap_err,
            ExternalFetchError::SafeFetch(SafeFetchError::ResponseTooLarge {
                max: HARD_MAX_EXTERNAL_RESPONSE_BYTES
            })
        );

        // 5. Real HTTP redirect from loopback server to swarm.tips or metadata IP is blocked.
        Mock::given(method("GET"))
            .and(path("/redir-swarm"))
            .respond_with(
                ResponseTemplate::new(302).insert_header("Location", "https://swarm.tips/admin"),
            )
            .mount(&server)
            .await;
        let redir_swarm = reqwest_client::safe_get_with_policy(
            &format!("{}/redir-swarm", server.uri()),
            &policy,
            &[],
            None,
        )
        .await
        .expect_err("redirect to swarm.tips must be blocked");
        assert!(matches!(
            redir_swarm,
            ExternalFetchError::SafeFetch(SafeFetchError::ForbiddenHost(_))
        ));

        Mock::given(method("GET"))
            .and(path("/redir-meta"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("Location", "http://169.254.169.254/latest/meta-data"),
            )
            .mount(&server)
            .await;
        let redir_meta = reqwest_client::safe_get_with_policy(
            &format!("{}/redir-meta", server.uri()),
            &policy,
            &[],
            None,
        )
        .await
        .expect_err("redirect to metadata IP must be blocked");
        assert!(matches!(
            redir_meta,
            ExternalFetchError::SafeFetch(SafeFetchError::ForbiddenAddress(_))
        ));

        // 6. Real chunked Transfer-Encoding stream (no Content-Length header) stops at ceiling.
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let chunk_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let chunk_port = chunk_listener.local_addr().expect("addr").port();
        let chunk_server = tokio::spawn(async move {
            if let Ok((mut sock, _)) = chunk_listener.accept().await {
                let mut req_buf = [0u8; 1024];
                let _ = sock.read(&mut req_buf).await;
                let header =
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                let _ = sock.write_all(header).await;
                // Stream 3 chunks of 512 bytes (= 1536 > 1024 max_response_bytes).
                let chunk_data = vec![b'c'; 512];
                for _ in 0..3 {
                    let _ = sock.write_all(b"200\r\n").await;
                    let _ = sock.write_all(&chunk_data).await;
                    let _ = sock.write_all(b"\r\n").await;
                }
                let _ = sock.write_all(b"0\r\n\r\n").await;
            }
        });
        let chunk_policy = ExternalProviderPolicy::new(vec!["127.0.0.1".to_string()])
            .with_allow_loopback_for_tests(chunk_port)
            .with_max_response_bytes(1024);
        let chunk_err = reqwest_client::safe_get_with_policy(
            &format!("http://127.0.0.1:{chunk_port}/stream"),
            &chunk_policy,
            &[],
            None,
        )
        .await
        .expect_err("chunked streaming response > 1024 bytes must fail");
        assert_eq!(
            chunk_err,
            ExternalFetchError::SafeFetch(SafeFetchError::ResponseTooLarge { max: 1024 })
        );
        let _ = chunk_server.await;
    }

    #[test]
    fn p4_h1_segment_boundary_path_prefix_matching() {
        assert!(path_matches_allowed_prefix("/search", "/search"));
        assert!(path_matches_allowed_prefix("/search/", "/search"));
        assert!(path_matches_allowed_prefix("/search/v2", "/search"));
        assert!(!path_matches_allowed_prefix("/search_admin", "/search"));
        assert!(!path_matches_allowed_prefix("/search2", "/search"));
        assert!(!path_matches_allowed_prefix("/extract_keys", "/extract"));

        assert!(path_matches_allowed_prefix("/repos/org/repo", "/repos/"));
        assert!(path_matches_allowed_prefix("/repos/", "/repos/"));
        assert!(!path_matches_allowed_prefix("/repos", "/repos/"));
        assert!(!path_matches_allowed_prefix("/repos_admin", "/repos/"));
        assert!(!path_matches_allowed_prefix("/user", "/repos/"));

        let policy = ExternalProviderPolicy::new(vec!["api.github.com".to_string()])
            .with_allowed_path_prefixes(vec!["/repos/".to_string(), "/search".to_string()]);
        assert!(
            validate_external_url("https://api.github.com/repos/rust-lang/rust", &policy).is_ok()
        );
        assert!(validate_external_url("https://api.github.com/search", &policy).is_ok());
        assert!(validate_external_url("https://api.github.com/search/code", &policy).is_ok());

        assert_eq!(
            validate_external_url("https://api.github.com/user", &policy).unwrap_err(),
            ExternalFetchError::PathNotAllowlisted("/user".to_string())
        );
        assert_eq!(
            validate_external_url("https://api.github.com/search_admin", &policy).unwrap_err(),
            ExternalFetchError::PathNotAllowlisted("/search_admin".to_string())
        );
        // Dot-segment normalization resolves `/repos/../user` -> `/user` and is rejected.
        assert_eq!(
            validate_external_url("https://api.github.com/repos/../user", &policy).unwrap_err(),
            ExternalFetchError::PathNotAllowlisted("/user".to_string())
        );
        // Encoded traversal or semicolon delimiter is rejected.
        assert!(matches!(
            validate_external_url("https://api.github.com/repos/foo/%2e%2e/user", &policy),
            Err(ExternalFetchError::PathNotAllowlisted(_))
        ));
        assert!(matches!(
            validate_external_url("https://api.github.com/repos/foo;admin", &policy),
            Err(ExternalFetchError::PathNotAllowlisted(_))
        ));
    }

    #[cfg(feature = "reqwest")]
    #[tokio::test]
    async fn p4_h1_same_origin_disallowed_path_redirect_rejected_and_never_sends_secret() {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let port = server.address().port();

        Mock::given(method("GET"))
            .and(path("/repos/foo"))
            .and(header("authorization", "Bearer gh-server-secret"))
            .respond_with(ResponseTemplate::new(302).insert_header("Location", "/user"))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/user"))
            .respond_with(ResponseTemplate::new(200).set_body_string("private-user-data"))
            .mount(&server)
            .await;

        let policy = ExternalProviderPolicy::new(vec!["127.0.0.1".to_string()])
            .with_allow_loopback_for_tests(port)
            .with_allowed_path_prefixes(vec!["/repos/".to_string()])
            .with_max_redirects(3)
            .with_injected_header("Authorization", "Bearer gh-server-secret");

        let err = reqwest_client::safe_get_with_policy(
            &format!("{}/repos/foo", server.uri()),
            &policy,
            &[],
            None,
        )
        .await
        .expect_err("same-origin redirect from /repos/foo to /user must be rejected");
        assert_eq!(
            err,
            ExternalFetchError::PathNotAllowlisted("/user".to_string())
        );

        // Verify `/user` was NEVER contacted and never received the server secret.
        let reqs = server.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].url.path(), "/repos/foo");
    }

    #[cfg(feature = "reqwest")]
    #[tokio::test]
    async fn p4_h1_a_b_a_redirect_bounce_never_reattaches_injected_secret() {
        use reqwest::header::{HeaderMap, HeaderValue, LOCATION};
        use reqwest::Method;
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        // 1. Live dual-origin A -> B -> A loopback wiremock test.
        let origin_a = MockServer::start().await;
        let origin_b = MockServer::start().await;
        let port_a = origin_a.address().port();
        let port_b = origin_b.address().port();
        assert_ne!(port_a, port_b);

        Mock::given(method("GET"))
            .and(path("/repos/start"))
            .and(header("authorization", "Bearer origin-a-secret"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("Location", format!("{}/repos/bounce", origin_b.uri())),
            )
            .mount(&origin_a)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/bounce"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("Location", format!("{}/repos/finish", origin_a.uri())),
            )
            .mount(&origin_b)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/finish"))
            .respond_with(ResponseTemplate::new(200).set_body_string("done"))
            .mount(&origin_a)
            .await;

        let policy = ExternalProviderPolicy::new(vec!["127.0.0.1".to_string()])
            .with_allow_loopback_for_tests(port_a)
            .with_allow_loopback_for_tests(port_b)
            .with_allowed_path_prefixes(vec!["/repos/".to_string()])
            .with_max_redirects(3)
            .with_injected_header("Authorization", "Bearer origin-a-secret");

        let resp = reqwest_client::safe_get_with_policy(
            &format!("{}/repos/start", origin_a.uri()),
            &policy,
            &[],
            None,
        )
        .await
        .expect("allowlisted A->B->A redirect chain finishes");
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, b"done");

        let a_reqs = origin_a.received_requests().await.unwrap();
        assert_eq!(a_reqs.len(), 2);
        assert_eq!(a_reqs[0].url.path(), "/repos/start");
        assert_eq!(
            a_reqs[0]
                .headers
                .get("authorization")
                .and_then(|v| v.to_str().ok()),
            Some("Bearer origin-a-secret")
        );
        assert_eq!(a_reqs[1].url.path(), "/repos/finish");
        assert!(
            !a_reqs[1].headers.contains_key("authorization"),
            "A->B->A redirect bounce MUST NOT re-attach injected Authorization on hop 2"
        );

        let b_reqs = origin_b.received_requests().await.unwrap();
        assert_eq!(b_reqs.len(), 1);
        assert!(
            !b_reqs[0].headers.contains_key("authorization"),
            "hop 1 on origin B MUST NOT receive origin A secret"
        );

        // 2. Unit-level verification of monotonic still_same_origin latch in hop loop.
        let public_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)), 443);
        let loop_policy =
            ExternalProviderPolicy::new(vec!["*.example.com".to_string()]).with_max_redirects(3);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let mut flags = Vec::new();
        let loop_resp = external::reqwest_ext::execute_external_hop_loop_with_deadline(
            Method::GET,
            "https://a.example.com/1",
            &loop_policy,
            None,
            deadline,
            |url| {
                let p = loop_policy.clone();
                async move {
                    let v = validate_external_url(&url, &p)?;
                    Ok(pin_resolved_addrs(v, [public_addr])?)
                }
            },
            |_, target, _, still_same_origin| {
                flags.push((target.url.to_string(), still_same_origin));
                async move {
                    let mut headers = HeaderMap::new();
                    match target.url.as_str() {
                        "https://a.example.com/1" => {
                            headers.insert(
                                LOCATION,
                                HeaderValue::from_static("https://b.example.com/2"),
                            );
                            Ok(reqwest_client::SafeResponse {
                                status: 302,
                                headers,
                                body: Vec::new(),
                            })
                        }
                        "https://b.example.com/2" => {
                            headers.insert(
                                LOCATION,
                                HeaderValue::from_static("https://a.example.com/3"),
                            );
                            Ok(reqwest_client::SafeResponse {
                                status: 302,
                                headers,
                                body: Vec::new(),
                            })
                        }
                        "https://a.example.com/3" => Ok(reqwest_client::SafeResponse {
                            status: 200,
                            headers,
                            body: b"ok".to_vec(),
                        }),
                        other => panic!("unexpected hop: {other}"),
                    }
                }
            },
        )
        .await
        .expect("A->B->A hop loop succeeds");
        assert_eq!(loop_resp.status, 200);
        assert_eq!(
            flags,
            vec![
                ("https://a.example.com/1".to_string(), true),
                ("https://b.example.com/2".to_string(), false),
                ("https://a.example.com/3".to_string(), false),
            ]
        );
    }

    #[cfg(feature = "reqwest")]
    #[tokio::test]
    async fn p4_m3_identity_encoding_enforced_and_compressed_responses_rejected() {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let port = server.address().port();

        Mock::given(method("GET"))
            .and(path("/plain"))
            .and(header("accept-encoding", "identity"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Content-Encoding", "identity")
                    .set_body_string("uncompressed"),
            )
            .mount(&server)
            .await;

        for encoding in ["gzip", "br", "deflate", "zstd"] {
            Mock::given(method("GET"))
                .and(path(format!("/enc-{encoding}")))
                .respond_with(
                    ResponseTemplate::new(200)
                        .insert_header("Content-Encoding", encoding)
                        .set_body_bytes(b"compressed-payload".to_vec()),
                )
                .mount(&server)
                .await;
        }

        let policy = ExternalProviderPolicy::new(vec!["127.0.0.1".to_string()])
            .with_allow_loopback_for_tests(port)
            .with_max_response_bytes(4096);

        // Caller trying to send `Accept-Encoding: gzip, br` is stripped and overridden with `identity`.
        let ok = reqwest_client::safe_get_with_policy(
            &format!("{}/plain", server.uri()),
            &policy,
            &[("Accept-Encoding".to_string(), "gzip, br".to_string())],
            None,
        )
        .await
        .expect("identity response must succeed");
        assert_eq!(ok.body, b"uncompressed");

        // Any compressed response (`gzip`, `br`, `deflate`, `zstd`) is rejected before body streaming.
        for encoding in ["gzip", "br", "deflate", "zstd"] {
            let err = reqwest_client::safe_get_with_policy(
                &format!("{}/enc-{encoding}", server.uri()),
                &policy,
                &[],
                None,
            )
            .await
            .expect_err("compressed response must be rejected");
            assert!(
                matches!(
                    err,
                    ExternalFetchError::SafeFetch(SafeFetchError::HttpClient(ref msg))
                        if msg.contains("Content-Encoding")
                ),
                "expected Content-Encoding rejection for {encoding}, got {err:?}"
            );
        }
    }

    #[test]
    fn p4_m4_expanded_forbidden_caller_headers_blocked() {
        for hdr in [
            "accept-encoding",
            "Accept-Encoding",
            "x-http-method-override",
            "X-HTTP-Method-Override",
            "x-method-override",
            "x-original-url",
            "x-rewrite-url",
            "x-subscription-token",
            "X-Subscription-Token",
            "x-cg-demo-api-key",
            "x-cg-pro-api-key",
            "metadata",
            "Metadata",
            "x-aws-ec2-metadata-token",
            "X-AWS-Access-Key",
            "x-caller-identity",
            "X-Caller-Sa",
        ] {
            assert!(
                is_forbidden_caller_header(hdr),
                "is_forbidden_caller_header must block {hdr:?}"
            );
        }
        for allowed in [
            "accept",
            "accept-language",
            "content-type",
            "if-none-match",
            "if-modified-since",
            "x-github-api-version",
        ] {
            assert!(
                !is_forbidden_caller_header(allowed),
                "safe header {allowed:?} must not be classified forbidden"
            );
        }
    }

    #[test]
    fn p4_l1_internal_denylists_wildcard_idna_and_empty_allowed_ports() {
        // Newly added static internal domains: metadata.goog, *.svc, *.localdomain, local.
        let custom_empty_policy = FetchPolicy::strict_domain_only(64 * 1024)
            .with_forbidden_hosts(&[])
            .with_forbidden_host_suffixes(&[]);
        for host in [
            "metadata.goog",
            "compute.metadata.goog",
            "svc",
            "kube-dns.kube-system.svc",
            "localdomain",
            "localhost.localdomain",
            "local",
            "printer.local",
        ] {
            assert!(
                is_internal_domain_host(host),
                "is_internal_domain_host must block {host:?}"
            );
            let url = format!("https://{host}/secret");
            assert!(
                matches!(
                    validate_public_url(&url, &custom_empty_policy),
                    Err(SafeFetchError::ForbiddenHost(_))
                ),
                "validate_public_url must always block {url:?} even with empty custom overrides"
            );
        }

        // Wildcard + IDNA / Unicode dot combinations must be blocked by is_internal_domain_host.
        for wildcard_idna in [
            "*.\u{ff53}\u{ff57}\u{ff41}\u{ff52}\u{ff4d}.\u{ff54}\u{ff49}\u{ff50}\u{ff53}",
            "*\u{3002}swarm\u{3002}tips",
            "*.api\u{3002}shillbot\u{3002}org\u{3002}",
            "*\u{ff0e}metadata\u{ff0e}goog",
            "*..svc",
        ] {
            assert!(
                is_internal_domain_host(wildcard_idna),
                "wildcard-IDNA host {wildcard_idna:?} must be blocked"
            );
        }

        // Empty FetchPolicy::allowed_ports defaults fail-closed to &[443].
        let mut empty_ports_policy = FetchPolicy::strict_domain_only(64 * 1024);
        empty_ports_policy.allowed_ports = &[];
        assert!(validate_public_url("https://example.com/ok", &empty_ports_policy).is_ok());
        assert_eq!(
            validate_public_url("https://example.com:8443/ok", &empty_ports_policy).unwrap_err(),
            SafeFetchError::DisallowedPort(8443)
        );
    }

    #[cfg(feature = "reqwest")]
    #[tokio::test]
    async fn p4_l1_fail_closed_dns_resolver_and_post_redirect_clears_content_type() {
        use reqwest::dns::{Name, Resolve};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        // 1. Fail-closed PinnedHostResolver resolves ONLY the pinned host (case-insensitive) and refuses others.
        let pinned_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)), 443);
        let resolver = reqwest_client::PinnedHostResolver::new("api.example.com", &[pinned_addr]);
        let ok_addrs: Vec<SocketAddr> = resolver
            .resolve("API.EXAMPLE.COM".parse::<Name>().unwrap())
            .await
            .expect("pinned host resolves")
            .collect();
        assert_eq!(ok_addrs, vec![pinned_addr]);

        let refused = resolver
            .resolve("other.example.com".parse::<Name>().unwrap())
            .await;
        assert!(
            refused.is_err(),
            "PinnedHostResolver must fail closed for any unpinned hostname"
        );

        let deny_all = reqwest_client::DenyAllDnsResolver;
        assert!(deny_all
            .resolve("example.com".parse::<Name>().unwrap())
            .await
            .is_err());

        // 2. 301..=303 POST->GET redirect clears stale Content-Type; 307 preserves it.
        let server = MockServer::start().await;
        let port = server.address().port();

        Mock::given(method("POST"))
            .and(path("/r303"))
            .respond_with(ResponseTemplate::new(303).insert_header("Location", "/after-303"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/after-303"))
            .respond_with(ResponseTemplate::new(200).set_body_string("get-ok"))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/r307"))
            .respond_with(ResponseTemplate::new(307).insert_header("Location", "/after-307"))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/after-307"))
            .respond_with(ResponseTemplate::new(200).set_body_string("post-ok"))
            .mount(&server)
            .await;

        let policy = ExternalProviderPolicy::new(vec!["127.0.0.1".to_string()])
            .with_allow_loopback_for_tests(port)
            .with_max_redirects(2);

        let r303 = reqwest_client::safe_post_with_policy(
            &format!("{}/r303", server.uri()),
            &policy,
            &[],
            b"{\"a\":1}",
            Some("application/json"),
            None,
        )
        .await
        .expect("303 redirect succeeds");
        assert_eq!(r303.body, b"get-ok");

        let r307 = reqwest_client::safe_post_with_policy(
            &format!("{}/r307", server.uri()),
            &policy,
            &[],
            b"{\"a\":1}",
            Some("application/json"),
            None,
        )
        .await
        .expect("307 redirect succeeds");
        assert_eq!(r307.body, b"post-ok");

        let reqs = server.received_requests().await.unwrap();
        let after_303 = reqs
            .iter()
            .find(|r| r.url.path() == "/after-303")
            .expect("saw /after-303");
        assert!(
            !after_303.headers.contains_key("content-type"),
            "303 POST->GET downgrade must clear Content-Type header"
        );

        let after_307 = reqs
            .iter()
            .find(|r| r.url.path() == "/after-307")
            .expect("saw /after-307");
        assert_eq!(
            after_307
                .headers
                .get("content-type")
                .and_then(|v| v.to_str().ok()),
            Some("application/json"),
            "307 POST redirect must preserve Content-Type header"
        );
    }
}

#[allow(unexpected_cfgs)]
mod kani_proofs {
    #[cfg(kani)]
    mod proofs {
        use super::super::*;

        /// Exhaustive across all 2^32 IPv4 addresses: private, loopback, link-local / cloud
        /// metadata, CGNAT, zero-network, benchmarking, multicast, broadcast, and reserved
        /// ranges are ALWAYS classified as non-global.
        #[kani::proof]
        fn verify_ipv4_ssrf_ranges_always_rejected() {
            let a: u8 = kani::any();
            let b: u8 = kani::any();
            let c: u8 = kani::any();
            let d: u8 = kani::any();
            let ip = Ipv4Addr::new(a, b, c, d);
            let non_global = ipv4_is_non_global(ip);

            // 0.0.0.0/8 ("this network")
            if a == 0 {
                assert!(non_global);
            }
            // 10.0.0.0/8 (RFC 1918 private)
            if a == 10 {
                assert!(non_global);
            }
            // 100.64.0.0/10 (RFC 6598 CGNAT: 100.64..=100.127)
            if a == 100 && (64..=127).contains(&b) {
                assert!(non_global);
            }
            // 127.0.0.0/8 (loopback)
            if a == 127 {
                assert!(non_global);
            }
            // 169.254.0.0/16 (link-local & cloud metadata 169.254.169.254)
            if a == 169 && b == 254 {
                assert!(non_global);
            }
            // 172.16.0.0/12 (RFC 1918 private: 172.16..=172.31)
            if a == 172 && (16..=31).contains(&b) {
                assert!(non_global);
            }
            // 192.168.0.0/16 (RFC 1918 private)
            if a == 192 && b == 168 {
                assert!(non_global);
            }
            // 198.18.0.0/15 (RFC 2544 benchmarking)
            if a == 198 && (b == 18 || b == 19) {
                assert!(non_global);
            }
            // 224.0.0.0/4 (multicast) and 240.0.0.0/4 (reserved + 255.255.255.255 broadcast)
            if a >= 224 {
                assert!(non_global);
            }
        }

        /// Exhaustive across all 2^128 IPv6 addresses: unspecified, loopback, unique-local
        /// (`fc00::/7`), link-local (`fe80::/10`), multicast (`ff00::/8`), Teredo,
        /// documentation (`2001:db8::/32`), discard (`100::/64`), and IPv4-compatible
        /// (`::a.b.c.d`) addresses are ALWAYS rejected.
        #[kani::proof]
        fn verify_ipv6_ssrf_ranges_always_rejected() {
            let s: [u16; 8] = kani::any();
            let ip = Ipv6Addr::new(s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]);
            let non_global = ipv6_is_non_global(ip);

            // :: (unspecified) and ::1 (loopback) and ::a.b.c.d (IPv4-compatible)
            if s[0] == 0 && s[1] == 0 && s[2] == 0 && s[3] == 0 && s[4] == 0 && s[5] == 0 {
                assert!(non_global);
            }
            // fc00::/7 unique-local
            if (s[0] & 0xfe00) == 0xfc00 {
                assert!(non_global);
            }
            // fe80::/10 link-local
            if (s[0] & 0xffc0) == 0xfe80 {
                assert!(non_global);
            }
            // ff00::/8 multicast
            if (s[0] & 0xff00) == 0xff00 {
                assert!(non_global);
            }
            // 2001:db8::/32 documentation & 2001::/23 IETF protocol assignments
            if s[0] == 0x2001 && (s[1] == 0x0db8 || (s[1] & 0xfe00) == 0x0000) {
                assert!(non_global);
            }
            // 3fff::/20 documentation (RFC 9637)
            if s[0] == 0x3fff && (s[1] & 0xf000) == 0x0000 {
                assert!(non_global);
            }
        }

        /// Exhaustive across all 2^32 IPv4 addresses embedded inside IPv6:
        /// - IPv4-mapped `::ffff:a.b.c.d` matches `ipv4_is_non_global` identically,
        /// - NAT64 `64:ff9b::a.b.c.d` and `64:ff9b:1::/48` reject every embedded IPv4,
        /// - 6to4 `2002:aabb:ccdd::/48` rejects every non-global IPv4.
        #[kani::proof]
        fn verify_ipv6_embedded_ipv4_ssrf_rejected() {
            let a: u8 = kani::any();
            let b: u8 = kani::any();
            let c: u8 = kani::any();
            let d: u8 = kani::any();
            let v4 = Ipv4Addr::new(a, b, c, d);
            let v4_blocked = ipv4_is_non_global(v4);

            // ::ffff:a.b.c.d (IPv4-mapped IPv6, e.g. ::ffff:127.0.0.1 / ::ffff:169.254.169.254)
            let mapped = v4.to_ipv6_mapped();
            assert!(ipv6_is_non_global(mapped) == v4_blocked);

            let hi = u16::from_be_bytes([a, b]);
            let lo = u16::from_be_bytes([c, d]);
            // NAT64 well-known prefix 64:ff9b::/96
            let nat64 = Ipv6Addr::new(0x0064, 0xff9b, 0, 0, 0, 0, hi, lo);
            if v4_blocked {
                assert!(ipv6_is_non_global(nat64));
            }
            // NAT64 local-use prefix 64:ff9b:1::/48 (RFC 8215)
            let nat64_local = Ipv6Addr::new(0x0064, 0xff9b, 0x0001, 0, 0, 0, hi, lo);
            assert!(ipv6_is_non_global(nat64_local));
            // 6to4 2002::/16 with arbitrary suffix
            let tail: [u16; 5] = kani::any();
            let six_to_four =
                Ipv6Addr::new(0x2002, hi, lo, tail[0], tail[1], tail[2], tail[3], tail[4]);
            if v4_blocked {
                assert!(ipv6_is_non_global(six_to_four));
            }
        }

        #[kani::proof]
        fn verify_ip_is_non_global_dispatch() {
            let is_v6: bool = kani::any();
            if is_v6 {
                let s: [u16; 8] = kani::any();
                let v6 = Ipv6Addr::new(s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]);
                assert!(ip_is_non_global(IpAddr::V6(v6)) == ipv6_is_non_global(v6));
            } else {
                let o: [u8; 4] = kani::any();
                let v4 = Ipv4Addr::new(o[0], o[1], o[2], o[3]);
                assert!(ip_is_non_global(IpAddr::V4(v4)) == ipv4_is_non_global(v4));
            }
        }
    }
}
