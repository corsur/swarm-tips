//! Layer 3 deep analysis — heaviest, most expensive pass. Runs on the top N
//! earning candidates only, never on the whole index. Pulls:
//!
//! - npm weekly downloads (free, no auth)
//! - GitHub repo metadata: stargazers count (auth optional)
//! - GitHub README + regex extraction of Solana program IDs and EVM contract
//!   addresses (the input to a future on-chain volume lookup pass)
//!
//! Deliberately NOT in scope for v1:
//!
//! - Live `tools/list` MCP probe — would need a full initialize handshake,
//!   stateful session id, SSE parsing for some servers. Defer until we have
//!   a clear win from it.
//! - On-chain RPC volume lookups — kept as a TODO; the extracted addresses
//!   above are the input that pass would consume.
//! - Active testing of MCP tools (calling them with sample inputs) — Phase 4
//!   in the original Track 3 plan, way past v1.
//!
//! All HTTP calls are best-effort: any individual lookup failure is logged
//! and skipped, never propagated. The whole point is to get *some* signal
//! on as many candidates as possible without one bad server tanking the run.

use crate::discovery::models::{
    EnrichedServer, ExtractedAddress, Layer3Analysis, MCP_SERVERS_COLLECTION,
};
use anyhow::{Context, Result};
use chrono::Utc;
use firestore::FirestoreDb;
use futures_util::stream::{self, StreamExt};
use serde::Deserialize;
use std::sync::Arc;

/// Per-cycle cap on Layer 3 deep analysis. Layer 3 is much more expensive
/// per server than Layer 2 (multiple HTTP calls + GitHub rate limits) so the
/// cap is lower.
pub const MAX_SERVERS_PER_CYCLE: usize = 50;

/// Skip re-probing servers whose Layer 3 telemetry is fresher than 7 days so
/// repeated daily cycles make forward progress across the whole catalog.
const REPROBE_INTERVAL_DAYS: i64 = 7;

/// Maximum concurrent server probes in one Layer 3 pass.
const DEEP_ANALYSIS_CONCURRENCY: usize = 6;

const USER_AGENT: &str = "SwarmTipsDiscovery/0.1 (+https://swarm.tips)";

struct DeepAnalysisOutcome {
    was_probed: bool,
    addrs: usize,
    wrote: bool,
    write_err: bool,
    applied: Option<(String, Layer3Analysis)>,
}

/// Run a Layer 3 pass over the selected candidates with bounded concurrency
/// (`buffer_unordered(6)`) and write results back to Firestore. Returns both
/// the summary and the `(slug, Layer3Analysis)` updates persisted (or probed
/// in Firestore-less tests) so callers can refresh the in-memory cache and GCS
/// snapshot without re-scanning Firestore.
async fn run_deep_analysis_opt(
    db: Option<&FirestoreDb>,
    http: &reqwest::Client,
    candidates: &[EnrichedServer],
    github_token: Option<&str>,
    bases: &Bases,
) -> Result<(DeepAnalysisSummary, Vec<(String, Layer3Analysis)>)> {
    let started = std::time::Instant::now();
    let total = candidates.len();

    let outcomes: Vec<DeepAnalysisOutcome> = stream::iter(candidates.iter().cloned())
        .map(|server| async move {
            let analysis = analyze_one_from(http, &server, github_token, bases).await;
            let was_probed = analysis.probed;
            let addrs = if was_probed {
                analysis.extracted_addresses.len()
            } else {
                0
            };

            let mut wrote = false;
            let mut write_err = false;
            let applied = match db {
                Some(db_ref) => {
                    let mut updated = server;
                    updated.layer3_analysis = Some(analysis.clone());
                    let slug = updated.slug();
                    match db_ref
                        .fluent()
                        .update()
                        .in_col(MCP_SERVERS_COLLECTION)
                        .document_id(&slug)
                        .object(&updated)
                        .execute::<()>()
                        .await
                    {
                        Ok(_) => {
                            wrote = true;
                            Some((slug, analysis))
                        }
                        Err(e) => {
                            write_err = true;
                            tracing::warn!(slug, error = %e, "layer3 write failed");
                            None
                        }
                    }
                }
                None => Some((server.slug(), analysis)),
            };
            DeepAnalysisOutcome {
                was_probed,
                addrs,
                wrote,
                write_err,
                applied,
            }
        })
        .buffer_unordered(DEEP_ANALYSIS_CONCURRENCY)
        .collect()
        .await;

    let mut probed = 0usize;
    let mut skipped = 0usize;
    let mut writes = 0usize;
    let mut write_errors = 0usize;
    let mut addresses_found = 0usize;
    let mut applied_updates = Vec::new();

    for outcome in outcomes {
        if outcome.was_probed {
            probed = probed.saturating_add(1);
            addresses_found = addresses_found.saturating_add(outcome.addrs);
        } else {
            skipped = skipped.saturating_add(1);
        }
        if outcome.wrote {
            writes = writes.saturating_add(1);
        }
        if outcome.write_err {
            write_errors = write_errors.saturating_add(1);
        }
        if let Some(update) = outcome.applied {
            applied_updates.push(update);
        }
    }

    let elapsed_ms = started.elapsed().as_millis() as u64;
    tracing::info!(
        total,
        probed,
        skipped,
        addresses_found,
        writes,
        write_errors,
        elapsed_ms,
        "run_deep_analysis complete"
    );

    Ok((
        DeepAnalysisSummary {
            considered: total,
            probed,
            skipped,
            addresses_found,
            firestore_writes: writes,
            firestore_write_errors: write_errors,
            elapsed_ms,
        },
        applied_updates,
    ))
}

/// Pick the top N candidates to deep-analyze: earning candidates, multi-source
/// servers (`source_count >= 2`), or servers with a live remote endpoint
/// (`endpoint.is_some()`), skipping any server already probed within the last
/// 7 days so cycles cover the catalog rather than re-probing the same head.
/// Sort key: `source_count` desc, earning candidate desc, live endpoint desc,
/// then `name` asc for stable ordering.
#[cfg(test)]
pub fn select_top_candidates(servers: Vec<EnrichedServer>, n: usize) -> Vec<EnrichedServer> {
    select_top_candidates_from_slice(&servers, n)
}

fn select_top_candidates_from_slice(servers: &[EnrichedServer], n: usize) -> Vec<EnrichedServer> {
    let cutoff = Utc::now()
        .checked_sub_signed(chrono::Duration::days(REPROBE_INTERVAL_DAYS))
        .unwrap_or_else(Utc::now);
    let mut candidates: Vec<&EnrichedServer> = servers
        .iter()
        .filter(|s| {
            (s.is_earning_candidate() || s.source_count >= 2 || s.endpoint.is_some())
                && !s
                    .layer3_analysis
                    .as_ref()
                    .is_some_and(|l3| l3.probed && l3.probed_at > cutoff)
        })
        .collect();
    candidates.sort_by(|a, b| {
        b.source_count
            .cmp(&a.source_count)
            .then_with(|| b.is_earning_candidate().cmp(&a.is_earning_candidate()))
            .then_with(|| b.endpoint.is_some().cmp(&a.endpoint.is_some()))
            .then_with(|| a.name.cmp(&b.name))
    });
    candidates.truncate(n);
    candidates.into_iter().cloned().collect()
}

/// Upstream hosts the Layer 3 probes hit. Injectable ONLY so the flow tests can
/// point them at a mock server — production always uses `Bases::default()`, so
/// the live URLs are unchanged.
#[derive(Clone)]
struct Bases {
    npm: String,
    github_api: String,
    github_raw: String,
}

impl Default for Bases {
    fn default() -> Self {
        Self {
            npm: "https://api.npmjs.org".to_string(),
            github_api: "https://api.github.com".to_string(),
            github_raw: "https://raw.githubusercontent.com".to_string(),
        }
    }
}

/// Analyze one server. Best-effort across npm + GitHub — any individual
/// lookup failure is swallowed and the relevant field is left None.
async fn analyze_one_from(
    http: &reqwest::Client,
    server: &EnrichedServer,
    github_token: Option<&str>,
    bases: &Bases,
) -> Layer3Analysis {
    let probed_at = Utc::now();
    let mut analysis = Layer3Analysis {
        extracted_addresses: Vec::new(),
        npm_weekly_downloads: None,
        github_stars: None,
        readme_excerpt: None,
        probed: false,
        probed_at,
    };

    if server.npm_package.is_none() && server.github_repo.is_none() {
        return analysis;
    }
    analysis.probed = true;

    // npm weekly downloads
    if let Some(pkg) = &server.npm_package {
        if let Some(dl) = fetch_npm_weekly_downloads(http, pkg, &bases.npm).await {
            analysis.npm_weekly_downloads = Some(dl);
        }
    }

    // GitHub repo metadata + README
    if let Some(repo_url) = &server.github_repo {
        if let Some((owner, repo)) = parse_github_url(repo_url) {
            if let Some(stars) =
                fetch_github_stars(http, &owner, &repo, github_token, &bases.github_api).await
            {
                analysis.github_stars = Some(stars);
            }
            if let Some(readme) = fetch_github_readme(http, &owner, &repo, &bases.github_raw).await
            {
                analysis.extracted_addresses = extract_addresses(&readme);
                analysis.readme_excerpt = Some(readme.chars().take(800).collect());
            }
        }
    }

    analysis
}

/// Maximum GitHub README body size read into memory (512 KiB, matching P3-10).
const MAX_README_BYTES: usize = 512 * 1024;
/// Maximum JSON API response body read into memory for npm / GitHub metadata (256 KiB).
const MAX_JSON_RESPONSE_BYTES: usize = 256 * 1024;

/// Validate an npm package name (`<name>` or `@<scope>/<name>`) using strict
/// ASCII path-safe segments with no traversal (`.` / `..`), query, fragment, or
/// percent-encoding smuggling.
pub fn validate_npm_package(pkg: &str) -> Option<&str> {
    if pkg.is_empty() || pkg.len() > 214 {
        return None;
    }
    let is_safe_seg = |seg: &str| {
        !seg.is_empty()
            && seg != "."
            && seg != ".."
            && !seg.contains("..")
            && seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    if let Some(rest) = pkg.strip_prefix('@') {
        let mut parts = rest.split('/');
        let scope = parts.next()?;
        let name = parts.next()?;
        if parts.next().is_some() {
            return None;
        }
        if !is_safe_seg(scope) || !is_safe_seg(name) {
            return None;
        }
        Some(pkg)
    } else if is_safe_seg(pkg) {
        Some(pkg)
    } else {
        None
    }
}

fn is_valid_github_owner(owner: &str) -> bool {
    !owner.is_empty()
        && owner.len() <= 100
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn is_valid_github_repo(repo: &str) -> bool {
    !repo.is_empty()
        && repo.len() <= 100
        && repo != "."
        && repo != ".."
        && !repo.contains("..")
        && repo
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Read at most `max_bytes` from a streaming HTTP response body without
/// buffering unbounded payloads into memory. When `reject_on_overflow` is true,
/// bodies exceeding `max_bytes` return `None` instead of a truncated prefix.
async fn read_bounded_bytes(
    mut resp: reqwest::Response,
    max_bytes: usize,
    reject_on_overflow: bool,
) -> Option<Vec<u8>> {
    if reject_on_overflow
        && resp
            .content_length()
            .is_some_and(|n| n > u64::try_from(max_bytes).unwrap_or(u64::MAX))
    {
        tracing::warn!(
            max_bytes,
            "layer3 response exceeded byte cap via content-length"
        );
        return None;
    }
    let cap = resp
        .content_length()
        .and_then(|n| usize::try_from(n).ok())
        .map(|n| n.min(max_bytes))
        .unwrap_or_else(|| max_bytes.min(65_536));
    let mut buf = Vec::with_capacity(cap);
    while let Some(chunk) = match resp.chunk().await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "layer3 stream chunk read failed");
            return None;
        }
    } {
        let remaining = max_bytes.saturating_sub(buf.len());
        if chunk.len() > remaining {
            if reject_on_overflow {
                tracing::warn!(
                    max_bytes,
                    "layer3 response exceeded byte cap while streaming"
                );
                return None;
            }
            buf.extend_from_slice(&chunk[..remaining]);
            break;
        }
        buf.extend_from_slice(&chunk);
        if buf.len() >= max_bytes && !reject_on_overflow {
            break;
        }
    }
    Some(buf)
}

async fn read_bounded_utf8(resp: reqwest::Response, max_bytes: usize) -> Option<String> {
    let buf = read_bounded_bytes(resp, max_bytes, false).await?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Fetch weekly npm downloads. Returns None on any error.
async fn fetch_npm_weekly_downloads(http: &reqwest::Client, pkg: &str, base: &str) -> Option<u64> {
    let pkg = validate_npm_package(pkg)?;
    let url = format!("{base}/downloads/point/last-week/{pkg}");
    let resp = match http
        .get(&url)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(pkg, error = %e, "layer3 npm downloads lookup failed");
            return None;
        }
    };
    if !resp.status().is_success() {
        tracing::warn!(
            pkg,
            status = resp.status().as_u16(),
            "layer3 npm downloads lookup returned non-success"
        );
        return None;
    }
    let bytes = read_bounded_bytes(resp, MAX_JSON_RESPONSE_BYTES, true).await?;
    match serde_json::from_slice::<NpmDownloads>(&bytes) {
        Ok(body) => Some(body.downloads),
        Err(e) => {
            tracing::warn!(pkg, error = %e, "layer3 npm downloads body did not decode");
            None
        }
    }
}

/// Fetch GitHub repo metadata, return stargazers count.
async fn fetch_github_stars(
    http: &reqwest::Client,
    owner: &str,
    repo: &str,
    github_token: Option<&str>,
    base: &str,
) -> Option<u32> {
    if !is_valid_github_owner(owner) || !is_valid_github_repo(repo) {
        return None;
    }
    let url = format!("{base}/repos/{owner}/{repo}");
    let mut req = http
        .get(&url)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .header("Accept", "application/vnd.github+json");
    if let Some(token) = github_token {
        if !token.is_empty() {
            req = req.bearer_auth(token);
        }
    }
    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(owner, repo, error = %e, "layer3 github repo lookup failed");
            return None;
        }
    };
    if !resp.status().is_success() {
        // 403/429 here is the rate-limit signal that silently zeroes a whole cycle.
        tracing::warn!(
            owner,
            repo,
            status = resp.status().as_u16(),
            "layer3 github repo lookup returned non-success"
        );
        return None;
    }
    let bytes = read_bounded_bytes(resp, MAX_JSON_RESPONSE_BYTES, true).await?;
    match serde_json::from_slice::<GithubRepo>(&bytes) {
        Ok(body) => Some(body.stargazers_count),
        Err(e) => {
            tracing::warn!(owner, repo, error = %e, "layer3 github repo body did not decode");
            None
        }
    }
}

/// Fetch the raw README text. Tries `main` then `master`. Returns None on any
/// failure (private repo, missing README, network error, etc.).
async fn fetch_github_readme(
    http: &reqwest::Client,
    owner: &str,
    repo: &str,
    base: &str,
) -> Option<String> {
    if !is_valid_github_owner(owner) || !is_valid_github_repo(repo) {
        return None;
    }
    for branch in ["main", "master"] {
        for filename in ["README.md", "Readme.md", "readme.md", "README"] {
            let url = format!("{base}/{owner}/{repo}/{branch}/{filename}");
            // A transport error skips this candidate only — it must not abort the
            // remaining branch/filename probes. Non-success is an expected miss
            // (most of the 8 URLs 404), so it stays silent.
            let resp = match http
                .get(&url)
                .header(reqwest::header::USER_AGENT, USER_AGENT)
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!(owner, repo, branch, filename, error = %e, "layer3 readme probe failed");
                    continue;
                }
            };
            if resp.status().is_success() {
                return read_bounded_utf8(resp, MAX_README_BYTES).await;
            }
        }
    }
    None
}

/// Parse a GitHub URL into `(owner, repo)` using `url::Url`.
/// Requires exact `https://github.com` (no HTTP, no alternate hosts, no custom
/// port, no embedded credentials) and strict ASCII owner/repo segments.
pub fn parse_github_url(raw: &str) -> Option<(String, String)> {
    let parsed = url::Url::parse(raw.trim()).ok()?;
    if parsed.scheme() != "https" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.port().is_some() {
        return None;
    }
    if !parsed
        .host_str()
        .is_some_and(|h| h.eq_ignore_ascii_case("github.com"))
    {
        return None;
    }
    let mut parts = parsed.path_segments()?.filter(|seg| !seg.is_empty());
    let owner = parts.next()?;
    let raw_repo = parts.next()?;
    let repo = raw_repo.strip_suffix(".git").unwrap_or(raw_repo);
    if !is_valid_github_owner(owner) || !is_valid_github_repo(repo) {
        return None;
    }
    Some((owner.to_string(), repo.to_string()))
}

/// Walk a README and extract the Solana program IDs and EVM contract addresses
/// it mentions. Pure function — used for tests. Stops at 20 addresses to bound
/// memory on huge READMEs that mention many.
pub fn extract_addresses(readme: &str) -> Vec<ExtractedAddress> {
    let mut out = Vec::new();
    const MAX: usize = 20;

    // Solana program IDs are base58 strings between 32 and 44 chars (typically
    // 43-44). We do a manual scan rather than a regex crate dep — walk the
    // text, find runs of base58 chars, check the length window.
    let bytes = readme.as_bytes();
    let mut i = 0;
    while i < bytes.len() && out.len() < MAX {
        if !is_base58(bytes[i]) {
            i = i.saturating_add(1);
            continue;
        }
        let start = i;
        while i < bytes.len() && is_base58(bytes[i]) {
            i = i.saturating_add(1);
        }
        let len = i.saturating_sub(start);
        if (32..=44).contains(&len) {
            // Word-boundary check on both sides — reject if surrounded by alnum
            // (in case the run is part of a larger token).
            let before_ok = start == 0 || !bytes[start.saturating_sub(1)].is_ascii_alphanumeric();
            let after_ok = i >= bytes.len() || !bytes[i].is_ascii_alphanumeric();
            if before_ok && after_ok {
                // Heuristic: skip if the candidate looks like a long word made
                // of all-letters (no digits). Real base58 addresses have a
                // mix. Avoids false positives like "ThisIsAReallyLongWord".
                let slice = &readme[start..i];
                if slice.chars().any(|c| c.is_ascii_digit())
                    && slice.chars().any(|c| c.is_ascii_uppercase())
                    && slice.chars().any(|c| c.is_ascii_lowercase())
                {
                    out.push(ExtractedAddress {
                        kind: "solana_program".to_string(),
                        address: slice.to_string(),
                        context: context_window(readme, start, i, 80),
                    });
                }
            }
        }
    }

    // EVM contracts: 0x followed by 40 hex chars. Same word-boundary semantics.
    let mut i: usize = 0;
    while i.saturating_add(42) <= bytes.len() && out.len() < MAX {
        let next_idx = i.saturating_add(1);
        if bytes[i] == b'0' && next_idx < bytes.len() && bytes[next_idx] == b'x' {
            let after = i.saturating_add(2);
            let end = after.saturating_add(40);
            if end <= bytes.len() && (after..end).all(|j| (bytes[j] as char).is_ascii_hexdigit()) {
                let after_ok = end >= bytes.len() || !bytes[end].is_ascii_alphanumeric();
                let before_ok = i == 0 || !bytes[i.saturating_sub(1)].is_ascii_alphanumeric();
                if after_ok && before_ok {
                    out.push(ExtractedAddress {
                        kind: "evm_contract".to_string(),
                        address: readme[i..end].to_string(),
                        context: context_window(readme, i, end, 80),
                    });
                    i = end;
                    continue;
                }
            }
        }
        i = i.saturating_add(1);
    }

    out
}

fn is_base58(b: u8) -> bool {
    // base58 = 1-9, A-H, J-N, P-Z, a-k, m-z (no 0, O, I, l)
    matches!(b, b'1'..=b'9' | b'A'..=b'H' | b'J'..=b'N' | b'P'..=b'Z' | b'a'..=b'k' | b'm'..=b'z')
}

fn context_window(s: &str, start: usize, end: usize, radius: usize) -> String {
    let from = start.saturating_sub(radius);
    let to = end.saturating_add(radius).min(s.len());
    // Snap to char boundaries to avoid panicking inside multi-byte UTF-8.
    let mut from = from;
    while from > 0 && !s.is_char_boundary(from) {
        from = from.saturating_sub(1);
    }
    let mut to = to;
    while to < s.len() && !s.is_char_boundary(to) {
        to = to.saturating_add(1);
    }
    s[from..to].replace('\n', " ").trim().to_string()
}

/// Result of one Layer 3 pass.
#[derive(Debug, serde::Serialize)]
pub struct DeepAnalysisSummary {
    pub considered: usize,
    pub probed: usize,
    /// Servers we couldn't analyze because they had neither npm pkg nor GitHub repo.
    pub skipped: usize,
    pub addresses_found: usize,
    pub firestore_writes: usize,
    pub firestore_write_errors: usize,
    pub elapsed_ms: u64,
}

/// Build a dedicated Layer 3 HTTP client that refuses HTTP redirects so untrusted
/// npm / GitHub responses cannot redirect requests (or GitHub Bearer tokens) into
/// internal hosts or metadata endpoints.
fn build_no_redirect_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .context("build no-redirect layer3 HTTP client")
}

/// Top-level entry point — pulls the authoritative catalog from GCS snapshot
/// first (falling back to Firestore only on miss/error), picks the top N
/// candidates, runs deep analysis on each, re-loads the latest GCS snapshot
/// to apply the Layer 3 delta via CAS (`ifGenerationMatch` + 1 retry on 412),
/// updates `state.cache` in place, and clears the BM25 index so the next
/// search rebuilds from RAM with zero extra Firestore/GCS reads.
pub async fn run_layer3_pass(
    state: &Arc<crate::discovery::DiscoveryState>,
) -> Result<DeepAnalysisSummary> {
    let http = build_no_redirect_client()?;
    run_layer3_pass_with_bases(state, &http, &Bases::default()).await
}

async fn run_layer3_pass_with_bases(
    state: &Arc<crate::discovery::DiscoveryState>,
    http: &reqwest::Client,
    bases: &Bases,
) -> Result<DeepAnalysisSummary> {
    let initial = crate::discovery::load_servers_for_write_pass(state)
        .await
        .context("load discovery index for layer 3")?;
    let candidates = select_top_candidates_from_slice(&initial.servers, MAX_SERVERS_PER_CYCLE);
    let (summary, applied_updates) = run_deep_analysis_opt(
        state.db.get(),
        http,
        &candidates,
        state.github_token.as_deref(),
        bases,
    )
    .await?;

    crate::discovery::commit_pass_delta(
        state,
        initial,
        &applied_updates,
        |srv, analysis| {
            srv.layer3_analysis = Some(analysis.clone());
        },
        "run_layer3_pass",
        "run_layer3_pass_backfill",
    )
    .await;

    Ok(summary)
}

// -- Wire types for npm + GitHub responses --

#[derive(Debug, Deserialize)]
struct NpmDownloads {
    downloads: u64,
}

#[derive(Debug, Deserialize)]
struct GithubRepo {
    stargazers_count: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_github_url_https_with_git_suffix() {
        assert_eq!(
            parse_github_url("https://github.com/foo/bar.git"),
            Some(("foo".to_string(), "bar".to_string()))
        );
    }

    #[test]
    fn parse_github_url_https_no_suffix() {
        assert_eq!(
            parse_github_url("https://github.com/foo/bar"),
            Some(("foo".to_string(), "bar".to_string()))
        );
    }

    #[test]
    fn parse_github_url_with_subpath_truncates_to_owner_repo() {
        assert_eq!(
            parse_github_url("https://github.com/foo/bar/tree/main/packages/server"),
            Some(("foo".to_string(), "bar".to_string()))
        );
    }

    #[test]
    fn parse_github_url_handles_trailing_slash() {
        assert_eq!(
            parse_github_url("https://github.com/foo/bar/"),
            Some(("foo".to_string(), "bar".to_string()))
        );
    }

    #[test]
    fn parse_github_url_rejects_garbage() {
        assert_eq!(parse_github_url(""), None);
        assert_eq!(parse_github_url("https://github.com/"), None);
        assert_eq!(parse_github_url("not a url at all"), None);
    }

    #[test]
    fn extract_addresses_finds_solana_program() {
        let text =
            "Our program is deployed at 2qqVk7kUqffnahiJpcQJCsSd8ErbEUgKTgCn1zYsw64P on mainnet.";
        let addrs = extract_addresses(text);
        assert_eq!(addrs.len(), 1);
        assert_eq!(addrs[0].kind, "solana_program");
        assert_eq!(
            addrs[0].address,
            "2qqVk7kUqffnahiJpcQJCsSd8ErbEUgKTgCn1zYsw64P"
        );
        assert!(addrs[0]
            .context
            .contains("2qqVk7kUqffnahiJpcQJCsSd8ErbEUgKTgCn1zYsw64P"));
    }

    #[test]
    fn extract_addresses_finds_evm_contract() {
        let text = "USDC on Base is at 0x833589fcd6edb6e08f4c7c32d4f71b54bda02913.";
        let addrs = extract_addresses(text);
        assert_eq!(addrs.len(), 1);
        assert_eq!(addrs[0].kind, "evm_contract");
        assert_eq!(
            addrs[0].address,
            "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913"
        );
    }

    #[test]
    fn extract_addresses_finds_both_kinds() {
        let text = "Program 2qqVk7kUqffnahiJpcQJCsSd8ErbEUgKTgCn1zYsw64P on Solana, contract 0x833589fcd6edb6e08f4c7c32d4f71b54bda02913 on Base.";
        let addrs = extract_addresses(text);
        assert_eq!(addrs.len(), 2);
        let kinds: Vec<&str> = addrs.iter().map(|a| a.kind.as_str()).collect();
        assert!(kinds.contains(&"solana_program"));
        assert!(kinds.contains(&"evm_contract"));
    }

    #[test]
    fn extract_addresses_skips_all_letters_runs() {
        // Long all-letter words shouldn't get flagged as program IDs.
        let text = "ThisIsAReallyLongCamelCaseIdentifierWithoutAnyDigits";
        let addrs = extract_addresses(text);
        assert!(
            addrs.is_empty(),
            "all-letter run should not be a Solana address"
        );
    }

    #[test]
    fn extract_addresses_caps_at_max() {
        // Construct a README with many real addresses, ensure we cap at 20.
        let mut text = String::new();
        for _ in 0..30 {
            text.push_str("0x833589fcd6edb6e08f4c7c32d4f71b54bda02913 ");
        }
        let addrs = extract_addresses(&text);
        assert!(addrs.len() <= 20);
    }

    #[test]
    fn select_top_candidates_sorts_by_source_count_then_name() {
        use crate::discovery::models::{
            CashFlowDirection, Layer1Classification, RawServer, ValueToSwarm,
        };
        let now = chrono::Utc::now();
        fn fake(name: &str, source_count: u32) -> EnrichedServer {
            EnrichedServer {
                name: name.to_string(),
                title: None,
                description: None,
                endpoint: None,
                transport: None,
                npm_package: None,
                github_repo: None,
                sources: vec!["x".into()],
                source_count,
                upstream_quality_score: None,
                upstream_visitors_estimate: None,
                classification: Layer1Classification {
                    category: None,
                    cash_flow_direction: Some(CashFlowDirection::EarnsForAgent),
                    currencies: vec![],
                    value_to_swarm: Some(ValueToSwarm::AggregateListing),
                    confident: true,
                    matched_signals: vec!["earning_keyword".into()],
                },
                layer2_classification: None,
                layer3_analysis: None,
                first_seen_at: chrono::Utc::now(),
                last_seen_at: chrono::Utc::now(),
            }
        }
        let _ = (now, fake("ignore", 0)); // silence unused fn warning if compiler optimizes

        let servers = vec![
            fake("zzz", 1),
            fake("aaa", 3),
            fake("bbb", 3),
            fake("ccc", 2),
        ];
        let _ = RawServer {
            name: "ignored".into(),
            title: None,
            description: None,
            endpoint: None,
            transport: None,
            npm_package: None,
            github_repo: None,
            source: "x".into(),
            upstream_quality_score: None,
            upstream_visitors_estimate: None,
        };
        let top = select_top_candidates(servers, 3);
        assert_eq!(top.len(), 3);
        assert_eq!(top[0].name, "aaa"); // 3 sources, alphabetically first
        assert_eq!(top[1].name, "bbb"); // 3 sources, second alphabetically
        assert_eq!(top[2].name, "ccc"); // 2 sources
    }

    #[test]
    fn select_top_candidates_broadens_to_multi_source_and_live_endpoints_and_skips_recently_probed()
    {
        use crate::discovery::models::{Layer1Classification, Layer3Analysis};

        let base = |name: &str| EnrichedServer {
            name: name.to_string(),
            title: None,
            description: None,
            endpoint: None,
            transport: None,
            npm_package: None,
            github_repo: None,
            sources: vec!["x".into()],
            source_count: 1,
            upstream_quality_score: None,
            upstream_visitors_estimate: None,
            classification: Layer1Classification {
                category: None,
                cash_flow_direction: None,
                currencies: vec![],
                value_to_swarm: None,
                confident: false,
                matched_signals: vec![],
            },
            layer2_classification: None,
            layer3_analysis: None,
            first_seen_at: chrono::Utc::now(),
            last_seen_at: chrono::Utc::now(),
        };

        let plain_single = base("plain-single");

        let mut multi_source = base("multi-source");
        multi_source.source_count = 2;

        let mut live_endpoint = base("live-endpoint");
        live_endpoint.endpoint = Some("https://live.example/mcp".into());

        let mut fresh_probed = base("fresh-probed");
        fresh_probed.source_count = 5;
        fresh_probed.layer3_analysis = Some(Layer3Analysis {
            probed: true,
            probed_at: chrono::Utc::now()
                .checked_sub_signed(chrono::Duration::days(2))
                .expect("fresh timestamp"),
            npm_weekly_downloads: Some(100),
            github_stars: Some(50),
            readme_excerpt: Some("excerpt".into()),
            extracted_addresses: vec![],
        });

        let mut stale_probed = base("stale-probed");
        stale_probed.source_count = 4;
        stale_probed.layer3_analysis = Some(Layer3Analysis {
            probed: true,
            probed_at: chrono::Utc::now()
                .checked_sub_signed(chrono::Duration::days(10))
                .expect("stale timestamp"),
            npm_weekly_downloads: Some(10),
            github_stars: Some(5),
            readme_excerpt: Some("excerpt".into()),
            extracted_addresses: vec![],
        });

        let selected = select_top_candidates(
            vec![
                plain_single,
                multi_source,
                live_endpoint,
                fresh_probed,
                stale_probed,
            ],
            10,
        );
        let names: Vec<&str> = selected.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["stale-probed", "multi-source", "live-endpoint"]);
    }

    // -----------------------------------------------------------------------
    // Flow tests for analyze_one over a mock server. The orchestrator does four
    // I/O calls (npm, GitHub repo, GitHub README) and had NO coverage — only
    // the pure helpers (parse_github_url, extract_addresses,
    // select_top_candidates) were tested, while sibling modules in this crate
    // already follow the wiremock pattern.
    // -----------------------------------------------------------------------
    mod flow {
        use super::*;
        use crate::discovery::models::Layer1Classification;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        fn server_with(npm: Option<&str>, repo: Option<&str>) -> EnrichedServer {
            EnrichedServer {
                name: "s".into(),
                title: None,
                description: None,
                endpoint: None,
                transport: None,
                npm_package: npm.map(String::from),
                github_repo: repo.map(String::from),
                sources: vec!["x".into()],
                source_count: 1,
                upstream_quality_score: None,
                upstream_visitors_estimate: None,
                classification: Layer1Classification {
                    category: None,
                    cash_flow_direction: None,
                    currencies: vec![],
                    value_to_swarm: None,
                    confident: false,
                    matched_signals: vec![],
                },
                layer2_classification: None,
                layer3_analysis: None,
                first_seen_at: chrono::Utc::now(),
                last_seen_at: chrono::Utc::now(),
            }
        }

        fn bases(uri: &str) -> Bases {
            Bases {
                npm: uri.to_string(),
                github_api: uri.to_string(),
                github_raw: uri.to_string(),
            }
        }

        #[tokio::test]
        async fn threads_npm_downloads_stars_and_readme_addresses() {
            let mock = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/downloads/point/last-week/my-pkg"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(serde_json::json!({ "downloads": 4321u64 })),
                )
                .mount(&mock)
                .await;
            Mock::given(method("GET"))
                .and(path("/repos/o/r"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(serde_json::json!({ "stargazers_count": 99 })),
                )
                .mount(&mock)
                .await;
            Mock::given(method("GET"))
                .and(path("/o/r/main/README.md"))
                .respond_with(
                    ResponseTemplate::new(200).set_body_string(
                        "pays to 0x1111111111111111111111111111111111111111 on Base",
                    ),
                )
                .mount(&mock)
                .await;

            let srv = server_with(Some("my-pkg"), Some("https://github.com/o/r"));
            let a =
                analyze_one_from(&reqwest::Client::new(), &srv, None, &bases(&mock.uri())).await;

            assert!(a.probed);
            assert_eq!(a.npm_weekly_downloads, Some(4321));
            assert_eq!(a.github_stars, Some(99));
            assert!(a.readme_excerpt.is_some());
            assert!(
                !a.extracted_addresses.is_empty(),
                "the EVM address in the README must be extracted"
            );
        }

        #[tokio::test]
        async fn a_server_with_neither_npm_nor_github_is_not_probed_at_all() {
            let mock = MockServer::start().await;
            // No mocks mounted: any request would 404, so this also proves no
            // call is made.
            let a = analyze_one_from(
                &reqwest::Client::new(),
                &server_with(None, None),
                None,
                &bases(&mock.uri()),
            )
            .await;

            assert!(!a.probed, "nothing to probe means probed stays false");
            assert_eq!(a.npm_weekly_downloads, None);
            assert_eq!(a.github_stars, None);
            assert!(a.extracted_addresses.is_empty());
        }

        #[tokio::test]
        async fn every_upstream_failing_leaves_fields_none_but_still_counts_as_probed() {
            let mock = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(500))
                .mount(&mock)
                .await;

            let srv = server_with(Some("my-pkg"), Some("https://github.com/o/r"));
            let a =
                analyze_one_from(&reqwest::Client::new(), &srv, None, &bases(&mock.uri())).await;

            // probed=true is the contract: we DID attempt this server. The
            // whole pass is best-effort, so one dead upstream must not abort it.
            assert!(a.probed);
            assert_eq!(a.npm_weekly_downloads, None);
            assert_eq!(a.github_stars, None);
            assert_eq!(a.readme_excerpt, None);
            assert!(a.extracted_addresses.is_empty());
        }

        #[tokio::test]
        async fn the_readme_excerpt_is_capped_at_800_chars() {
            let mock = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/o/r/main/README.md"))
                .respond_with(ResponseTemplate::new(200).set_body_string("x".repeat(5_000)))
                .mount(&mock)
                .await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(404))
                .mount(&mock)
                .await;

            let srv = server_with(None, Some("https://github.com/o/r"));
            let a =
                analyze_one_from(&reqwest::Client::new(), &srv, None, &bases(&mock.uri())).await;

            assert_eq!(
                a.readme_excerpt.as_deref().map(str::len),
                Some(800),
                "an unbounded README must not be stored whole"
            );
        }

        #[tokio::test]
        async fn falls_back_to_the_master_branch_when_main_is_absent() {
            let mock = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/o/r/master/README.md"))
                .respond_with(ResponseTemplate::new(200).set_body_string("from master"))
                .mount(&mock)
                .await;
            // Everything else (including /o/r/main/README.md) 404s.
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(404))
                .mount(&mock)
                .await;

            let srv = server_with(None, Some("https://github.com/o/r"));
            let a =
                analyze_one_from(&reqwest::Client::new(), &srv, None, &bases(&mock.uri())).await;

            assert_eq!(a.readme_excerpt.as_deref(), Some("from master"));
        }

        #[tokio::test]
        async fn fetch_github_readme_caps_oversized_response_at_512_kib() {
            let mock = MockServer::start().await;
            let oversized = "A".repeat(MAX_README_BYTES.saturating_add(64 * 1024));
            Mock::given(method("GET"))
                .and(path("/o/huge/main/README.md"))
                .respond_with(ResponseTemplate::new(200).set_body_string(oversized))
                .mount(&mock)
                .await;

            let text = fetch_github_readme(&reqwest::Client::new(), "o", "huge", &mock.uri())
                .await
                .expect("bounded read should return prefix");
            assert_eq!(
                text.len(),
                MAX_README_BYTES,
                "README read must stop at 512 KiB cap"
            );
        }

        #[tokio::test]
        async fn med15_rejects_ssrf_urls_traversal_segments_redirects_and_oversized_json() {
            // 1. Strict https://github.com + ASCII owner/repo validation:
            for bad_url in [
                "http://github.com/foo/bar",
                "https://evil.com/foo/bar",
                "https://github.com.evil.com/foo/bar",
                "https://user:pass@github.com/foo/bar",
                "https://github.com:8443/foo/bar",
                "https://github.com/../admin",
                "https://github.com/foo/..",
                "https://github.com/foo/.",
                "https://github.com/foo/bar%2f..%2fsecret",
                "https://github.com/foo.bar/baz",
            ] {
                assert_eq!(
                    parse_github_url(bad_url),
                    None,
                    "adversarial URL must be rejected: {bad_url}"
                );
            }

            // 2. Strict npm package validation:
            assert_eq!(validate_npm_package("my-pkg"), Some("my-pkg"));
            assert_eq!(
                validate_npm_package("@scope/my-pkg.v1"),
                Some("@scope/my-pkg.v1")
            );
            for bad_pkg in [
                "",
                ".",
                "..",
                "../secret",
                "@scope/../../secret",
                "@scope/pkg/extra",
                "pkg?query=1",
                "pkg#frag",
                "pkg%2f..%2fx",
                "pkg with spaces",
            ] {
                assert_eq!(
                    validate_npm_package(bad_pkg),
                    None,
                    "adversarial npm pkg must be rejected: {bad_pkg}"
                );
            }

            // 3. No-redirect client refuses 302 redirects (blocks redirect SSRF / token leak):
            let mock = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/repos/o/redir"))
                .respond_with(
                    ResponseTemplate::new(302)
                        .insert_header("location", format!("{}/secret-target", mock.uri())),
                )
                .mount(&mock)
                .await;
            Mock::given(method("GET"))
                .and(path("/secret-target"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(serde_json::json!({ "stargazers_count": 777 })),
                )
                .mount(&mock)
                .await;

            let no_redirect = build_no_redirect_client().expect("build client");
            assert_eq!(
                fetch_github_stars(&no_redirect, "o", "redir", Some("ghp_secret"), &mock.uri())
                    .await,
                None,
                "302 redirect must NOT be followed"
            );

            // 4. Oversized JSON responses (> 256 KiB) fail closed without OOM:
            let huge_pad = " ".repeat(MAX_JSON_RESPONSE_BYTES.saturating_add(1_024));
            let huge_npm = format!("{{\"downloads\": 1234, \"pad\": \"{huge_pad}\"}}");
            Mock::given(method("GET"))
                .and(path("/downloads/point/last-week/huge-pkg"))
                .respond_with(ResponseTemplate::new(200).set_body_string(huge_npm))
                .mount(&mock)
                .await;
            assert_eq!(
                fetch_npm_weekly_downloads(&no_redirect, "huge-pkg", &mock.uri()).await,
                None,
                "oversized npm JSON response must be rejected"
            );

            let huge_gh = format!("{{\"stargazers_count\": 55, \"pad\": \"{huge_pad}\"}}");
            Mock::given(method("GET"))
                .and(path("/repos/o/hugejson"))
                .respond_with(ResponseTemplate::new(200).set_body_string(huge_gh))
                .mount(&mock)
                .await;
            assert_eq!(
                fetch_github_stars(&no_redirect, "o", "hugejson", None, &mock.uri()).await,
                None,
                "oversized GitHub JSON response must be rejected"
            );
        }

        #[tokio::test]
        async fn run_layer3_pass_loads_gcs_first_applies_delta_and_retries_412_with_cas() {
            let mock = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/downloads/point/last-week/my-pkg"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(serde_json::json!({ "downloads": 4321u64 })),
                )
                .mount(&mock)
                .await;
            Mock::given(method("GET"))
                .and(path("/repos/o/r"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(serde_json::json!({ "stargazers_count": 99 })),
                )
                .mount(&mock)
                .await;
            Mock::given(method("GET"))
                .and(path("/o/r/main/README.md"))
                .respond_with(
                    ResponseTemplate::new(200).set_body_string(
                        "pays to 0x1111111111111111111111111111111111111111 on Base",
                    ),
                )
                .mount(&mock)
                .await;

            let initial_ts = chrono::DateTime::parse_from_rfc3339("2026-12-28T08:00:00Z")
                .expect("valid ts")
                .with_timezone(&Utc);
            let concurrent_ts = chrono::DateTime::parse_from_rfc3339("2026-12-29T08:00:00Z")
                .expect("valid ts")
                .with_timezone(&Utc);
            let mut candidate = server_with(Some("my-pkg"), Some("https://github.com/o/r"));
            candidate.name = "io.example/l3-target".to_string();
            candidate.source_count = 3;
            let untouched = server_with(None, None);
            let mut concurrent_extra = server_with(None, None);
            concurrent_extra.name = "io.example/added-during-l3".to_string();

            let concurrent_snap = crate::discovery::snapshot::LoadedSnapshot {
                servers: vec![candidate.clone(), untouched.clone(), concurrent_extra],
                refreshed_at: concurrent_ts,
                generation: Some(21),
            };

            let store = Arc::new(
                crate::discovery::tests::MockSnapshotStore::with_data_and_generation(
                    vec![candidate, untouched],
                    initial_ts,
                    20,
                ),
            );
            store.inject_conflict_once(concurrent_snap);

            // Seed stale local RAM cache to prove run_layer3_pass loads GCS first.
            let state = Arc::new(
                crate::discovery::DiscoveryState::new_for_test(vec![server_with(None, None)])
                    .with_snapshot(Arc::clone(&store)
                        as Arc<dyn crate::discovery::snapshot::CatalogSnapshotStore>),
            );

            let summary =
                run_layer3_pass_with_bases(&state, &reqwest::Client::new(), &bases(&mock.uri()))
                    .await
                    .expect("layer3 pass succeeds");
            assert_eq!(summary.considered, 1);
            assert_eq!(summary.probed, 1);
            assert_eq!(summary.addresses_found, 1);
            // 1 initial load + 1 pre-save reload + 1 retry reload on 412 = 3 loads.
            assert_eq!(store.load_calls(), 3);
            assert_eq!(store.save_calls(), 2);
            assert_eq!(store.recorded_if_gen_matches(), vec![Some(20), Some(21)]);

            let saved = store.snapshot_contents().expect("saved snapshot");
            assert_eq!(saved.generation, Some(22));
            assert_eq!(saved.refreshed_at, concurrent_ts);
            assert_eq!(saved.servers.len(), 3);
            assert!(saved
                .servers
                .iter()
                .any(|s| s.name == "io.example/added-during-l3"));
            let updated = saved
                .servers
                .iter()
                .find(|s| s.name == "io.example/l3-target")
                .expect("target server present");
            let l3 = updated
                .layer3_analysis
                .as_ref()
                .expect("layer3 analysis attached");
            assert!(l3.probed);
            assert_eq!(l3.npm_weekly_downloads, Some(4321));
            assert_eq!(l3.github_stars, Some(99));
            assert_eq!(l3.extracted_addresses.len(), 1);

            // Cache was updated in place (not cleared to None), so next search
            // rebuilds BM25 from RAM without re-reading GCS or Firestore.
            assert!(state.cache.lock().await.is_some());
            assert!(state.search_index.lock().await.is_none());
            let idx = crate::discovery::get_or_build_search_index(&state)
                .await
                .expect("search index builds from updated cache");
            assert_eq!(idx.corpus_size(), 3);
            assert_eq!(idx.catalog_refreshed_at, concurrent_ts);
            assert_eq!(store.load_calls(), 3);
        }
    }
}
