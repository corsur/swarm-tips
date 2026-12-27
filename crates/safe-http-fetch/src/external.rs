use crate::{
    host_matches_domain_or_subdomain, ip_is_non_global, is_internal_domain_host,
    normalize_host_for_denylist, pin_resolved_addrs, PinnedPublicTarget, SafeFetchError,
    ValidatedUrl, DEFAULT_MAX_REDIRECTS, DEFAULT_MAX_URL_BYTES,
};
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use url::{Host, Url};

/// Default request body byte ceiling for external provider calls (64 KiB).
pub const DEFAULT_EXTERNAL_MAX_REQUEST_BYTES: usize = 64 * 1024;
/// Hard non-overridable request body byte ceiling for external provider calls (64 KiB).
pub const HARD_MAX_EXTERNAL_REQUEST_BYTES: usize = 64 * 1024;
/// Default response body byte ceiling for external provider calls (256 KiB).
pub const DEFAULT_EXTERNAL_MAX_RESPONSE_BYTES: usize = 256 * 1024;
/// Hard non-overridable response body byte ceiling for external provider calls (1 MiB).
pub const HARD_MAX_EXTERNAL_RESPONSE_BYTES: usize = 1024 * 1024;
/// Default wall-clock total timeout for external provider calls.
pub const DEFAULT_EXTERNAL_TIMEOUT: Duration = Duration::from_secs(15);
/// Default connect/read timeout per hop for external provider calls.
pub const DEFAULT_EXTERNAL_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

const FORBIDDEN_CALLER_HEADERS_EXACT: &[&str] = &[
    "accept-encoding",
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
    "host",
    "forwarded",
    "x-real-ip",
    "metadata",
    "metadata-flavor",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "te",
    "trailer",
    "upgrade",
    "mcp-session-id",
    "x-inbox-session",
    "x-api-key",
    "x-http-method-override",
    "x-method-override",
    "x-original-url",
    "x-rewrite-url",
    "x-subscription-token",
    "x-cg-demo-api-key",
    "x-cg-pro-api-key",
];

const FORBIDDEN_CALLER_HEADER_PREFIXES: &[&str] = &[
    "x-forwarded-",
    "proxy-",
    "x-swarm-",
    "x-shillbot-",
    "x-coordination-",
    "x-internal-",
    "x-egress-",
    "x-goog-",
    "x-cloud-",
    "x-aws-",
    "x-caller-",
];

/// Returns `true` if `name` is a sensitive, hop-by-hop, proxy, or internal Swarm/GCP header
/// that MUST NEVER be forwarded from an untrusted caller to an external provider.
pub fn is_forbidden_caller_header(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    FORBIDDEN_CALLER_HEADERS_EXACT.contains(&lower.as_str())
        || FORBIDDEN_CALLER_HEADER_PREFIXES
            .iter()
            .any(|prefix| lower.starts_with(prefix))
}

/// Segment-boundary path prefix match:
/// - If `prefix` ends with `/` (e.g. `"/repos/"` or `"/"`), matches any path starting with `prefix`.
/// - Otherwise (e.g. `"/search"`), matches ONLY exact `path == prefix` OR `path` starting with
///   `"{prefix}/"` (NEVER `"/search_admin"` or `"/search2"`).
pub fn path_matches_allowed_prefix(path: &str, prefix: &str) -> bool {
    if prefix.is_empty() || !prefix.starts_with('/') || !path.starts_with('/') {
        return false;
    }
    if prefix.ends_with('/') {
        path.starts_with(prefix)
    } else {
        path.strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }
}

fn validate_allowed_path_prefix_entry(prefix: &str) -> Result<(), ExternalFetchError> {
    if prefix.is_empty() || !prefix.starts_with('/') {
        return Err(ExternalFetchError::InvalidPolicy(format!(
            "allowed_path_prefixes entry {prefix:?} must start with '/'"
        )));
    }
    if prefix.chars().any(|c| c.is_whitespace() || c.is_control())
        || prefix.contains(['?', '#', '\\', ';'])
        || prefix.contains("//")
        || prefix.split('/').any(|seg| seg == "." || seg == "..")
    {
        return Err(ExternalFetchError::InvalidPolicy(format!(
            "allowed_path_prefixes entry {prefix:?} contains invalid path characters or traversal"
        )));
    }
    Ok(())
}

fn raw_path_slice(raw: &str) -> &str {
    let after_scheme = raw.split_once("://").map(|(_, rest)| rest).unwrap_or(raw);
    let before_qf = after_scheme.split(['?', '#']).next().unwrap_or("");
    match before_qf.find('/') {
        Some(idx) => &before_qf[idx..],
        None => "",
    }
}

fn path_contains_encoded_traversal_or_delim(path: &str) -> bool {
    if path.contains(['\\', ';']) {
        return true;
    }
    let lower = path.to_ascii_lowercase();
    for forbidden in [
        "%2e", "%2f", "%5c", "%00", "%0a", "%0d", "%3b", "%3f", "%23", "%25",
    ] {
        if lower.contains(forbidden) {
            return true;
        }
    }
    false
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ExternalFetchError {
    #[error(transparent)]
    SafeFetch(#[from] SafeFetchError),
    #[error("invalid external provider policy: {0}")]
    InvalidPolicy(String),
    #[error("host {0:?} is not in provider allowlist")]
    HostNotAllowlisted(String),
    #[error("path {0:?} is not in provider allowed_path_prefixes")]
    PathNotAllowlisted(String),
    #[error("request body exceeds {max} bytes")]
    RequestTooLarge { max: usize },
    #[error("http method {0:?} is not allowed")]
    MethodNotAllowed(String),
    #[error("caller header {0:?} is forbidden")]
    ForbiddenHeader(String),
    #[error("invalid header: {0}")]
    InvalidHeader(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ParsedHostPattern {
    ExactDomain(String),
    WildcardSubdomain(String),
    #[cfg(any(test, feature = "test-loopback"))]
    LoopbackIp(IpAddr),
}

fn parse_host_pattern(
    raw: &str,
    #[cfg(any(test, feature = "test-loopback"))] allow_loopback: bool,
) -> Result<ParsedHostPattern, ExternalFetchError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ExternalFetchError::InvalidPolicy(
            "allowed_hosts entry must not be empty".to_string(),
        ));
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(ExternalFetchError::InvalidPolicy(format!(
            "allowed_hosts entry {trimmed:?} contains whitespace or control characters"
        )));
    }
    if trimmed.ends_with('.') || trimmed.ends_with(['\u{3002}', '\u{ff0e}', '\u{ff61}']) {
        return Err(ExternalFetchError::SafeFetch(
            SafeFetchError::ForbiddenHost(trimmed.to_ascii_lowercase()),
        ));
    }

    if let Some(base) = trimmed.strip_prefix("*.") {
        if base.is_empty() || base.contains('*') || base.starts_with('.') {
            return Err(ExternalFetchError::InvalidPolicy(format!(
                "invalid wildcard host pattern {trimmed:?}"
            )));
        }
        let normalized = normalize_host_for_denylist(base).ok_or_else(|| {
            ExternalFetchError::InvalidPolicy(format!("invalid wildcard base domain {trimmed:?}"))
        })?;
        // Refuse overly broad single-label wildcards such as `*.com` or `*.org`.
        if !normalized.contains('.') {
            return Err(ExternalFetchError::InvalidPolicy(format!(
                "wildcard host pattern {trimmed:?} must specify at least a two-label base domain"
            )));
        }
        if is_internal_domain_host(&normalized) {
            return Err(ExternalFetchError::SafeFetch(
                SafeFetchError::ForbiddenHost(normalized),
            ));
        }
        return Ok(ParsedHostPattern::WildcardSubdomain(normalized));
    }

    if trimmed.contains('*') {
        return Err(ExternalFetchError::InvalidPolicy(format!(
            "wildcards are only supported as a leading `*.` subdomain prefix: {trimmed:?}"
        )));
    }

    match Host::parse(trimmed) {
        Ok(Host::Domain(domain)) => {
            let lower = domain.to_ascii_lowercase();
            if lower.ends_with('.') || lower.is_empty() {
                return Err(ExternalFetchError::SafeFetch(
                    SafeFetchError::ForbiddenHost(lower),
                ));
            }
            if is_internal_domain_host(&lower) {
                return Err(ExternalFetchError::SafeFetch(
                    SafeFetchError::ForbiddenHost(lower),
                ));
            }
            if lower.parse::<IpAddr>().is_ok() {
                return Err(ExternalFetchError::SafeFetch(
                    SafeFetchError::IpLiteralDisallowed,
                ));
            }
            Ok(ParsedHostPattern::ExactDomain(lower))
        }
        Ok(Host::Ipv4(v4)) => {
            let ip = IpAddr::V4(v4);
            #[cfg(any(test, feature = "test-loopback"))]
            if allow_loopback && ip.is_loopback() {
                return Ok(ParsedHostPattern::LoopbackIp(ip));
            }
            if ip_is_non_global(ip) {
                Err(ExternalFetchError::SafeFetch(
                    SafeFetchError::ForbiddenAddress(ip),
                ))
            } else {
                Err(ExternalFetchError::SafeFetch(
                    SafeFetchError::IpLiteralDisallowed,
                ))
            }
        }
        Ok(Host::Ipv6(v6)) => {
            let ip = IpAddr::V6(v6);
            #[cfg(any(test, feature = "test-loopback"))]
            if allow_loopback && ip.is_loopback() {
                return Ok(ParsedHostPattern::LoopbackIp(ip));
            }
            if ip_is_non_global(ip) {
                Err(ExternalFetchError::SafeFetch(
                    SafeFetchError::ForbiddenAddress(ip),
                ))
            } else {
                Err(ExternalFetchError::SafeFetch(
                    SafeFetchError::IpLiteralDisallowed,
                ))
            }
        }
        Err(_) => Err(ExternalFetchError::InvalidPolicy(format!(
            "invalid host pattern {trimmed:?}"
        ))),
    }
}

/// Validate a single `allowed_hosts` entry (exact host or `*.example.com` wildcard)
/// against syntax rules and the un-overridable internal-domain denylist.
pub fn validate_allowed_host_pattern(pattern: &str) -> Result<String, ExternalFetchError> {
    match parse_host_pattern(
        pattern,
        #[cfg(any(test, feature = "test-loopback"))]
        false,
    )? {
        ParsedHostPattern::ExactDomain(d) => Ok(d),
        ParsedHostPattern::WildcardSubdomain(base) => Ok(format!("*.{base}")),
        #[cfg(any(test, feature = "test-loopback"))]
        ParsedHostPattern::LoopbackIp(_) => Err(ExternalFetchError::SafeFetch(
            SafeFetchError::IpLiteralDisallowed,
        )),
    }
}

/// Strict outbound policy for declarative external provider calls.
///
/// Enforces:
/// - Explicit destination host allowlist (`allowed_hosts`, exact or `*.example.com` subdomain)
/// - Un-overridable internal-domain denylist (`swarm.tips`, `shillbot.org`, `coordination.game`,
///   `*.run.app`, `*.internal`, `*.googleapis.com`, etc.) evaluated BEFORE the allowlist
/// - HTTPS-only scheme in production (loopback HTTP opt-in exists only under `cfg(test)` or the
///   non-default `test-loopback` feature)
/// - Bounded request bodies (`<= 64 KiB` hard ceiling) and streaming responses (`<= 1 MiB` hard ceiling)
/// - Stripping of caller `Authorization` / `Cookie` / `Host` / proxy / internal Swarm headers,
///   injecting only explicit provider-side `injected_headers` on same-origin requests
#[derive(Clone)]
pub struct ExternalProviderPolicy {
    pub allowed_hosts: Vec<String>,
    /// Optional segment-boundary path prefix allowlist enforced on every request and redirect hop.
    /// Empty means any path is permitted.
    pub allowed_path_prefixes: Vec<String>,
    pub allowed_schemes: Vec<String>,
    pub allowed_ports: Vec<u16>,
    pub max_url_bytes: usize,
    pub max_request_bytes: usize,
    pub max_response_bytes: usize,
    pub connect_timeout: Duration,
    pub timeout: Duration,
    pub max_redirects: usize,
    pub injected_headers: Vec<(String, String)>,
    #[cfg(any(test, feature = "test-loopback"))]
    allow_loopback_for_tests: bool,
}

impl fmt::Debug for ExternalProviderPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let injected_names: Vec<&str> = self
            .injected_headers
            .iter()
            .map(|(k, _)| k.as_str())
            .collect();
        let mut s = f.debug_struct("ExternalProviderPolicy");
        s.field("allowed_hosts", &self.allowed_hosts)
            .field("allowed_path_prefixes", &self.allowed_path_prefixes)
            .field("allowed_schemes", &self.allowed_schemes)
            .field("allowed_ports", &self.allowed_ports)
            .field("max_url_bytes", &self.max_url_bytes)
            .field("max_request_bytes", &self.max_request_bytes)
            .field("max_response_bytes", &self.max_response_bytes)
            .field("connect_timeout", &self.connect_timeout)
            .field("timeout", &self.timeout)
            .field("max_redirects", &self.max_redirects)
            .field("injected_header_names", &injected_names);
        #[cfg(any(test, feature = "test-loopback"))]
        s.field("allow_loopback_for_tests", &self.allow_loopback_for_tests);
        s.finish()
    }
}

impl ExternalProviderPolicy {
    /// Construct a default HTTPS-only, bounded external provider policy for `allowed_hosts`.
    pub fn new(allowed_hosts: Vec<String>) -> Self {
        Self {
            allowed_hosts,
            allowed_path_prefixes: Vec::new(),
            allowed_schemes: vec!["https".to_string()],
            allowed_ports: vec![443],
            max_url_bytes: DEFAULT_MAX_URL_BYTES,
            max_request_bytes: DEFAULT_EXTERNAL_MAX_REQUEST_BYTES,
            max_response_bytes: DEFAULT_EXTERNAL_MAX_RESPONSE_BYTES,
            connect_timeout: DEFAULT_EXTERNAL_CONNECT_TIMEOUT,
            timeout: DEFAULT_EXTERNAL_TIMEOUT,
            max_redirects: DEFAULT_MAX_REDIRECTS,
            injected_headers: Vec::new(),
            #[cfg(any(test, feature = "test-loopback"))]
            allow_loopback_for_tests: false,
        }
    }

    pub fn with_allowed_path_prefixes(mut self, allowed_path_prefixes: Vec<String>) -> Self {
        self.allowed_path_prefixes = allowed_path_prefixes;
        self
    }

    pub fn with_max_request_bytes(mut self, max_request_bytes: usize) -> Self {
        self.max_request_bytes = max_request_bytes.min(HARD_MAX_EXTERNAL_REQUEST_BYTES);
        self
    }

    pub fn with_max_response_bytes(mut self, max_response_bytes: usize) -> Self {
        self.max_response_bytes = max_response_bytes.min(HARD_MAX_EXTERNAL_RESPONSE_BYTES);
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_connect_timeout(mut self, connect_timeout: Duration) -> Self {
        self.connect_timeout = connect_timeout;
        self
    }

    pub fn with_max_redirects(mut self, max_redirects: usize) -> Self {
        self.max_redirects = max_redirects;
        self
    }

    pub fn with_injected_header(
        mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        self.injected_headers.push((name.into(), value.into()));
        self
    }

    /// Test-only opt-in hook allowing loopback HTTP (`http://127.0.0.1:<port>` or `http://[::1]:<port>`)
    /// when `127.0.0.1` / `::1` is explicitly listed in `allowed_hosts`.
    /// Never compiled into production builds without `cfg(test)` or explicit `test-loopback` feature.
    #[cfg(any(test, feature = "test-loopback"))]
    pub fn with_allow_loopback_for_tests(mut self, port: u16) -> Self {
        self.allow_loopback_for_tests = true;
        if !self
            .allowed_schemes
            .iter()
            .any(|s| s.eq_ignore_ascii_case("http"))
        {
            self.allowed_schemes.push("http".to_string());
        }
        if !self.allowed_ports.contains(&port) {
            self.allowed_ports.push(port);
        }
        self
    }

    #[cfg(any(test, feature = "test-loopback"))]
    pub fn loopback_allowed_for_tests(&self) -> bool {
        self.allow_loopback_for_tests
    }

    /// Effective request byte ceiling (always clamped to `<= HARD_MAX_EXTERNAL_REQUEST_BYTES`).
    pub fn effective_max_request_bytes(&self) -> usize {
        self.max_request_bytes.min(HARD_MAX_EXTERNAL_REQUEST_BYTES)
    }

    /// Effective response byte ceiling (always clamped to `<= HARD_MAX_EXTERNAL_RESPONSE_BYTES`).
    pub fn effective_max_response_bytes(&self) -> usize {
        self.max_response_bytes
            .min(HARD_MAX_EXTERNAL_RESPONSE_BYTES)
    }

    fn parsed_patterns(&self) -> Result<Vec<ParsedHostPattern>, ExternalFetchError> {
        if self.allowed_hosts.is_empty() {
            return Err(ExternalFetchError::InvalidPolicy(
                "allowed_hosts must not be empty".to_string(),
            ));
        }
        let mut out = Vec::with_capacity(self.allowed_hosts.len());
        for entry in &self.allowed_hosts {
            out.push(parse_host_pattern(
                entry,
                #[cfg(any(test, feature = "test-loopback"))]
                self.allow_loopback_for_tests,
            )?);
        }
        Ok(out)
    }

    /// Validate that this policy has a non-empty, syntactically valid allowlist containing zero
    /// internal-denylist domains and valid scheme/path-prefix configuration.
    pub fn validate(&self) -> Result<(), ExternalFetchError> {
        if self.allowed_schemes.is_empty() {
            return Err(ExternalFetchError::InvalidPolicy(
                "allowed_schemes must not be empty".to_string(),
            ));
        }
        for scheme in &self.allowed_schemes {
            let s = scheme.to_ascii_lowercase();
            #[cfg(any(test, feature = "test-loopback"))]
            let allowed = s == "https" || (s == "http" && self.allow_loopback_for_tests);
            #[cfg(not(any(test, feature = "test-loopback")))]
            let allowed = s == "https";
            if !allowed {
                return Err(ExternalFetchError::InvalidPolicy(format!(
                    "scheme {scheme:?} is not permitted in ExternalProviderPolicy"
                )));
            }
        }
        if self.effective_max_response_bytes() == 0 {
            return Err(ExternalFetchError::InvalidPolicy(
                "max_response_bytes must be > 0".to_string(),
            ));
        }
        for prefix in &self.allowed_path_prefixes {
            validate_allowed_path_prefix_entry(prefix)?;
        }
        let _ = self.parsed_patterns()?;
        Ok(())
    }

    /// Returns `true` if `host` is NOT an internal/forbidden domain AND matches at least one
    /// valid entry in `allowed_hosts`.
    pub fn host_matches_allowlist(&self, raw_host: &str) -> bool {
        let Some(norm) = normalize_host_for_denylist(raw_host) else {
            return false;
        };
        if raw_host.trim().ends_with('.')
            || raw_host
                .trim()
                .ends_with(['\u{3002}', '\u{ff0e}', '\u{ff61}'])
        {
            return false;
        }
        if is_internal_domain_host(&norm) {
            return false;
        }
        let Ok(patterns) = self.parsed_patterns() else {
            return false;
        };
        patterns.iter().any(|pat| match pat {
            ParsedHostPattern::ExactDomain(exact) => norm == *exact,
            ParsedHostPattern::WildcardSubdomain(base) => {
                norm != *base && host_matches_domain_or_subdomain(&norm, base)
            }
            #[cfg(any(test, feature = "test-loopback"))]
            ParsedHostPattern::LoopbackIp(_) => false,
        })
    }

    #[cfg(any(test, feature = "test-loopback"))]
    fn loopback_ip_matches_allowlist(&self, ip: IpAddr) -> bool {
        if !self.allow_loopback_for_tests || !ip.is_loopback() {
            return false;
        }
        let Ok(patterns) = self.parsed_patterns() else {
            return false;
        };
        patterns
            .iter()
            .any(|pat| matches!(pat, ParsedHostPattern::LoopbackIp(allowed) if *allowed == ip))
    }
}

/// Pure, synchronous external-provider URL validation (no DNS I/O).
///
/// Always checks the internal-domain denylist BEFORE `policy.allowed_hosts`, so an allowlist
/// can never permit `swarm.tips`, `shillbot.org`, `coordination.game`, `*.run.app`, `*.internal`,
/// or `*.googleapis.com`.
pub fn validate_external_url(
    raw: &str,
    policy: &ExternalProviderPolicy,
) -> Result<ValidatedUrl, ExternalFetchError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(SafeFetchError::EmptyUrl.into());
    }
    if raw.len() > policy.max_url_bytes {
        return Err(SafeFetchError::UrlTooLong {
            max: policy.max_url_bytes,
        }
        .into());
    }
    let parsed = Url::parse(raw).map_err(|e| SafeFetchError::InvalidUrl(e.to_string()))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(SafeFetchError::EmbeddedCredentials.into());
    }

    let scheme = parsed.scheme().to_ascii_lowercase();
    let scheme_in_policy = policy
        .allowed_schemes
        .iter()
        .any(|s| s.eq_ignore_ascii_case(&scheme));

    let is_loopback_http = {
        #[cfg(any(test, feature = "test-loopback"))]
        {
            scheme == "http" && policy.allow_loopback_for_tests && scheme_in_policy
        }
        #[cfg(not(any(test, feature = "test-loopback")))]
        {
            false
        }
    };

    let scheme_ok = is_loopback_http || (scheme == "https" && scheme_in_policy);
    if !scheme_ok {
        return Err(SafeFetchError::NonHttpsScheme.into());
    }

    let port = parsed
        .port_or_known_default()
        .ok_or(SafeFetchError::MissingHost)?;
    let port_allowed = if policy.allowed_ports.is_empty() {
        port == 443
    } else {
        policy.allowed_ports.contains(&port)
    };

    let validated = match parsed.host() {
        None => return Err(SafeFetchError::MissingHost.into()),
        Some(Host::Domain(domain)) => {
            // Even in loopback test mode, HTTP scheme is strictly restricted to loopback IP literals.
            if scheme != "https" {
                return Err(SafeFetchError::NonHttpsScheme.into());
            }
            let lower = domain.to_ascii_lowercase();
            let stripped = lower.trim_end_matches('.');
            if stripped.is_empty() || lower.ends_with('.') {
                return Err(SafeFetchError::ForbiddenHost(lower).into());
            }
            // Un-overridable internal-domain denylist check runs BEFORE allowlist check.
            if is_internal_domain_host(&lower) {
                return Err(SafeFetchError::ForbiddenHost(lower).into());
            }
            if stripped.parse::<IpAddr>().is_ok() {
                return Err(SafeFetchError::IpLiteralDisallowed.into());
            }
            // Validate policy patterns and require explicit allowlist match.
            policy.validate()?;
            if !policy.host_matches_allowlist(&lower) {
                return Err(ExternalFetchError::HostNotAllowlisted(lower));
            }
            ValidatedUrl {
                url: parsed,
                host: lower,
                port,
                is_domain: true,
            }
        }
        Some(Host::Ipv4(v4)) => {
            let ip = IpAddr::V4(v4);
            #[cfg(any(test, feature = "test-loopback"))]
            if policy.loopback_ip_matches_allowlist(ip) {
                policy.validate()?;
                ValidatedUrl {
                    url: parsed,
                    host: v4.to_string(),
                    port,
                    is_domain: false,
                }
            } else if ip_is_non_global(ip) {
                return Err(SafeFetchError::ForbiddenAddress(ip).into());
            } else {
                return Err(SafeFetchError::IpLiteralDisallowed.into());
            }
            #[cfg(not(any(test, feature = "test-loopback")))]
            {
                if ip_is_non_global(ip) {
                    return Err(SafeFetchError::ForbiddenAddress(ip).into());
                }
                return Err(SafeFetchError::IpLiteralDisallowed.into());
            }
        }
        Some(Host::Ipv6(v6)) => {
            let ip = IpAddr::V6(v6);
            #[cfg(any(test, feature = "test-loopback"))]
            if policy.loopback_ip_matches_allowlist(ip) {
                policy.validate()?;
                ValidatedUrl {
                    url: parsed,
                    host: format!("[{v6}]"),
                    port,
                    is_domain: false,
                }
            } else if ip_is_non_global(ip) {
                return Err(SafeFetchError::ForbiddenAddress(ip).into());
            } else {
                return Err(SafeFetchError::IpLiteralDisallowed.into());
            }
            #[cfg(not(any(test, feature = "test-loopback")))]
            {
                if ip_is_non_global(ip) {
                    return Err(SafeFetchError::ForbiddenAddress(ip).into());
                }
                return Err(SafeFetchError::IpLiteralDisallowed.into());
            }
        }
    };

    if !port_allowed {
        return Err(SafeFetchError::DisallowedPort(port).into());
    }
    if !policy.allowed_path_prefixes.is_empty() {
        let raw_path = raw_path_slice(raw);
        let target_path = validated.url.path();
        if path_contains_encoded_traversal_or_delim(raw_path)
            || path_contains_encoded_traversal_or_delim(target_path)
            || !policy
                .allowed_path_prefixes
                .iter()
                .any(|prefix| path_matches_allowed_prefix(target_path, prefix))
        {
            return Err(ExternalFetchError::PathNotAllowlisted(
                target_path.to_string(),
            ));
        }
    }
    Ok(validated)
}

/// Validate `raw_url` against `ExternalProviderPolicy` (internal-domain denylist + allowlist),
/// resolve DNS once under timeout, verify every resolved IP is globally routable, and return
/// socket addresses ready for pinning.
pub async fn resolve_and_pin_external_url(
    raw_url: &str,
    policy: &ExternalProviderPolicy,
) -> Result<PinnedPublicTarget, ExternalFetchError> {
    let deadline = tokio::time::Instant::now() + policy.timeout;
    resolve_and_pin_external_url_before(raw_url, policy, deadline).await
}

/// Validate `raw_url` against `ExternalProviderPolicy` and resolve/pin DNS before `deadline`.
pub async fn resolve_and_pin_external_url_before(
    raw_url: &str,
    policy: &ExternalProviderPolicy,
    deadline: tokio::time::Instant,
) -> Result<PinnedPublicTarget, ExternalFetchError> {
    let validated = validate_external_url(raw_url, policy)?;
    if !validated.is_domain {
        let ip: IpAddr = match validated.url.host() {
            Some(Host::Ipv4(v4)) => IpAddr::V4(v4),
            Some(Host::Ipv6(v6)) => IpAddr::V6(v6),
            _ => return Err(SafeFetchError::MissingHost.into()),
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
        return Err(SafeFetchError::HttpClient("total fetch timeout exceeded".to_string()).into());
    }
    let dns_budget = policy.connect_timeout.min(remaining);
    let lookup_fut = tokio::net::lookup_host((validated.host.as_str(), validated.port));
    let resolved: Vec<SocketAddr> = tokio::time::timeout(dns_budget, lookup_fut)
        .await
        .map_err(|_| SafeFetchError::DnsResolutionFailed("dns lookup timed out".to_string()))?
        .map_err(|e| SafeFetchError::DnsResolutionFailed(e.to_string()))?
        .take(16)
        .collect();

    Ok(pin_resolved_addrs(validated, resolved)?)
}

#[cfg(feature = "reqwest")]
pub mod reqwest_ext {
    use super::{
        is_forbidden_caller_header, resolve_and_pin_external_url_before, ExternalFetchError,
        ExternalProviderPolicy,
    };
    use crate::reqwest_client::{apply_fail_closed_dns_pin, read_response_bounded, SafeResponse};
    use crate::{join_redirect_location, PinnedPublicTarget, SafeFetchError};
    use reqwest::header::{
        HeaderMap, HeaderName, HeaderValue, ACCEPT_ENCODING, CONTENT_TYPE, LOCATION,
    };
    use reqwest::Method;
    use std::future::Future;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn is_redirect_status(status: u16) -> bool {
        matches!(status, 301 | 302 | 303 | 307 | 308)
    }

    fn url_origin_key(url: &url::Url) -> (String, String, u16) {
        (
            url.scheme().to_ascii_lowercase(),
            url.host_str().unwrap_or("").to_ascii_lowercase(),
            url.port_or_known_default().unwrap_or(0),
        )
    }

    fn build_sanitized_caller_headers(
        caller_headers: &[(String, String)],
    ) -> Result<HeaderMap, ExternalFetchError> {
        let mut map = HeaderMap::new();
        for (raw_name, raw_value) in caller_headers {
            // Defense-in-depth: never forward Authorization, Cookie, Host, proxy, or Swarm headers.
            if is_forbidden_caller_header(raw_name) {
                continue;
            }
            if raw_name.contains(['\r', '\n']) || raw_value.contains(['\r', '\n']) {
                return Err(ExternalFetchError::InvalidHeader(
                    "header contains CR/LF characters".to_string(),
                ));
            }
            let name = HeaderName::from_bytes(raw_name.trim().as_bytes())
                .map_err(|e| ExternalFetchError::InvalidHeader(e.to_string()))?;
            let value = HeaderValue::from_str(raw_value.trim())
                .map_err(|e| ExternalFetchError::InvalidHeader(e.to_string()))?;
            map.append(name, value);
        }
        Ok(map)
    }

    fn apply_injected_headers(
        headers: &mut HeaderMap,
        injected: &[(String, String)],
    ) -> Result<(), ExternalFetchError> {
        for (raw_name, raw_value) in injected {
            if raw_name.contains(['\r', '\n']) || raw_value.contains(['\r', '\n']) {
                return Err(ExternalFetchError::InvalidHeader(
                    "injected header contains CR/LF characters".to_string(),
                ));
            }
            let name = HeaderName::from_bytes(raw_name.trim().as_bytes())
                .map_err(|e| ExternalFetchError::InvalidHeader(e.to_string()))?;
            let value = HeaderValue::from_str(raw_value.trim())
                .map_err(|e| ExternalFetchError::InvalidHeader(e.to_string()))?;
            headers.insert(name, value);
        }
        Ok(())
    }

    fn build_external_pinned_client(
        target: &PinnedPublicTarget,
        policy: &ExternalProviderPolicy,
        remaining: std::time::Duration,
        user_agent: Option<&str>,
    ) -> Result<reqwest::Client, ExternalFetchError> {
        let bounded_connect = policy.connect_timeout.min(remaining);
        let https_only = {
            #[cfg(any(test, feature = "test-loopback"))]
            {
                !(policy.loopback_allowed_for_tests()
                    && !target.needs_dns_pin
                    && target.url.scheme() == "http"
                    && target.addrs.iter().all(|a| a.ip().is_loopback()))
            }
            #[cfg(not(any(test, feature = "test-loopback")))]
            {
                true
            }
        };

        let mut default_headers = HeaderMap::new();
        default_headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));

        let mut builder = reqwest::Client::builder()
            .no_proxy()
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .default_headers(default_headers)
            .https_only(https_only)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(bounded_connect)
            .read_timeout(bounded_connect)
            .timeout(remaining);
        if let Some(ua) = user_agent {
            builder = builder.user_agent(ua);
        }
        builder = apply_fail_closed_dns_pin(builder, target);
        builder
            .build()
            .map_err(|e| SafeFetchError::HttpClient(e.to_string()).into())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn execute_external_hop_loop_with_deadline<R, RFut, S, SFut>(
        initial_method: Method,
        raw_url: &str,
        policy: &ExternalProviderPolicy,
        initial_body: Option<Vec<u8>>,
        deadline: tokio::time::Instant,
        mut resolve_fn: R,
        mut send_fn: S,
    ) -> Result<SafeResponse, ExternalFetchError>
    where
        R: FnMut(String) -> RFut,
        RFut: Future<Output = Result<PinnedPublicTarget, ExternalFetchError>>,
        S: FnMut(Method, PinnedPublicTarget, Option<Vec<u8>>, bool) -> SFut,
        SFut: Future<Output = Result<SafeResponse, ExternalFetchError>>,
    {
        let mut current_url = raw_url.to_string();
        let mut current_method = initial_method;
        let mut current_body = initial_body;
        let mut initial_origin: Option<(String, String, u16)> = None;
        // Monotonic latch: once a redirect leaves the initial origin (`A -> B`),
        // `still_same_origin` becomes `false` permanently and can NEVER become `true`
        // again on an `A -> B -> A` bounce.
        let mut still_same_origin = true;

        for hop in 0..=policy.max_redirects {
            let remaining_resolve = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining_resolve.is_zero() {
                return Err(
                    SafeFetchError::HttpClient("total fetch timeout exceeded".to_string()).into(),
                );
            }
            let target = tokio::time::timeout(remaining_resolve, resolve_fn(current_url))
                .await
                .map_err(|_| {
                    SafeFetchError::HttpClient("total fetch timeout exceeded".to_string())
                })??;
            let target_url = target.url.clone();
            let this_origin = url_origin_key(&target_url);
            match &initial_origin {
                None => {
                    initial_origin = Some(this_origin);
                }
                Some(orig) => {
                    still_same_origin &= *orig == this_origin;
                }
            }

            let remaining_send = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining_send.is_zero() {
                return Err(
                    SafeFetchError::HttpClient("total fetch timeout exceeded".to_string()).into(),
                );
            }
            let resp = tokio::time::timeout(
                remaining_send,
                send_fn(
                    current_method.clone(),
                    target,
                    current_body.clone(),
                    still_same_origin,
                ),
            )
            .await
            .map_err(|_| {
                SafeFetchError::HttpClient("total fetch timeout exceeded".to_string())
            })??;

            if is_redirect_status(resp.status) {
                if hop == policy.max_redirects {
                    return Err(SafeFetchError::TooManyRedirects {
                        max: policy.max_redirects,
                    }
                    .into());
                }
                let loc_val = resp.headers.get(LOCATION).ok_or_else(|| {
                    SafeFetchError::InvalidRedirectLocation("missing Location header".to_string())
                })?;
                let loc_str = loc_val.to_str().map_err(|_| {
                    SafeFetchError::InvalidRedirectLocation("non-ASCII Location header".to_string())
                })?;
                let next = join_redirect_location(&target_url, loc_str)?;
                if matches!(resp.status, 301..=303) && current_method == Method::POST {
                    current_method = Method::GET;
                    current_body = None;
                }
                current_url = next.to_string();
                continue;
            }
            return Ok(resp);
        }

        Err(SafeFetchError::TooManyRedirects {
            max: policy.max_redirects,
        }
        .into())
    }

    /// Execute a bounded, SSRF-hardened `GET` or `POST` request enforcing `ExternalProviderPolicy`:
    /// - Rejects request bodies exceeding `policy.effective_max_request_bytes()` (`<= 64 KiB`) BEFORE network I/O
    /// - Enforces internal-domain denylist + explicit host & path-prefix allowlists + fail-closed DNS IP pinning on EVERY redirect hop
    /// - Never forwards caller `Authorization` / `Cookie` / `Host` / `Accept-Encoding` / proxy / internal Swarm headers
    /// - Injects `policy.injected_headers` strictly on monotonically same-origin requests (never leaked across redirects or `A -> B -> A` bounces)
    /// - Disables transparent response decompression (`Accept-Encoding: identity`) and streams response body chunk-by-chunk up to `policy.effective_max_response_bytes()` (`<= 1 MiB`)
    pub async fn safe_request_with_policy(
        method: Method,
        raw_url: &str,
        policy: &ExternalProviderPolicy,
        caller_headers: &[(String, String)],
        body: Option<&[u8]>,
        user_agent: Option<&str>,
    ) -> Result<SafeResponse, ExternalFetchError> {
        let dispatched = AtomicBool::new(false);
        safe_request_with_policy_tracked(
            method,
            raw_url,
            policy,
            caller_headers,
            body,
            user_agent,
            &dispatched,
        )
        .await
    }

    /// Same as [`safe_request_with_policy`], additionally latching `outbound_dispatched` to `true`
    /// immediately before the first outbound HTTP request initiates network I/O.
    ///
    /// Callers can use `outbound_dispatched.load(Ordering::Acquire)` on error to distinguish
    /// pre-flight rejections (zero bytes sent to billed upstream) from post-dispatch failures
    /// (timeouts, oversized responses, or mid-chain redirect blocks).
    #[allow(clippy::too_many_arguments)]
    pub async fn safe_request_with_policy_tracked(
        method: Method,
        raw_url: &str,
        policy: &ExternalProviderPolicy,
        caller_headers: &[(String, String)],
        body: Option<&[u8]>,
        user_agent: Option<&str>,
        outbound_dispatched: &AtomicBool,
    ) -> Result<SafeResponse, ExternalFetchError> {
        if method != Method::GET && method != Method::POST {
            return Err(ExternalFetchError::MethodNotAllowed(method.to_string()));
        }
        policy.validate()?;

        // Reject oversized request bodies BEFORE any DNS lookup or socket connection.
        let max_req = policy.effective_max_request_bytes();
        let owned_body = match body {
            Some(bytes) => {
                if bytes.len() > max_req {
                    return Err(ExternalFetchError::RequestTooLarge { max: max_req });
                }
                Some(bytes.to_vec())
            }
            None => None,
        };

        let sanitized_caller = build_sanitized_caller_headers(caller_headers)?;
        let max_resp = policy.effective_max_response_bytes();
        let deadline = tokio::time::Instant::now() + policy.timeout;
        let initial_was_post = method == Method::POST;

        execute_external_hop_loop_with_deadline(
            method,
            raw_url,
            policy,
            owned_body,
            deadline,
            |url| async move { resolve_and_pin_external_url_before(&url, policy, deadline).await },
            |hop_method, target, hop_body, same_origin| {
                let sanitized_caller = sanitized_caller.clone();
                async move {
                    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                    if remaining.is_zero() {
                        return Err(SafeFetchError::HttpClient(
                            "total fetch timeout exceeded".to_string(),
                        )
                        .into());
                    }
                    let client =
                        build_external_pinned_client(&target, policy, remaining, user_agent)?;
                    let mut headers = sanitized_caller;
                    // Clear stale Content-Type after a 301/302/303 POST->GET downgrade drops the body.
                    if initial_was_post && hop_method == Method::GET && hop_body.is_none() {
                        headers.remove(CONTENT_TYPE);
                    }
                    // Always enforce identity encoding to prevent decompression-bomb bypasses.
                    headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
                    if same_origin {
                        apply_injected_headers(&mut headers, &policy.injected_headers)?;
                    }
                    let mut req = client
                        .request(hop_method, target.url.as_str())
                        .headers(headers);
                    if let Some(bytes) = hop_body {
                        req = req.body(bytes);
                    }
                    outbound_dispatched.store(true, Ordering::Release);
                    let resp = req.send().await.map_err(|e| {
                        if e.is_timeout() {
                            SafeFetchError::HttpClient(format!("request timed out: {e}"))
                        } else {
                            SafeFetchError::HttpClient(e.to_string())
                        }
                    })?;
                    if is_redirect_status(resp.status().as_u16()) {
                        Ok(SafeResponse {
                            status: resp.status().as_u16(),
                            headers: resp.headers().clone(),
                            body: Vec::new(),
                        })
                    } else {
                        let remaining_read =
                            deadline.saturating_duration_since(tokio::time::Instant::now());
                        if remaining_read.is_zero() {
                            return Err(SafeFetchError::HttpClient(
                                "total fetch timeout exceeded".to_string(),
                            )
                            .into());
                        }
                        let bounded = tokio::time::timeout(
                            remaining_read,
                            read_response_bounded(resp, max_resp),
                        )
                        .await
                        .map_err(|_| {
                            SafeFetchError::HttpClient("total fetch timeout exceeded".to_string())
                        })??;
                        Ok(bounded)
                    }
                }
            },
        )
        .await
    }

    /// Bounded, SSRF-hardened `GET` under `ExternalProviderPolicy`.
    pub async fn safe_get_with_policy(
        raw_url: &str,
        policy: &ExternalProviderPolicy,
        caller_headers: &[(String, String)],
        user_agent: Option<&str>,
    ) -> Result<SafeResponse, ExternalFetchError> {
        safe_request_with_policy(
            Method::GET,
            raw_url,
            policy,
            caller_headers,
            None,
            user_agent,
        )
        .await
    }

    /// Bounded, SSRF-hardened `POST` under `ExternalProviderPolicy`.
    pub async fn safe_post_with_policy(
        raw_url: &str,
        policy: &ExternalProviderPolicy,
        caller_headers: &[(String, String)],
        body: &[u8],
        content_type: Option<&str>,
        user_agent: Option<&str>,
    ) -> Result<SafeResponse, ExternalFetchError> {
        let mut headers = caller_headers.to_vec();
        if let Some(ct) = content_type {
            let has_ct = headers
                .iter()
                .any(|(k, _)| k.trim().eq_ignore_ascii_case(CONTENT_TYPE.as_str()));
            if !has_ct {
                headers.push((CONTENT_TYPE.as_str().to_string(), ct.to_string()));
            }
        }
        safe_request_with_policy(
            Method::POST,
            raw_url,
            policy,
            &headers,
            Some(body),
            user_agent,
        )
        .await
    }

    /// Response framing accepted by [`safe_post_mcp_json_or_single_sse_tracked`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum McpStreamBodyMode {
        Json,
        SingleSseEvent,
    }

    /// Bounded response from a stateless Streamable HTTP MCP `tools/call` POST.
    #[derive(Debug)]
    pub struct SafeMcpResponse {
        pub status: u16,
        pub headers: reqwest::header::HeaderMap,
        pub body: Vec<u8>,
        pub mode: McpStreamBodyMode,
    }

    /// Error type for stateless Streamable HTTP MCP JSON / single-frame SSE fetches.
    #[derive(Debug, thiserror::Error)]
    pub enum McpFetchError {
        #[error(transparent)]
        Fetch(#[from] ExternalFetchError),
        #[error("unsupported MCP response Content-Type {0:?}; expected application/json or text/event-stream")]
        UnsupportedContentType(String),
        #[error("multi-event SSE stream rejected for stateless MCP tool call")]
        MultiEventSse,
        #[error("text/event-stream response ended without a JSON-RPC data event")]
        EmptySse,
    }

    fn normalized_media_type(headers: &reqwest::header::HeaderMap) -> Option<String> {
        let raw = headers.get(CONTENT_TYPE)?.to_str().ok()?;
        let media = raw.split(';').next()?.trim().to_ascii_lowercase();
        (!media.is_empty()).then_some(media)
    }

    fn validate_identity_content_encoding(
        headers: &reqwest::header::HeaderMap,
    ) -> Result<(), SafeFetchError> {
        for enc in headers.get_all(reqwest::header::CONTENT_ENCODING) {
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
        Ok(())
    }

    /// Locate the next SSE blank-line delimiter (`\n\n`, `\r\n\r\n`, `\r\r`, or mixed EOL pair)
    /// in `buf` starting at `start >= parsed_offset`, returning `Some((block_end, delim_end))` in
    /// strictly linear time with zero heap allocations.
    fn find_next_sse_delimiter(buf: &[u8], start: usize) -> Option<(usize, usize)> {
        let len = buf.len();
        let mut i = start;
        while i < len {
            match buf[i] {
                b'\n' => {
                    let j = i + 1;
                    if j < len {
                        if buf[j] == b'\n' {
                            return Some((i, j + 1));
                        }
                        if buf[j] == b'\r' {
                            if buf.get(j + 1) == Some(&b'\n') {
                                return Some((i, j + 2));
                            }
                            return Some((i, j + 1));
                        }
                    }
                    i += 1;
                }
                b'\r' => {
                    if i + 1 >= len {
                        // Trailing CR may be the first byte of a CRLF line ending split across chunks.
                        return None;
                    }
                    let j = if buf[i + 1] == b'\n' { i + 2 } else { i + 1 };
                    if j < len {
                        if buf[j] == b'\n' {
                            return Some((i, j + 1));
                        }
                        if buf[j] == b'\r' {
                            if buf.get(j + 1) == Some(&b'\n') {
                                return Some((i, j + 2));
                            }
                            return Some((i, j + 1));
                        }
                    }
                    i = j;
                }
                _ => i += 1,
            }
        }
        None
    }

    /// Parse one complete SSE event block (`raw_block`, UTF-8 validated once on event completion)
    /// and return its joined non-empty `data:` payload, or `Ok(None)` for comment/empty events.
    fn parse_sse_event_block(raw_block: &[u8]) -> Result<Option<String>, McpFetchError> {
        let text = std::str::from_utf8(raw_block).map_err(|_| {
            McpFetchError::Fetch(ExternalFetchError::SafeFetch(SafeFetchError::HttpClient(
                "non-UTF-8 text/event-stream payload".to_string(),
            )))
        })?;
        let mut data_lines: Vec<&str> = Vec::new();
        let mut rest = text;
        while !rest.is_empty() {
            let (line, next) = match rest.find(['\n', '\r']) {
                Some(idx) => {
                    let bytes = rest.as_bytes();
                    let advance = if bytes[idx] == b'\r' && bytes.get(idx + 1) == Some(&b'\n') {
                        2
                    } else {
                        1
                    };
                    (&rest[..idx], &rest[idx + advance..])
                }
                None => (rest, ""),
            };
            rest = next;
            if line.is_empty() || line.starts_with(':') {
                continue;
            }
            if let Some(val_rest) = line.strip_prefix("data:") {
                // SSE spec: strip at most one leading ASCII space after `data:`.
                let value = val_rest.strip_prefix(' ').unwrap_or(val_rest);
                data_lines.push(value);
            }
        }
        if data_lines.is_empty() {
            return Ok(None);
        }
        let joined = data_lines.join("\n");
        if joined.trim().is_empty() {
            return Ok(None);
        }
        Ok(Some(joined))
    }

    /// Check raw trailing bytes after a completed first event for any non-empty `data:` line
    /// (without requiring the trailing fragment to end on a UTF-8 codepoint boundary).
    fn tail_has_non_empty_data_line(tail: &[u8]) -> bool {
        let mut idx = 0usize;
        while idx < tail.len() {
            let line_start = idx;
            while idx < tail.len() && tail[idx] != b'\n' && tail[idx] != b'\r' {
                idx += 1;
            }
            let line = &tail[line_start..idx];
            if idx < tail.len() {
                if tail[idx] == b'\r' && tail.get(idx + 1) == Some(&b'\n') {
                    idx += 2;
                } else {
                    idx += 1;
                }
            }
            if let Some(rest) = line.strip_prefix(b"data:") {
                if rest.iter().any(|b| !b.is_ascii_whitespace()) {
                    return true;
                }
            }
        }
        false
    }

    /// Incremental, `O(N)` bounded single-event SSE parser that scans raw bytes with a
    /// sliding `scan_offset` cursor and only decodes UTF-8 once a blank-line event boundary
    /// or EOF is observed (eliminating `O(N^2)` per-chunk re-scans and mid-codepoint splits).
    struct IncrementalSingleSseParser {
        raw_buf: Vec<u8>,
        max_bytes: usize,
        parsed_offset: usize,
        scan_offset: usize,
    }

    impl IncrementalSingleSseParser {
        fn new(max_bytes: usize) -> Self {
            Self {
                raw_buf: Vec::with_capacity(4096.min(max_bytes)),
                max_bytes,
                parsed_offset: 0,
                scan_offset: 0,
            }
        }

        fn push_chunk(&mut self, chunk: &[u8]) -> Result<Option<Vec<u8>>, McpFetchError> {
            let next_len = self.raw_buf.len().checked_add(chunk.len()).ok_or(
                ExternalFetchError::SafeFetch(SafeFetchError::ResponseTooLarge {
                    max: self.max_bytes,
                }),
            )?;
            if next_len > self.max_bytes {
                return Err(McpFetchError::Fetch(ExternalFetchError::SafeFetch(
                    SafeFetchError::ResponseTooLarge {
                        max: self.max_bytes,
                    },
                )));
            }
            self.raw_buf.extend_from_slice(chunk);

            let mut first_payload: Option<String> = None;
            loop {
                let search_from = self.scan_offset.saturating_sub(3).max(self.parsed_offset);
                let Some((block_end, delim_end)) =
                    find_next_sse_delimiter(&self.raw_buf, search_from)
                else {
                    self.scan_offset = self.raw_buf.len();
                    break;
                };
                let block = &self.raw_buf[self.parsed_offset..block_end];
                self.parsed_offset = delim_end;
                self.scan_offset = delim_end;
                if let Some(payload) = parse_sse_event_block(block)? {
                    if first_payload.is_some() {
                        return Err(McpFetchError::MultiEventSse);
                    }
                    first_payload = Some(payload);
                }
            }

            if let Some(payload) = first_payload {
                if self.parsed_offset < self.raw_buf.len()
                    && tail_has_non_empty_data_line(&self.raw_buf[self.parsed_offset..])
                {
                    return Err(McpFetchError::MultiEventSse);
                }
                return Ok(Some(payload.into_bytes()));
            }
            Ok(None)
        }

        fn finish(&mut self) -> Result<Vec<u8>, McpFetchError> {
            let mut first_payload: Option<String> = None;
            while let Some((block_end, delim_end)) =
                find_next_sse_delimiter(&self.raw_buf, self.parsed_offset)
            {
                let block = &self.raw_buf[self.parsed_offset..block_end];
                self.parsed_offset = delim_end;
                if let Some(payload) = parse_sse_event_block(block)? {
                    if first_payload.is_some() {
                        return Err(McpFetchError::MultiEventSse);
                    }
                    first_payload = Some(payload);
                }
            }
            if self.parsed_offset < self.raw_buf.len() {
                if let Some(payload) = parse_sse_event_block(&self.raw_buf[self.parsed_offset..])? {
                    if first_payload.is_some() {
                        return Err(McpFetchError::MultiEventSse);
                    }
                    first_payload = Some(payload);
                }
            }
            first_payload
                .map(String::into_bytes)
                .ok_or(McpFetchError::EmptySse)
        }
    }

    async fn read_mcp_json_or_single_sse_bounded(
        mut resp: reqwest::Response,
        max_bytes: usize,
    ) -> Result<SafeMcpResponse, McpFetchError> {
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();

        // Non-2xx upstream statuses return immediately without pinning or buffering SSE streams.
        if !(200..300).contains(&status) {
            return Ok(SafeMcpResponse {
                status,
                headers,
                body: Vec::new(),
                mode: McpStreamBodyMode::Json,
            });
        }

        validate_identity_content_encoding(&headers).map_err(ExternalFetchError::SafeFetch)?;

        let media_type = normalized_media_type(&headers).unwrap_or_default();
        if matches!(
            media_type.as_str(),
            "application/json" | "application/json-rpc"
        ) {
            let bounded = read_response_bounded(resp, max_bytes)
                .await
                .map_err(ExternalFetchError::SafeFetch)?;
            return Ok(SafeMcpResponse {
                status: bounded.status,
                headers: bounded.headers,
                body: bounded.body,
                mode: McpStreamBodyMode::Json,
            });
        }

        if media_type != "text/event-stream" {
            // Reject unsupported Content-Type pre-body without reading a single byte.
            return Err(McpFetchError::UnsupportedContentType(media_type));
        }

        let mut parser = IncrementalSingleSseParser::new(max_bytes);
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| ExternalFetchError::SafeFetch(SafeFetchError::HttpClient(e.to_string())))?
        {
            if let Some(frame_bytes) = parser.push_chunk(&chunk)? {
                // Drop `resp` immediately after frame 1 so open SSE keep-alives can never pin slots.
                drop(resp);
                return Ok(SafeMcpResponse {
                    status,
                    headers,
                    body: frame_bytes,
                    mode: McpStreamBodyMode::SingleSseEvent,
                });
            }
        }

        let frame_bytes = parser.finish()?;
        Ok(SafeMcpResponse {
            status,
            headers,
            body: frame_bytes,
            mode: McpStreamBodyMode::SingleSseEvent,
        })
    }

    /// Execute a stateless, SSRF-pinned Streamable HTTP MCP `POST` that:
    /// - Enforces `max_redirects == 0` (rejects redirects rather than following them)
    /// - Always sends `Accept: application/json, text/event-stream` and `Content-Type: application/json`
    ///   (required by `rmcp`, `@modelcontextprotocol/sdk`, FastMCP, and Swarm MCP servers)
    /// - Applies a pre-body `Content-Type` gate accepting `application/json` or strictly a single
    ///   bounded JSON-RPC `data:` SSE frame (immediately aborting multi-event or unbounded streams)
    #[allow(clippy::too_many_arguments)]
    pub async fn safe_post_mcp_json_or_single_sse_tracked(
        raw_url: &str,
        policy: &ExternalProviderPolicy,
        caller_headers: &[(String, String)],
        body: &[u8],
        user_agent: Option<&str>,
        outbound_dispatched: &AtomicBool,
    ) -> Result<SafeMcpResponse, McpFetchError> {
        policy.validate()?;
        if policy.max_redirects != 0 {
            return Err(McpFetchError::Fetch(ExternalFetchError::InvalidPolicy(
                "stateless MCP bridge policy must disable redirects (max_redirects == 0)"
                    .to_string(),
            )));
        }
        let max_req = policy.effective_max_request_bytes();
        if body.len() > max_req {
            return Err(McpFetchError::Fetch(ExternalFetchError::RequestTooLarge {
                max: max_req,
            }));
        }

        let mut headers = build_sanitized_caller_headers(caller_headers)?;
        headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(
            reqwest::header::ACCEPT,
            HeaderValue::from_static("application/json, text/event-stream"),
        );
        apply_injected_headers(&mut headers, &policy.injected_headers)?;

        let max_resp = policy.effective_max_response_bytes();
        let deadline = tokio::time::Instant::now() + policy.timeout;
        let target = resolve_and_pin_external_url_before(raw_url, policy, deadline).await?;
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(McpFetchError::Fetch(ExternalFetchError::SafeFetch(
                SafeFetchError::HttpClient("total fetch timeout exceeded".to_string()),
            )));
        }

        let client = build_external_pinned_client(&target, policy, remaining, user_agent)?;
        outbound_dispatched.store(true, Ordering::Release);
        let resp = client
            .request(Method::POST, target.url.as_str())
            .headers(headers)
            .body(body.to_vec())
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    ExternalFetchError::SafeFetch(SafeFetchError::HttpClient(format!(
                        "request timed out: {e}"
                    )))
                } else {
                    ExternalFetchError::SafeFetch(SafeFetchError::HttpClient(e.to_string()))
                }
            })?;

        if is_redirect_status(resp.status().as_u16()) {
            return Err(McpFetchError::Fetch(ExternalFetchError::SafeFetch(
                SafeFetchError::TooManyRedirects { max: 0 },
            )));
        }

        let remaining_read = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining_read.is_zero() {
            return Err(McpFetchError::Fetch(ExternalFetchError::SafeFetch(
                SafeFetchError::HttpClient("total fetch timeout exceeded".to_string()),
            )));
        }

        tokio::time::timeout(
            remaining_read,
            read_mcp_json_or_single_sse_bounded(resp, max_resp),
        )
        .await
        .map_err(|_| {
            McpFetchError::Fetch(ExternalFetchError::SafeFetch(SafeFetchError::HttpClient(
                "total fetch timeout exceeded".to_string(),
            )))
        })?
    }

    #[cfg(test)]
    mod sse_incremental_tests {
        use super::*;

        fn feed_one_byte_chunks(
            payload: &[u8],
            max_bytes: usize,
        ) -> Result<Vec<u8>, McpFetchError> {
            let mut parser = IncrementalSingleSseParser::new(max_bytes);
            for b in payload.chunks(1) {
                if let Some(frame) = parser.push_chunk(b)? {
                    return Ok(frame);
                }
            }
            parser.finish()
        }

        #[test]
        fn f6_1_multibyte_utf8_emoji_and_cjk_split_across_1_byte_sse_chunks_succeeds() {
            let expected =
                r#"{"jsonrpc":"2.0","id":1,"result":{"text":"Hello 🚀 日本語テスト 🦀"}}"#;
            for delim in ["\n\n", "\r\n\r\n", "\r\r"] {
                let raw = format!(": keepalive{delim}data: {expected}{delim}");
                let got = feed_one_byte_chunks(raw.as_bytes(), 64 * 1024)
                    .expect("multi-byte UTF-8 split across 1-byte chunks must succeed");
                assert_eq!(
                    std::str::from_utf8(&got).unwrap(),
                    expected,
                    "delimiter {delim:?} must decode cleanly"
                );
            }

            // EOF without trailing delimiter also succeeds with split multi-byte UTF-8.
            let raw_eof = format!("data: {expected}");
            let got_eof = feed_one_byte_chunks(raw_eof.as_bytes(), 64 * 1024)
                .expect("EOF-terminated multi-byte UTF-8 must succeed");
            assert_eq!(std::str::from_utf8(&got_eof).unwrap(), expected);

            // Multi-event SSE in a single chunk is still rejected fail-closed.
            let mut parser = IncrementalSingleSseParser::new(64 * 1024);
            let err = parser
                .push_chunk(b"data: {\"a\":1}\n\ndata: {\"b\":2}\n\n")
                .expect_err("multi-event SSE must fail closed");
            assert!(matches!(err, McpFetchError::MultiEventSse));

            // Multi-event SSE where trailing event has split UTF-8 byte is still rejected.
            let mut parser2 = IncrementalSingleSseParser::new(64 * 1024);
            let mut mixed = b"data: {\"a\":1}\n\ndata: ".to_vec();
            mixed.push(0xF0); // incomplete 4-byte emoji prefix
            let err2 = parser2.push_chunk(&mixed).expect_err(
                "trailing second data: line must be rejected even with incomplete UTF-8",
            );
            assert!(matches!(err2, McpFetchError::MultiEventSse));
        }

        #[test]
        fn f6_1_256kib_1_byte_chunk_stream_completes_fast_in_linear_time() {
            let pad_len = 256 * 1024 - 64;
            let pad = "a".repeat(pad_len);
            let expected = format!(r#"{{"jsonrpc":"2.0","id":1,"result":{{"pad":"{pad}"}}}}"#);
            let raw = format!("data: {expected}\n\n");
            assert!(raw.len() > 256 * 1024 - 64);

            let started = std::time::Instant::now();
            let got = feed_one_byte_chunks(raw.as_bytes(), 512 * 1024)
                .expect("256 KiB 1-byte chunk stream must succeed");
            let elapsed = started.elapsed();

            assert_eq!(got, expected.as_bytes());
            assert!(
                elapsed < std::time::Duration::from_secs(2),
                "256 KiB 1-byte SSE stream took {elapsed:?} (expected linear time << 2s)"
            );
        }
    }
}
