//! Pull MCP servers from upstream registries.
//!
//! Active sources:
//!   - Official MCP registry (`registry.modelcontextprotocol.io`)
//!   - `wong2/awesome-mcp-servers` (community markdown awesome-list)
//!   - `appcypher/awesome-mcp-servers` (community markdown awesome-list)
//!   - `tolkonepiu/best-of-mcp-servers` (ranked markdown awesome-list)
//!
//! Future sources gated on credentials / verification: PulseMCP (auth-walled),
//! Smithery (API surface unconfirmed).
//!
//! Each source returns a `Vec<RawServer>` with the source-specific metadata
//! mapped onto the common shape. Errors are returned to the caller so the
//! merge layer can decide how to degrade.

use crate::discovery::models::RawServer;
use anyhow::{Context, Result};

const OFFICIAL_REGISTRY_BASE: &str = "https://registry.modelcontextprotocol.io/v0/servers";

/// Maximum servers to pull from the official registry per cycle. Kept at
/// 25,000 servers / 250 pages (~1s/page → bounded within the 300s
/// `mcp-discovery-refresh` workflow timeout and Cloud Run RAM budget); both
/// caps warn! loudly when hit, while `first_party_seed_servers()` guarantees
/// canonical first-party entries never drop out even when the external
/// registry exceeds pagination caps or degrades.
const MAX_SERVERS: usize = 25_000;

/// Hard per-page response body ceiling (4 MiB) when pulling from the official
/// MCP registry so a malformed or oversized upstream page cannot OOM the worker.
const MAX_OFFICIAL_PAGE_BYTES: usize = 4 * 1024 * 1024;

/// Source label for the deterministic canonical first-party seed batch.
pub const SOURCE_FIRST_PARTY: &str = "first-party";

/// Deterministic canonical first-party MCP server seed(s) merged into every
/// discovery refresh so `provenance == "first-party"` never disappears if the
/// external MCP registry exceeds a pagination cap or degrades. When the
/// official registry also returns `io.github.corsur/swarm-tips`,
/// `merge_and_classify` deduplicates by canonical name (preserving live
/// registry metadata and unioning any missing fields).
pub fn first_party_seed_servers() -> Vec<RawServer> {
    vec![RawServer {
        name: "io.github.corsur/swarm-tips".to_string(),
        title: Some(
            "Swarm Tips — Lean 4 Verification, Open Benchmarks & Read-First MCP".to_string(),
        ),
        description: Some(
            "Read-first Lean 4 proofs, $0 AI benchmarks, /mcp/code sandbox & non-custodial A2A/Solana escrow."
                .to_string(),
        ),
        endpoint: Some("https://mcp.swarm.tips/mcp".to_string()),
        transport: Some("streamable-http".to_string()),
        npm_package: Some("@swarm-tips/client".to_string()),
        github_repo: Some("https://github.com/corsur/swarm-tips".to_string()),
        source: SOURCE_FIRST_PARTY.to_string(),
        upstream_quality_score: None,
        upstream_visitors_estimate: None,
    }]
}

/// User-Agent so the registry maintainers can identify us if we ever cause
/// a problem. Per the discovery plan: "we don't want to be the asshole that
/// gets banned from the official MCP registry."
const USER_AGENT: &str = "SwarmTipsDiscovery/0.1 (+https://swarm.tips)";

/// Pull the full server list from the official MCP registry, paginated by cursor.
/// Returns whatever we got — caller decides what to do with partial failures.
pub async fn pull_official_registry(client: &reqwest::Client) -> Result<Vec<RawServer>> {
    pull_official_registry_from(client, OFFICIAL_REGISTRY_BASE).await
}

/// Core pull with an injectable base URL so ingest-robustness tests can run
/// against a mock registry (wiremock) without network access.
async fn pull_official_registry_from(
    client: &reqwest::Client,
    base: &str,
) -> Result<Vec<RawServer>> {
    // Hard cap on pages to bound time + memory even if pagination loops.
    // 100 servers/page × 250 pages = 25k servers max (~1s/page observed →
    // stays within the 300s `mcp-discovery-refresh` workflow timeout).
    const MAX_PAGES: u32 = 250;
    pull_official_registry_from_with_caps(
        client,
        base,
        MAX_SERVERS,
        MAX_PAGES,
        MAX_OFFICIAL_PAGE_BYTES,
    )
    .await
}

async fn pull_official_registry_from_with_caps(
    client: &reqwest::Client,
    base: &str,
    max_servers: usize,
    max_pages: u32,
    max_page_bytes: usize,
) -> Result<Vec<RawServer>> {
    let mut all = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages_fetched = 0u32;

    loop {
        if pages_fetched >= max_pages {
            tracing::warn!(
                source = "official_mcp",
                pages_fetched,
                "hit MAX_PAGES safety cap during registry pull"
            );
            break;
        }
        if all.len() >= max_servers {
            tracing::warn!(
                source = "official_mcp",
                count = all.len(),
                "hit MAX_SERVERS safety cap during registry pull"
            );
            break;
        }

        // `version=latest` collapses the per-version expansion (one entry
        // per server instead of one per published version) — several-fold
        // fewer pages AND it avoids the registry's slow query path: the
        // unfiltered listing was observed timing out >30s per page while
        // the filtered one answers in ~1s (2026-07-07).
        let mut url = format!("{base}?limit=100&version=latest");
        if let Some(c) = &cursor {
            url.push_str("&cursor=");
            url.push_str(&urlencoding::encode(c));
        }

        // A mid-pagination failure must NOT discard the pages already
        // fetched: with all-or-nothing semantics one slow/flaky page drops
        // the ENTIRE official source for that refresh, and every server
        // that exists only in the official registry silently vanishes from
        // the catalog (observed 2026-07-07: registry latency spikes left
        // the catalog awesome-lists-only). Each page is retried with
        // backoff (the registry's failures are transient latency spikes —
        // without retries the walk dies at a random depth every run and
        // deep pages are never reached). If a page still fails after
        // retries: keep partial progress and log loudly; propagate an
        // error only when the FIRST page fails, so a fully-down registry
        // still surfaces as a source failure.
        const PAGE_ATTEMPTS: u32 = 3;
        let mut page_result: Result<serde_json::Value> = Err(anyhow::anyhow!("no attempt made"));
        for attempt in 1..=PAGE_ATTEMPTS {
            page_result = async {
                let resp = client
                    .get(&url)
                    .header(reqwest::header::USER_AGENT, USER_AGENT)
                    // Per-request override of the shared client's 30s
                    // timeout: registry pages spike past it under load.
                    .timeout(std::time::Duration::from_secs(60))
                    .send()
                    .await
                    .with_context(|| format!("GET {url}"))?;
                if !resp.status().is_success() {
                    anyhow::bail!("official MCP registry returned {} for {url}", resp.status());
                }
                crate::read_response_json_capped(resp, max_page_bytes)
                    .await
                    .context("parse official registry response")
            }
            .await;
            match &page_result {
                Ok(_) => break,
                Err(e) => {
                    tracing::warn!(
                        source = "official_mcp",
                        attempt,
                        pages_fetched,
                        error = %e,
                        "registry page fetch attempt failed"
                    );
                    if attempt < PAGE_ATTEMPTS {
                        tokio::time::sleep(std::time::Duration::from_millis(
                            500_u64.saturating_mul(u64::from(attempt)),
                        ))
                        .await;
                    }
                }
            }
        }

        let body = match page_result {
            Ok(body) => body,
            Err(e) if all.is_empty() => return Err(e),
            Err(e) => {
                tracing::warn!(
                    source = "official_mcp",
                    pages_fetched,
                    partial_count = all.len(),
                    error = %e,
                    "registry page fetch failed after retries — keeping partial results"
                );
                break;
            }
        };

        let servers = body
            .get("servers")
            .and_then(|s| s.as_array())
            .cloned()
            .unwrap_or_default();

        if servers.is_empty() {
            break;
        }

        let mut hit_server_cap = false;
        for s in &servers {
            if all.len() >= max_servers {
                hit_server_cap = true;
                tracing::warn!(
                    source = "official_mcp",
                    count = all.len(),
                    "hit MAX_SERVERS safety cap mid-page during registry pull"
                );
                break;
            }
            if let Some(raw) = parse_official_server(s) {
                all.push(raw);
            }
        }

        // Cursor for next page
        cursor = body
            .get("metadata")
            .and_then(|m| m.get("nextCursor").or_else(|| m.get("next_cursor")))
            .and_then(|c| c.as_str())
            .map(String::from);

        pages_fetched = pages_fetched.saturating_add(1);

        if hit_server_cap || cursor.is_none() {
            break;
        }
    }

    tracing::info!(
        source = "official_mcp",
        count = all.len(),
        pages = pages_fetched,
        "pulled official MCP registry"
    );

    Ok(all)
}

/// Trim an optional string field and collapse empty/whitespace-only values to
/// `None` so blank upstream registry strings never block seed backfill.
fn non_empty_trimmed(val: Option<&str>) -> Option<String> {
    val.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// Parse one server entry from the official registry response.
/// Schema: `{ "server": { "name", "description", "version", "remotes": [...], ... }, "_meta": {...} }`
pub fn parse_official_server(entry: &serde_json::Value) -> Option<RawServer> {
    // Some responses wrap the server in a "server" object; others are flat.
    // Handle both gracefully.
    let server_obj = entry.get("server").unwrap_or(entry);

    let name = non_empty_trimmed(server_obj.get("name").and_then(|v| v.as_str()))?;
    let title = non_empty_trimmed(server_obj.get("title").and_then(|v| v.as_str()));
    let description = non_empty_trimmed(server_obj.get("description").and_then(|v| v.as_str()));

    // Pull endpoint + transport from the first remote, if any.
    let (endpoint, transport) = server_obj
        .get("remotes")
        .and_then(|r| r.as_array())
        .and_then(|arr| arr.first())
        .map(|first| {
            let url = non_empty_trimmed(first.get("url").and_then(|v| v.as_str()));
            let transport = non_empty_trimmed(first.get("type").and_then(|v| v.as_str()));
            (url, transport)
        })
        .unwrap_or((None, None));

    // npm package + github repo are sometimes embedded in the schema's
    // packages or repository fields.
    let github_repo = non_empty_trimmed(
        server_obj
            .get("repository")
            .and_then(|r| r.get("url"))
            .and_then(|u| u.as_str())
            .or_else(|| server_obj.get("repository").and_then(|r| r.as_str())),
    );

    let npm_package = non_empty_trimmed(
        server_obj
            .get("packages")
            .and_then(|p| p.as_array())
            .and_then(|arr| arr.first())
            .and_then(|pkg| pkg.get("name").or_else(|| pkg.get("identifier")))
            .and_then(|n| n.as_str()),
    );

    Some(RawServer {
        name,
        title,
        description,
        endpoint,
        transport,
        npm_package,
        github_repo,
        source: "official".to_string(),
        upstream_quality_score: None,
        upstream_visitors_estimate: None,
    })
}

// -- Awesome-list scrapers (wong2, appcypher) and best-of-mcp scraper --

/// Source labels for the markdown-scraper sources.
pub const SOURCE_AWESOME_WONG2: &str = "awesome-wong2";
pub const SOURCE_AWESOME_APPCYPHER: &str = "awesome-appcypher";
pub const SOURCE_BEST_OF_MCP: &str = "best-of-mcp";

/// Hard cap on entries from any single awesome-list scrape. The biggest list
/// today (wong2) has ~600 entries; 6_000 gives 10x headroom.
const MAX_AWESOME_ENTRIES: usize = 6_000;

/// Hard cap on README size in bytes. Awesome-list READMEs are typically
/// 50-300KB; 5MB is far above any plausible legitimate value.
const MAX_README_BYTES: usize = 5 * 1024 * 1024;

/// Pull and parse a community awesome-list README from a GitHub repo.
/// Used for both `wong2/awesome-mcp-servers` and `appcypher/awesome-mcp-servers`.
pub async fn pull_awesome_mcp(
    client: &reqwest::Client,
    source_label: &'static str,
    owner: &str,
    repo: &str,
) -> Result<Vec<RawServer>> {
    let url = format!("https://raw.githubusercontent.com/{owner}/{repo}/HEAD/README.md");
    let resp = client
        .get(&url)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .send()
        .await
        .with_context(|| format!("GET {url}"))?;

    if !resp.status().is_success() {
        anyhow::bail!("{source_label} README returned {} for {url}", resp.status());
    }

    let bytes = resp.bytes().await.context("read awesome-list body")?;
    if bytes.len() > MAX_README_BYTES {
        anyhow::bail!(
            "{source_label} README is {} bytes, exceeds {} cap",
            bytes.len(),
            MAX_README_BYTES
        );
    }

    let content = String::from_utf8_lossy(&bytes);
    let parsed = parse_awesome_md(&content, source_label);

    tracing::info!(
        source = source_label,
        count = parsed.len(),
        "scraped awesome-list"
    );
    Ok(parsed)
}

/// Pull and parse the `tolkonepiu/best-of-mcp-servers` ranked README.
/// Best-of uses a `<details><summary>` structure that's distinct from a plain
/// awesome-list, so it has its own parser.
pub async fn pull_best_of_mcp(client: &reqwest::Client) -> Result<Vec<RawServer>> {
    const URL: &str =
        "https://raw.githubusercontent.com/tolkonepiu/best-of-mcp-servers/HEAD/README.md";

    let resp = client
        .get(URL)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .send()
        .await
        .with_context(|| format!("GET {URL}"))?;

    if !resp.status().is_success() {
        anyhow::bail!("best-of-mcp README returned {}", resp.status());
    }

    let bytes = resp.bytes().await.context("read best-of-mcp body")?;
    if bytes.len() > MAX_README_BYTES {
        anyhow::bail!("best-of-mcp README is {} bytes, exceeds cap", bytes.len());
    }

    let content = String::from_utf8_lossy(&bytes);
    let parsed = parse_best_of_md(&content);

    tracing::info!(
        source = SOURCE_BEST_OF_MCP,
        count = parsed.len(),
        "scraped best-of-mcp"
    );
    Ok(parsed)
}

/// Parse the body of an awesome-list README into RawServer records.
/// Tracks the current `## ` heading as a category hint and prepends it to
/// the description so the Layer 1 classifier sees it.
pub fn parse_awesome_md(content: &str, source_label: &str) -> Vec<RawServer> {
    let mut out: Vec<RawServer> = Vec::new();
    let mut current_section = String::new();
    let mut seen_keys: std::collections::HashSet<String> = std::collections::HashSet::new();

    for line in content.lines() {
        if out.len() >= MAX_AWESOME_ENTRIES {
            break;
        }

        let trimmed = line.trim_start();

        // Track section headings (## Heading or ### Heading)
        if let Some(rest) = trimmed.strip_prefix("## ") {
            current_section = clean_heading(rest);
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("### ") {
            current_section = clean_heading(rest);
            continue;
        }

        if !trimmed.starts_with("- ") && !trimmed.starts_with("* ") {
            continue;
        }

        let Some((name, url, desc)) = extract_link_and_desc(trimmed) else {
            continue;
        };

        // Filter: must look like an MCP server entry — either points at GitHub
        // or has "mcp" in its description. Drops random links in intro prose.
        let is_github = url.contains("github.com/");
        let mentions_mcp = desc.to_lowercase().contains("mcp");
        if !is_github && !mentions_mcp {
            continue;
        }

        let key = name.to_lowercase();
        if !seen_keys.insert(key) {
            continue;
        }

        let github_repo = if is_github { Some(url.clone()) } else { None };
        let combined_desc = if current_section.is_empty() {
            desc.clone()
        } else {
            format!("[{current_section}] {desc}")
        };

        out.push(RawServer {
            name,
            title: None,
            description: Some(combined_desc),
            endpoint: None,
            transport: None,
            npm_package: None,
            github_repo,
            source: source_label.to_string(),
            upstream_quality_score: None,
            upstream_visitors_estimate: None,
        });
    }

    out
}

/// Parse the body of `tolkonepiu/best-of-mcp-servers/README.md`. Each project
/// is one line with a `<details><summary>` block embedding the GitHub URL,
/// rank notation (`(🥇29 ·  ⭐ 39K)`), description, and language tags.
pub fn parse_best_of_md(content: &str) -> Vec<RawServer> {
    let mut out: Vec<RawServer> = Vec::new();
    let mut seen_keys: std::collections::HashSet<String> = std::collections::HashSet::new();

    for line in content.lines() {
        if out.len() >= MAX_AWESOME_ENTRIES {
            break;
        }

        if !line.contains("<details><summary>") {
            continue;
        }

        let Some(github_url) = extract_first_github_url(line) else {
            continue;
        };
        let name = repo_path_from_github_url(&github_url);
        if name.is_empty() {
            continue;
        }

        let description = extract_best_of_description(line);
        let key = name.to_lowercase();
        if !seen_keys.insert(key) {
            continue;
        }

        out.push(RawServer {
            name,
            title: None,
            description,
            endpoint: None,
            transport: None,
            npm_package: None,
            github_repo: Some(github_url),
            source: SOURCE_BEST_OF_MCP.to_string(),
            upstream_quality_score: None,
            upstream_visitors_estimate: None,
        });
    }

    out
}

/// Strip emoji prefixes and `<a name="..."></a>` anchors from a markdown
/// heading, leaving just the human-readable category name.
fn clean_heading(raw: &str) -> String {
    let mut s = raw.trim().to_string();

    // Drop leading non-alphanumeric characters (emoji, punctuation) so a
    // heading like "📂 <a name=\"foo\"></a>File Systems" becomes
    // "<a name=\"foo\"></a>File Systems".
    while let Some(first) = s.chars().next() {
        if first.is_ascii_alphanumeric() || first == '<' || first == '_' {
            break;
        }
        let len = first.len_utf8();
        s = s[len..].to_string();
        s = s.trim_start().to_string();
    }

    // Strip an inline `<a name="..."></a>` anchor by jumping past `</a>`.
    if s.starts_with('<') {
        if let Some(end) = s.find("</a>") {
            // saturating_add: end + 4 is bounded by s.len() since `find`
            // returned a valid byte offset and "</a>" is 4 bytes.
            let after = end.saturating_add(4);
            s = s.get(after..).unwrap_or("").trim().to_string();
        }
    }

    s
}

/// Extract `(name, url, description)` from a single markdown list item.
/// Handles the variants seen in awesome-mcp-servers READMEs:
///   - `- **[Name](url)** - desc`
///   - `- <img...> [Name](url) - desc`
///   - `- [Name](url) - desc`
fn extract_link_and_desc(line: &str) -> Option<(String, String, String)> {
    // Find first '[' and the ']( pair that closes it. All arithmetic on
    // string indices uses checked_add to honor `clippy::arithmetic_side_effects`.
    let lb = line.find('[')?;
    let name_start = lb.checked_add(1)?;
    let after_lb = line.get(name_start..)?;
    let rb_rel = after_lb.find("](")?;
    let name_end = name_start.checked_add(rb_rel)?;
    let name = line.get(name_start..name_end)?.trim().to_string();
    if name.is_empty() {
        return None;
    }

    let url_start = name_end.checked_add(2)?;
    let after_url_open = line.get(url_start..)?;
    let rp_rel = after_url_open.find(')')?;
    let url_end = url_start.checked_add(rp_rel)?;
    let url = line.get(url_start..url_end)?.trim().to_string();
    if url.is_empty() {
        return None;
    }

    // After the closing `)`, the suffix looks like one of:
    //   `** - desc`            (wong2 bold form)
    //   ` - desc`              (appcypher plain form)
    //   `<sup>1</sup> - desc`  (appcypher with disambiguation superscript)
    //   `** - desc with - dashes` (wong2 with dashes inside the description)
    // Strip any closing bold markers and `<sup>...</sup>` tags, then expect
    // a leading "- " separator.
    let after_paren = url_end.checked_add(1)?;
    let mut suffix = line.get(after_paren..)?.trim_start();

    // Strip closing bold marker (**) if present.
    if let Some(rest) = suffix.strip_prefix("**") {
        suffix = rest.trim_start();
    }

    // Skip any number of `<sup>...</sup>` superscripts (appcypher uses
    // nested ones like `<sup><sup>1</sup></sup>`).
    while suffix.starts_with("<sup>") {
        let close_rel = suffix.find("</sup>")?;
        let after_close = close_rel.checked_add(6)?;
        suffix = suffix.get(after_close..)?.trim_start();
    }

    // Now expect a leading dash separator.
    let desc_str = suffix
        .strip_prefix("- ")
        .or_else(|| suffix.strip_prefix("— "))
        .or_else(|| suffix.strip_prefix("– "))?;

    let desc = desc_str.trim().to_string();
    if desc.is_empty() {
        return None;
    }

    Some((name, url, desc))
}

/// Find the first `https://github.com/owner/repo` URL on a line and return it.
/// Stops the URL at the first quote, angle bracket, whitespace, or paren.
fn extract_first_github_url(line: &str) -> Option<String> {
    const KEY: &str = "https://github.com/";
    let start = line.find(KEY)?;
    let rest = line.get(start..)?;
    let end = rest.find(['"', '<', ' ', ')', '\'']).unwrap_or(rest.len());
    let url = rest.get(..end)?.trim_end_matches('/').to_string();
    if url.len() <= KEY.len() {
        return None;
    }
    Some(url)
}

/// Convert `https://github.com/owner/repo` -> `owner/repo`.
fn repo_path_from_github_url(url: &str) -> String {
    url.strip_prefix("https://github.com/")
        .unwrap_or("")
        .trim_end_matches('/')
        .to_string()
}

/// Extract the project description from a best-of-mcp `<details><summary>` line.
/// Format: `<b><a href="...">name</a></b> (rank · ⭐ stars) - description. <code>...`
/// We anchor on `</a></b>` and take the text between the first ` - ` after that
/// and the next `<code>` or `</summary>`.
fn extract_best_of_description(line: &str) -> Option<String> {
    let anchor_end = line.find("</a></b>")?;
    let after_anchor_start = anchor_end.checked_add(8)?;
    let after_anchor = line.get(after_anchor_start..)?;

    let dash_idx = after_anchor.find(" - ")?;
    let after_dash_start = dash_idx.checked_add(3)?;
    let after_dash = after_anchor.get(after_dash_start..)?;

    let stop_idx = after_dash
        .find("<code>")
        .or_else(|| after_dash.find("</summary>"))
        .unwrap_or(after_dash.len());

    let desc = after_dash
        .get(..stop_idx)?
        .trim()
        .trim_end_matches('.')
        .trim()
        .to_string();
    if desc.is_empty() {
        return None;
    }
    Some(desc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_official_server_minimal() {
        let json = serde_json::json!({
            "server": {
                "name": "io.github.example/foo",
                "description": "Example MCP server",
                "version": "0.1.0"
            }
        });
        let parsed = parse_official_server(&json).expect("should parse");
        assert_eq!(parsed.name, "io.github.example/foo");
        assert_eq!(parsed.description.as_deref(), Some("Example MCP server"));
        assert_eq!(parsed.source, "official");
    }

    #[test]
    fn parse_official_server_with_remote() {
        let json = serde_json::json!({
            "server": {
                "name": "io.github.example/bar",
                "description": "Bar server",
                "remotes": [
                    {"type": "streamable-http", "url": "https://example.com/mcp"}
                ]
            }
        });
        let parsed = parse_official_server(&json).expect("should parse");
        assert_eq!(parsed.endpoint.as_deref(), Some("https://example.com/mcp"));
        assert_eq!(parsed.transport.as_deref(), Some("streamable-http"));
    }

    #[test]
    fn parse_official_server_flat_form() {
        // Some responses might inline the server fields directly without
        // wrapping in {"server": ...}. The parser should handle both.
        let json = serde_json::json!({
            "name": "io.github.flat/baz",
            "description": "Flat schema"
        });
        let parsed = parse_official_server(&json).expect("should parse flat");
        assert_eq!(parsed.name, "io.github.flat/baz");
    }

    #[test]
    fn parse_official_server_drops_empty_name() {
        let json = serde_json::json!({"server": {"name": ""}});
        assert!(parse_official_server(&json).is_none());
    }

    #[test]
    fn parse_official_server_drops_missing_name() {
        let json = serde_json::json!({"server": {"description": "no name"}});
        assert!(parse_official_server(&json).is_none());
    }

    // -- awesome-list parser tests --

    #[test]
    fn extract_link_and_desc_wong2_bold_form() {
        let line = "- **[Apify](https://github.com/apify/actors-mcp-server)** - Use 3,000+ pre-built tools to extract data from websites.";
        let (name, url, desc) = extract_link_and_desc(line).expect("should parse");
        assert_eq!(name, "Apify");
        assert_eq!(url, "https://github.com/apify/actors-mcp-server");
        assert!(desc.starts_with("Use 3,000+ pre-built tools"));
    }

    #[test]
    fn extract_link_and_desc_appcypher_img_form() {
        let line = "- <img src=\"https://cdn.simpleicons.org/files/4CAF50\" height=\"14\"/> [Backup](https://github.com/hexitex/MCP-Backup-Server) - Provides file and folder backup and restoration capabilities";
        let (name, url, desc) = extract_link_and_desc(line).expect("should parse");
        assert_eq!(name, "Backup");
        assert_eq!(url, "https://github.com/hexitex/MCP-Backup-Server");
        assert!(desc.contains("backup and restoration"));
    }

    #[test]
    fn extract_link_and_desc_drops_no_dash() {
        // No " - " separator means we can't split off a description.
        let line = "- [Foo](https://example.com)";
        assert!(extract_link_and_desc(line).is_none());
    }

    #[test]
    fn extract_link_and_desc_drops_empty_url() {
        let line = "- [Foo]() - some desc";
        assert!(extract_link_and_desc(line).is_none());
    }

    #[test]
    fn parse_awesome_md_extracts_entries_under_section() {
        let md = r#"
# Some intro

## Browser Automation

- **[21st.dev Magic](https://github.com/21st-dev/magic-mcp)** - Create crafted UI components.
- **[AgentQL](https://github.com/tinyfish-io/agentql-mcp)** - Get structured data from unstructured web.

## Random links

- [Just a blog post](https://example.com/blog) - Random external link with no relation to the protocol.
"#;
        let parsed = parse_awesome_md(md, SOURCE_AWESOME_WONG2);
        assert_eq!(parsed.len(), 2, "should pick up the two MCP entries only");
        assert_eq!(parsed[0].name, "21st.dev Magic");
        assert_eq!(parsed[1].name, "AgentQL");
        // Section heading should be embedded in the description.
        assert!(parsed[0]
            .description
            .as_deref()
            .unwrap()
            .contains("Browser Automation"));
        // Github URL should be captured.
        assert_eq!(
            parsed[0].github_repo.as_deref(),
            Some("https://github.com/21st-dev/magic-mcp")
        );
        // Source label set correctly.
        assert_eq!(parsed[0].source, SOURCE_AWESOME_WONG2);
    }

    #[test]
    fn parse_awesome_md_dedupes_within_one_source() {
        let md = r#"
## Cat A
- **[Foo](https://github.com/owner/foo)** - desc one
## Cat B
- **[Foo](https://github.com/owner/foo)** - desc two
"#;
        let parsed = parse_awesome_md(md, SOURCE_AWESOME_WONG2);
        assert_eq!(parsed.len(), 1, "should dedupe by lowercased name");
    }

    #[test]
    fn parse_awesome_md_keeps_non_github_when_mentions_mcp() {
        let md = r#"
## Hosted
- **[Audioscrape](https://www.audioscrape.com/docs/mcp)** - Official remote MCP server for podcast search.
"#;
        let parsed = parse_awesome_md(md, SOURCE_AWESOME_APPCYPHER);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "Audioscrape");
        assert!(parsed[0].github_repo.is_none());
    }

    #[test]
    fn clean_heading_strips_emoji_and_anchors() {
        assert_eq!(
            clean_heading("📂 <a name=\"file-systems\"></a>File Systems"),
            "File Systems"
        );
        assert_eq!(clean_heading("Aggregators"), "Aggregators");
        assert_eq!(clean_heading("🔄 Version Control"), "Version Control");
    }

    // -- best-of-mcp parser tests --

    #[test]
    fn extract_first_github_url_picks_first_repo() {
        let line = r#"<details><summary><b><a href="https://github.com/mindsdb/mindsdb">mindsdb/mindsdb</a></b> (🥇29 ·  ⭐ 39K) - Connect data."#;
        assert_eq!(
            extract_first_github_url(line).as_deref(),
            Some("https://github.com/mindsdb/mindsdb")
        );
    }

    #[test]
    fn extract_first_github_url_returns_none_when_absent() {
        assert!(extract_first_github_url("plain text").is_none());
    }

    #[test]
    fn repo_path_from_github_url_simple() {
        assert_eq!(
            repo_path_from_github_url("https://github.com/foo/bar"),
            "foo/bar"
        );
        assert_eq!(
            repo_path_from_github_url("https://github.com/foo/bar/"),
            "foo/bar"
        );
        assert_eq!(repo_path_from_github_url("https://example.com"), "");
    }

    #[test]
    fn extract_best_of_description_strips_code_tags() {
        let line = r#"<details><summary><b><a href="https://github.com/foo/bar">foo/bar</a></b> (🥇29 ·  ⭐ 39K) - The description here. <code>tag</code></summary>"#;
        assert_eq!(
            extract_best_of_description(line).as_deref(),
            Some("The description here")
        );
    }

    #[test]
    fn extract_best_of_description_handles_summary_close_only() {
        let line = r#"<details><summary><b><a href="https://github.com/foo/bar">foo/bar</a></b> (rank) - Short text.</summary>"#;
        assert_eq!(
            extract_best_of_description(line).as_deref(),
            Some("Short text")
        );
    }

    #[test]
    fn parse_best_of_md_extracts_entries() {
        let md = r#"
# Header

<br>

## Aggregators

<details><summary><b><a href="https://github.com/mindsdb/mindsdb">mindsdb/mindsdb</a></b> (🥇29 ·  ⭐ 39K) - Connect and unify data across various platforms with MindsDB. <code>❗Unlicensed</code></summary>

- [GitHub](https://github.com/mindsdb/mindsdb) (👨‍💻 890 · 🔀 6.2K)
</details>
<details><summary><b><a href="https://github.com/PipedreamHQ/pipedream">PipedreamHQ/pipedream</a></b> (🥇29 ·  ⭐ 11K) - Connect with 2,500 APIs and prebuilt tools. <code>MIT</code></summary>
</details>
"#;
        let parsed = parse_best_of_md(md);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "mindsdb/mindsdb");
        assert_eq!(
            parsed[0].github_repo.as_deref(),
            Some("https://github.com/mindsdb/mindsdb")
        );
        assert!(parsed[0]
            .description
            .as_deref()
            .unwrap()
            .contains("MindsDB"));
        assert_eq!(parsed[0].source, SOURCE_BEST_OF_MCP);
        assert_eq!(parsed[1].name, "PipedreamHQ/pipedream");
    }

    #[test]
    fn parse_best_of_md_dedupes_within_source() {
        let md = r#"
<details><summary><b><a href="https://github.com/foo/bar">foo/bar</a></b> (rank) - first.</summary></details>
<details><summary><b><a href="https://github.com/foo/bar">foo/bar</a></b> (rank) - second.</summary></details>
"#;
        let parsed = parse_best_of_md(md);
        assert_eq!(parsed.len(), 1);
    }

    #[test]
    fn parse_best_of_md_skips_lines_without_details() {
        let md = "## Just a heading\n\nplain paragraph\n";
        assert!(parse_best_of_md(md).is_empty());
    }

    // -- ingest-robustness tests (wiremock; encode the 2026-07-07 lessons) --

    fn page_body(names: &[&str], next_cursor: Option<&str>) -> serde_json::Value {
        let servers: Vec<serde_json::Value> = names
            .iter()
            .map(|n| serde_json::json!({"server": {"name": n, "description": "d"}}))
            .collect();
        match next_cursor {
            Some(c) => serde_json::json!({"servers": servers, "metadata": {"nextCursor": c}}),
            None => serde_json::json!({"servers": servers, "metadata": {}}),
        }
    }

    #[tokio::test]
    async fn registry_pull_retries_flaky_page_and_completes_walk() {
        use wiremock::matchers::{method, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        // Page 1 always OK, carries a cursor.
        Mock::given(method("GET"))
            .and(query_param("limit", "100"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(page_body(&["a/one", "a/two"], Some("p2"))),
            )
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
        // Page 2 fails twice, then succeeds — retries must absorb this.
        Mock::given(method("GET"))
            .and(query_param("cursor", "p2"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(2)
            .expect(2)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(query_param("cursor", "p2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page_body(&["b/three"], None)))
            .expect(1)
            .mount(&server)
            .await;

        let client = reqwest::Client::new();
        let got = pull_official_registry_from(&client, &format!("{}/v0/servers", server.uri()))
            .await
            .expect("walk should complete after retries");
        let names: Vec<&str> = got.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["a/one", "a/two", "b/three"]);
    }

    #[tokio::test]
    async fn registry_pull_keeps_partial_when_page_fails_after_retries() {
        use wiremock::matchers::{method, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(query_param("limit", "100"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(page_body(&["a/one"], Some("p2"))),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;
        // Page 2 fails on every attempt → partial results, not an error.
        Mock::given(method("GET"))
            .and(query_param("cursor", "p2"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let client = reqwest::Client::new();
        let got = pull_official_registry_from(&client, &format!("{}/v0/servers", server.uri()))
            .await
            .expect("partial walk must return Ok with the pages we got");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].name, "a/one");
    }

    #[tokio::test]
    async fn registry_pull_errors_when_first_page_never_succeeds() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;

        let client = reqwest::Client::new();
        let got =
            pull_official_registry_from(&client, &format!("{}/v0/servers", server.uri())).await;
        assert!(
            got.is_err(),
            "fully-down registry must surface as a source failure"
        );
    }

    #[tokio::test]
    async fn registry_pull_passes_version_latest_query_param_regression_43f5cf80() {
        use wiremock::matchers::{method, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(query_param("limit", "100"))
            .and(query_param("version", "latest"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(page_body(&["io.github.corsur/swarm"], None)),
            )
            .expect(1)
            .mount(&server)
            .await;

        let client = reqwest::Client::new();
        let got = pull_official_registry_from(&client, &format!("{}/v0/servers", server.uri()))
            .await
            .expect("registry pull must send version=latest");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].name, "io.github.corsur/swarm");
    }

    #[test]
    fn parse_official_server_normalizes_empty_and_whitespace_fields_to_none() {
        let json = serde_json::json!({
            "server": {
                "name": " io.github.corsur/swarm-tips ",
                "title": "   ",
                "description": "",
                "remotes": [{ "type": " ", "url": "" }],
                "repository": { "url": "   " },
                "packages": [{ "identifier": "" }]
            }
        });
        let parsed = parse_official_server(&json).expect("valid name should parse");
        assert_eq!(parsed.name, "io.github.corsur/swarm-tips");
        assert!(parsed.title.is_none());
        assert!(parsed.description.is_none());
        assert!(parsed.endpoint.is_none());
        assert!(parsed.transport.is_none());
        assert!(parsed.github_repo.is_none());
        assert!(parsed.npm_package.is_none());

        let blank_name = serde_json::json!({"server": {"name": "   "}});
        assert!(parse_official_server(&blank_name).is_none());
    }

    #[tokio::test]
    async fn registry_pull_enforces_max_servers_mid_page_and_caps_page_bytes() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        // 1. Single oversized page containing 5 entries with max_servers=3 stops at exactly 3.
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page_body(
                &["a/1", "a/2", "a/3", "a/4", "a/5"],
                Some("next-page"),
            )))
            .expect(1)
            .mount(&server)
            .await;

        let client = reqwest::Client::new();
        let capped = pull_official_registry_from_with_caps(
            &client,
            &format!("{}/v0/servers", server.uri()),
            3,
            10,
            MAX_OFFICIAL_PAGE_BYTES,
        )
        .await
        .expect("mid-page server cap should succeed with bounded prefix");
        assert_eq!(capped.len(), 3);
        assert_eq!(capped[2].name, "a/3");

        // 2. Oversized page exceeding max_page_bytes is rejected before deserialization.
        let huge_server = MockServer::start().await;
        let huge_desc = "x".repeat(4096);
        let huge_body = serde_json::json!({
            "servers": [{ "server": { "name": "a/huge", "description": huge_desc } }],
            "metadata": {}
        });
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(huge_body))
            .mount(&huge_server)
            .await;

        let err = pull_official_registry_from_with_caps(
            &client,
            &format!("{}/v0/servers", huge_server.uri()),
            100,
            10,
            512,
        )
        .await
        .expect_err("oversized page exceeding byte cap must fail");
        assert!(
            format!("{err:#}").contains("parse official registry response"),
            "unexpected error: {err:#}"
        );
    }
}
