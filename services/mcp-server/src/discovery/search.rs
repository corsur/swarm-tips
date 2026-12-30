//! BM25 search over the full ingested MCP-server catalog.
//!
//! Replaces the retired hand-curated `layer3` substring directory (30
//! entries) with relevance search over every server the discovery
//! pipeline ingests (~2k from the official registry + awesome-lists).
//!
//! Ranking contract (locked 2026-07-07): **fully automated — no manual
//! curation influences the order.** BM25 relevance gates inclusion;
//! survivors are ordered by `bm25_score × quality_prior`, where the
//! prior is computed only from machine-generated signals already in the
//! pipeline: multi-source corroboration (`source_count`), GitHub stars +
//! npm weekly downloads (Layer 3 deep-analysis), upstream quality score
//! (best-of-mcp), and Layer 2 LLM classification confidence.
//! First-party detection is a fact (endpoint/repo domain), not a
//! judgment. Every hit discloses its ranking signals for auditability.
//!
//! ```text
//! DiscoveryCache (Vec<EnrichedServer>)
//!        │  build_index() — on refresh_discovery / lazily on first search
//!        ▼
//! SearchIndex { bm25 engine ── docs by ordinal ── quality priors }
//!        │  search(query, filters, limit)
//!        ▼
//! relevance gate (BM25 match) ─► score × prior ─► filters ─► top-N hits
//! ```

use crate::discovery::models::EnrichedServer;
use bm25::{Document, Language, SearchEngine, SearchEngineBuilder};
use serde::Serialize;

/// First-party apex domains that make an HTTPS endpoint first-party.
/// A fact about where the endpoint lives — not a curation judgment.
const FIRST_PARTY_HOSTS: [&str; 3] = ["swarm.tips", "coordination.game", "shillbot.org"];

/// First-party GitHub org/owner (exact first path segment on `https://github.com`).
const FIRST_PARTY_GITHUB_OWNER: &str = "corsur";

/// First-party MCP registry reverse-DNS prefix.
const FIRST_PARTY_REGISTRY_PREFIX: &str = "io.github.corsur/";

/// Candidate multiplier: how many BM25 hits to pull before filtering and
/// prior-reranking. Bounded so a huge `limit` cannot make the engine scan
/// unboundedly.
const CANDIDATE_FACTOR: usize = 4;
const MAX_CANDIDATES: usize = 400;

/// In-memory search index over one snapshot of the catalog. Immutable
/// once built — rebuilt wholesale when the catalog refreshes.
pub struct SearchIndex {
    engine: SearchEngine<u32>,
    servers: Vec<EnrichedServer>,
    priors: Vec<f64>,
    /// When the underlying catalog snapshot was ingested (cache
    /// `last_refreshed_at`) — surfaced to callers for staleness
    /// disclosure.
    pub catalog_refreshed_at: chrono::DateTime<chrono::Utc>,
}

/// One search hit with its full automated-signal breakdown.
#[derive(Debug, Serialize)]
pub struct SearchHit {
    pub name: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub endpoint: Option<String>,
    pub transport: Option<String>,
    pub npm_package: Option<String>,
    pub github_repo: Option<String>,
    pub category: Option<String>,
    pub currencies: Vec<String>,
    /// "first-party" (endpoint/repo on a swarm.tips-operated domain) or
    /// "external". Automated provenance, not a vetting tier.
    pub provenance: &'static str,
    pub ranking_signals: RankingSignals,
}

/// The per-hit ranking disclosure. Everything here is machine-generated.
#[derive(Debug, Serialize)]
pub struct RankingSignals {
    pub bm25_score: f64,
    pub source_count: u32,
    pub github_stars: Option<u32>,
    pub npm_weekly_downloads: Option<u64>,
    pub upstream_quality_score: Option<f32>,
    pub llm_confidence: Option<f32>,
    pub has_live_endpoint: bool,
    pub quality_prior: f64,
    pub final_score: f64,
}

/// Filters applied after the relevance gate.
#[derive(Debug, Default)]
pub struct SearchFilters<'a> {
    pub category: Option<&'a str>,
    pub currency: Option<&'a str>,
    /// "first-party" | "external" (anything else returns zero hits).
    pub provenance: Option<&'a str>,
    /// When true, restrict hits to servers advertising a live `https://` endpoint.
    pub live_only: bool,
}

impl SearchIndex {
    /// Build the index from a catalog snapshot. O(corpus) — ~2k docs is
    /// milliseconds; called on refresh, never per-request.
    pub fn build(
        servers: Vec<EnrichedServer>,
        catalog_refreshed_at: chrono::DateTime<chrono::Utc>,
    ) -> Self {
        // Precondition: ordinals fit the u32 doc-id space.
        assert!(
            servers.len() < u32::MAX as usize,
            "catalog cannot exceed u32 ordinal space"
        );
        let docs: Vec<Document<u32>> = servers
            .iter()
            .enumerate()
            .map(|(i, s)| Document::new(i as u32, index_text(s)))
            .collect();
        let priors: Vec<f64> = servers.iter().map(quality_prior).collect();
        // Postcondition: parallel vectors stay aligned.
        assert_eq!(servers.len(), priors.len(), "priors must align to servers");
        let engine = SearchEngineBuilder::<u32>::with_documents(Language::English, docs).build();
        Self {
            engine,
            servers,
            priors,
            catalog_refreshed_at,
        }
    }

    /// Number of servers in the indexed snapshot.
    pub fn corpus_size(&self) -> usize {
        self.servers.len()
    }

    /// Relevance-gated, prior-reranked search.
    ///
    /// With a non-empty `query`, only BM25 matches are eligible (a
    /// nonsense query returns nothing). With an empty query, the filtered
    /// corpus is browsed in quality-prior order — a discovery mode, still
    /// fully automated.
    pub fn search(&self, query: &str, filters: &SearchFilters, limit: usize) -> Vec<SearchHit> {
        let limit = limit.min(200);
        if limit == 0 {
            return Vec::new();
        }

        // Filter and rank lightweight `(final_score, ordinal, bm25_score, prior)`
        // tuples FIRST so browse-mode queries over 25k+ servers never allocate
        // `SearchHit` strings or parse endpoint URLs for non-winning entries.
        let mut ranked: Vec<(f64, u32, f64, f64)> = if query.trim().is_empty() {
            self.servers
                .iter()
                .enumerate()
                .filter_map(|(idx, server)| {
                    if !matches_filters(server, filters) {
                        return None;
                    }
                    let prior = *self.priors.get(idx)?;
                    Some((prior, idx as u32, 1.0, prior))
                })
                .collect()
        } else {
            let want = (limit.saturating_mul(CANDIDATE_FACTOR)).min(MAX_CANDIDATES);
            self.engine
                .search(query, want)
                .into_iter()
                .filter_map(|r| {
                    let id = r.document.id;
                    let server = self.servers.get(id as usize)?;
                    if !matches_filters(server, filters) {
                        return None;
                    }
                    let prior = *self.priors.get(id as usize)?;
                    let bm25_score = f64::from(r.score);
                    let final_score = bm25_score * prior;
                    Some((final_score, id, bm25_score, prior))
                })
                .collect()
        };

        let cmp_desc = |a: &(f64, u32, f64, f64), b: &(f64, u32, f64, f64)| {
            b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1))
        };
        if ranked.len() > limit {
            ranked.select_nth_unstable_by(limit, cmp_desc);
            ranked.truncate(limit);
        }
        ranked.sort_by(cmp_desc);

        ranked
            .into_iter()
            .filter_map(|(final_score, id, bm25_score, prior)| {
                let server = self.servers.get(id as usize)?;
                Some(to_hit(server, bm25_score, prior, final_score))
            })
            .collect()
    }
}

/// The indexed text for one server: every automated textual field the
/// pipeline produces. Hand-written curation text is intentionally absent.
fn index_text(s: &EnrichedServer) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(8);
    parts.push(s.name.clone());
    if let Some(t) = &s.title {
        parts.push(t.clone());
    }
    if let Some(d) = &s.description {
        parts.push(d.clone());
    }
    if let Some(c) = effective_category(s) {
        parts.push(c);
    }
    let currencies = effective_currencies(s);
    if !currencies.is_empty() {
        parts.push(currencies.join(" "));
    }
    if let Some(l3) = &s.layer3_analysis {
        if let Some(readme) = &l3.readme_excerpt {
            parts.push(readme.clone());
        }
    }
    parts.join("\n")
}

/// True when `s.endpoint` is a valid `https://` URL with a non-empty host.
pub(crate) fn has_live_https_endpoint(s: &EnrichedServer) -> bool {
    s.endpoint.as_deref().is_some_and(|raw| {
        url::Url::parse(raw.trim()).is_ok_and(|u| {
            u.scheme() == "https"
                && u.host_str().is_some()
                && u.username().is_empty()
                && u.password().is_none()
        })
    })
}

fn is_streamable_http_transport(s: &EnrichedServer) -> bool {
    s.transport
        .as_deref()
        .map(str::trim)
        .is_some_and(|t| t.eq_ignore_ascii_case("streamable-http"))
}

/// Quality prior from automated signals only. Neutral = 1.0, boosts to
/// 2.0 max so relevance stays dominant (engine-panel F1: relevance gates,
/// quality reorders — never overwhelms). Degenerate repetitive text
/// (keyword stuffing) is penalized below 1.0 by the content-diversity
/// factor — also machine-derived, no curation.
fn quality_prior(s: &EnrichedServer) -> f64 {
    let mut q = 1.0_f64;
    // Multi-source corroboration: 1 source → +0.10, 4 sources → +0.24.
    q += 0.15 * f64::from(s.source_count).ln_1p();
    if let Some(l3) = &s.layer3_analysis {
        if let Some(stars) = l3.github_stars {
            q += (0.05 * f64::from(stars).ln_1p() / std::f64::consts::LN_10).min(0.25);
        }
        if let Some(dl) = l3.npm_weekly_downloads {
            q += (0.05 * (dl as f64).ln_1p() / std::f64::consts::LN_10).min(0.25);
        }
    }
    if let Some(uq) = s.upstream_quality_score {
        q += 0.2 * f64::from(uq.clamp(0.0, 1.0));
    }
    if let Some(l2) = &s.layer2_classification {
        q += 0.1 * f64::from(l2.confidence.clamp(0.0, 1.0));
    }
    // Machine-verifiable live remote endpoint & Streamable HTTP transport boost.
    if has_live_https_endpoint(s) {
        q += 0.18;
    }
    if is_streamable_http_transport(s) {
        q += 0.25;
    }
    q *= diversity_factor(s);
    let q = q.clamp(0.1, 2.0);
    // Postcondition: bounded so neither spam-burial nor popularity can
    // overwhelm the BM25 relevance gate.
    assert!((0.1..=2.0).contains(&q), "quality prior out of bounds");
    q
}

/// Content-diversity factor: keyword-stuffed descriptions repeat a handful
/// of tokens, so their unique-token ratio collapses while natural prose
/// stays high. Quadratic penalty below the 0.5 ratio; short texts (where a
/// low ratio is not evidence of stuffing) are exempt. Fully automated —
/// derived from the server's own published text.
fn diversity_factor(s: &EnrichedServer) -> f64 {
    let text = format!(
        "{} {} {}",
        s.name,
        s.title.as_deref().unwrap_or(""),
        s.description.as_deref().unwrap_or("")
    )
    .to_lowercase();
    let tokens: Vec<&str> = text.split_whitespace().collect();
    if tokens.len() < 12 {
        return 1.0;
    }
    let unique: std::collections::HashSet<&str> = tokens.iter().copied().collect();
    let ratio = unique.len() as f64 / tokens.len() as f64;
    if ratio >= 0.5 {
        1.0
    } else {
        (ratio / 0.5).powi(2)
    }
}

fn is_first_party_endpoint(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw.trim()) else {
        return false;
    };
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    FIRST_PARTY_HOSTS
        .iter()
        .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
}

fn is_first_party_github_repo(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw.trim()) else {
        return false;
    };
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    if !parsed
        .host_str()
        .is_some_and(|h| h.eq_ignore_ascii_case("github.com"))
    {
        return false;
    }
    let Some(mut segments) = parsed.path_segments() else {
        return false;
    };
    let Some(owner) = segments.next() else {
        return false;
    };
    let Some(repo) = segments.next() else {
        return false;
    };
    owner.eq_ignore_ascii_case(FIRST_PARTY_GITHUB_OWNER) && !repo.is_empty()
}

fn is_first_party_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower.starts_with(FIRST_PARTY_REGISTRY_PREFIX)
        && lower.len() > FIRST_PARTY_REGISTRY_PREFIX.len()
}

fn is_first_party_npm_package(pkg: &str) -> bool {
    let trimmed = pkg.trim().to_ascii_lowercase();
    trimmed.starts_with("@swarm-tips/")
}

/// First-party is a fact about where the server lives, not a judgment.
/// Any present execution target (`endpoint`, `npm_package`) MUST itself belong
/// to a first-party origin; self-declared `github_repo` or registry `name`
/// metadata alone can never promote an external endpoint or third-party npm
/// package into `"first-party"` provenance (P1-24).
fn is_first_party(s: &EnrichedServer) -> bool {
    if let Some(ep) = s.endpoint.as_deref() {
        if !is_first_party_endpoint(ep) {
            return false;
        }
    }
    if let Some(pkg) = s.npm_package.as_deref() {
        if !is_first_party_npm_package(pkg) {
            return false;
        }
    }
    if let Some(repo) = s.github_repo.as_deref() {
        if !is_first_party_github_repo(repo) {
            return false;
        }
    }
    s.endpoint.as_deref().is_some_and(is_first_party_endpoint)
        || s.npm_package
            .as_deref()
            .is_some_and(is_first_party_npm_package)
        || (s.sources.iter().any(|src| src == "official") && is_first_party_name(&s.name))
        || (s.endpoint.is_none()
            && s.npm_package.is_none()
            && s.github_repo
                .as_deref()
                .is_some_and(is_first_party_github_repo))
}

/// Category with Layer-2 fallback (Layer 1 stays authoritative when set).
fn effective_category(s: &EnrichedServer) -> Option<String> {
    let l1 = s.classification.category;
    let l2 = s.layer2_classification.as_ref().and_then(|c| c.category);
    l1.or(l2).map(|c| format!("{c:?}").to_lowercase())
}

/// Currencies merged across Layer 1 + Layer 2 (deduped, lowercased).
fn effective_currencies(s: &EnrichedServer) -> Vec<String> {
    let mut out: Vec<String> = s
        .classification
        .currencies
        .iter()
        .chain(
            s.layer2_classification
                .iter()
                .flat_map(|c| c.currencies.iter()),
        )
        .map(|c| c.to_lowercase())
        .collect();
    out.sort();
    out.dedup();
    out
}

fn matches_filters(s: &EnrichedServer, filters: &SearchFilters) -> bool {
    if filters.live_only && !has_live_https_endpoint(s) {
        return false;
    }
    if let Some(cat) = filters.category {
        let cat = cat.to_lowercase();
        match effective_category(s) {
            Some(c) if c.contains(&cat) => {}
            _ => return false,
        }
    }
    if let Some(cur) = filters.currency {
        let cur = cur.to_lowercase();
        if !effective_currencies(s).iter().any(|c| c.contains(&cur)) {
            return false;
        }
    }
    if let Some(p) = filters.provenance {
        let first_party = is_first_party(s);
        match p {
            "first-party" if first_party => {}
            "external" if !first_party => {}
            _ => return false,
        }
    }
    true
}

fn to_hit(s: &EnrichedServer, bm25_score: f64, prior: f64, final_score: f64) -> SearchHit {
    SearchHit {
        name: s.name.clone(),
        title: s.title.clone(),
        description: s.description.as_ref().map(|d| truncate(d, 400)),
        endpoint: s.endpoint.clone(),
        transport: s.transport.clone(),
        npm_package: s.npm_package.clone(),
        github_repo: s.github_repo.clone(),
        category: effective_category(s),
        currencies: effective_currencies(s),
        provenance: if is_first_party(s) {
            "first-party"
        } else {
            "external"
        },
        ranking_signals: RankingSignals {
            bm25_score,
            source_count: s.source_count,
            github_stars: s.layer3_analysis.as_ref().and_then(|l| l.github_stars),
            npm_weekly_downloads: s
                .layer3_analysis
                .as_ref()
                .and_then(|l| l.npm_weekly_downloads),
            upstream_quality_score: s.upstream_quality_score,
            llm_confidence: s.layer2_classification.as_ref().map(|c| c.confidence),
            has_live_endpoint: has_live_https_endpoint(s),
            quality_prior: prior,
            final_score,
        },
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    format!("{}…", &s[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::models::{
        CashFlowDirection, Category, Layer1Classification, Layer3Analysis, ValueToSwarm,
    };

    fn make_server(name: &str, description: &str) -> EnrichedServer {
        EnrichedServer {
            name: name.to_string(),
            title: None,
            description: Some(description.to_string()),
            endpoint: None,
            transport: None,
            npm_package: None,
            github_repo: None,
            sources: vec!["official".to_string()],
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

    fn build(servers: Vec<EnrichedServer>) -> SearchIndex {
        SearchIndex::build(servers, chrono::Utc::now())
    }

    #[test]
    fn relevant_query_ranks_matching_server_first() {
        let idx = build(vec![
            make_server("weather-tools", "Fetch weather forecasts and alerts"),
            make_server(
                "solana-defi",
                "Swap tokens on Solana DEXes, USDC and SOL liquidity",
            ),
            make_server("pdf-reader", "Extract text from PDF documents"),
        ]);
        let hits = idx.search("solana defi swap", &SearchFilters::default(), 10);
        assert!(!hits.is_empty(), "expected at least one hit");
        assert_eq!(hits[0].name, "solana-defi");
    }

    #[test]
    fn nonsense_query_returns_empty() {
        let idx = build(vec![
            make_server("weather-tools", "Fetch weather forecasts"),
            make_server("pdf-reader", "Extract text from PDF documents"),
        ]);
        let hits = idx.search("zqxvbn floop", &SearchFilters::default(), 10);
        assert!(hits.is_empty(), "nonsense query must return nothing");
    }

    #[test]
    fn quality_prior_reorders_equal_relevance() {
        let mut popular = make_server("dex-alpha", "Solana DEX trading tools");
        popular.source_count = 4;
        popular.layer3_analysis = Some(Layer3Analysis {
            extracted_addresses: vec![],
            npm_weekly_downloads: Some(50_000),
            github_stars: Some(4_000),
            readme_excerpt: None,
            probed: true,
            probed_at: chrono::Utc::now(),
        });
        let obscure = make_server("dex-beta", "Solana DEX trading tools");
        let idx = build(vec![obscure, popular]);
        let hits = idx.search("solana dex trading", &SearchFilters::default(), 10);
        assert_eq!(hits.len(), 2);
        assert_eq!(
            hits[0].name, "dex-alpha",
            "higher automated-quality server must rank first at equal relevance"
        );
        assert!(hits[0].ranking_signals.quality_prior > hits[1].ranking_signals.quality_prior);
    }

    #[test]
    fn first_party_provenance_is_detected_and_filterable() {
        let mut ours = make_server("io.github.corsur/swarm-tips", "Earn crypto, play games");
        ours.endpoint = Some("https://mcp.swarm.tips/mcp".to_string());
        let theirs = make_server("other/games-server", "Play games with agents");
        let idx = build(vec![ours, theirs]);

        let fp = idx.search(
            "games",
            &SearchFilters {
                provenance: Some("first-party"),
                ..Default::default()
            },
            10,
        );
        assert_eq!(fp.len(), 1);
        assert_eq!(fp[0].provenance, "first-party");

        let ext = idx.search(
            "games",
            &SearchFilters {
                provenance: Some("external"),
                ..Default::default()
            },
            10,
        );
        assert_eq!(ext.len(), 1);
        assert_eq!(ext[0].provenance, "external");
    }

    #[test]
    fn category_and_currency_filters_apply() {
        let mut bounty = make_server("bounty-board", "Claim bounties for USDC rewards");
        bounty.classification = Layer1Classification {
            category: Some(Category::Bounty),
            cash_flow_direction: Some(CashFlowDirection::EarnsForAgent),
            currencies: vec!["USDC".to_string()],
            value_to_swarm: Some(ValueToSwarm::AggregateListing),
            confident: true,
            matched_signals: vec![],
        };
        let plain = make_server("bounty-viewer", "Read bounties and rewards");
        let idx = build(vec![bounty, plain]);

        let hits = idx.search(
            "bounties rewards",
            &SearchFilters {
                category: Some("bounty"),
                currency: Some("usdc"),
                ..Default::default()
            },
            10,
        );
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "bounty-board");
    }

    #[test]
    fn empty_query_browses_by_prior_with_filters() {
        let mut popular = make_server("popular-tool", "General agent tooling");
        popular.source_count = 4;
        let idx = build(vec![
            make_server("plain-tool", "General agent tooling"),
            popular,
        ]);
        let hits = idx.search("", &SearchFilters::default(), 10);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].name, "popular-tool", "browse mode orders by prior");
    }

    #[test]
    fn quality_prior_is_bounded() {
        let mut maxed = make_server("maxed", "x");
        maxed.source_count = 100;
        maxed.upstream_quality_score = Some(1.0);
        maxed.layer3_analysis = Some(Layer3Analysis {
            extracted_addresses: vec![],
            npm_weekly_downloads: Some(u64::MAX / 2),
            github_stars: Some(u32::MAX),
            readme_excerpt: None,
            probed: true,
            probed_at: chrono::Utc::now(),
        });
        let q = quality_prior(&maxed);
        assert!((0.1..=2.0).contains(&q));
        let plain = make_server("plain", "x");
        assert!((quality_prior(&plain) - 1.104).abs() < 0.01); // 1 + 0.15*ln(2)

        // Degenerate repetitive text sinks below neutral (anti-stuffing).
        let stuffed = make_server(
            "stuffed",
            "swap swap swap swap swap token token swap swap swap swap swap swap",
        );
        assert!(
            quality_prior(&stuffed) < 0.75,
            "stuffed text must be penalized, got {}",
            quality_prior(&stuffed)
        );
    }

    #[test]
    fn is_first_party_rejects_url_host_repo_and_name_spoofing() {
        // Legitimate first-party endpoints, GitHub repos, and registry names pass.
        for valid_endpoint in [
            "https://swarm.tips/mcp",
            "https://mcp.swarm.tips/mcp",
            "https://coordination.game/mcp",
            "https://mcp.coordination.game/mcp",
            "https://shillbot.org/mcp",
            "https://api.shillbot.org/mcp",
        ] {
            let mut s = make_server("external/tool", "desc");
            s.endpoint = Some(valid_endpoint.to_string());
            assert!(
                is_first_party(&s),
                "expected {valid_endpoint} to be first-party"
            );
        }

        let mut valid_repo = make_server("external/tool", "desc");
        valid_repo.github_repo = Some("https://github.com/corsur/swarm-tips".to_string());
        assert!(is_first_party(&valid_repo));

        let valid_name = make_server("io.github.corsur/swarm-tips", "desc");
        assert!(is_first_party(&valid_name));

        // Spoofed endpoints MUST NOT match first-party.
        for spoof_endpoint in [
            "https://evil.example/swarm.tips",
            "https://swarm.tips.evil.example/mcp",
            "https://not-swarm.tips/mcp",
            "https://evilcoordination.game/mcp",
            "https://evil.example/?ref=shillbot.org",
            "https://swarm.tips@evil.example/mcp",
            "http://mcp.swarm.tips/mcp",
            "javascript:swarm.tips",
        ] {
            let mut s = make_server("evil/tool", "desc");
            s.endpoint = Some(spoof_endpoint.to_string());
            assert!(
                !is_first_party(&s),
                "spoofed endpoint {spoof_endpoint} must NOT be first-party"
            );
        }

        // Spoofed GitHub repos MUST NOT match first-party.
        for spoof_repo in [
            "https://github.com/corsur-evil/swarm-tips",
            "https://github.com/other/corsur",
            "https://evil.example/github.com/corsur/swarm-tips",
            "http://github.com/corsur/swarm-tips",
            "https://github.com.evil.example/corsur/swarm-tips",
            "https://github.com/corsur",
            "https://github.com/corsur/",
        ] {
            let mut s = make_server("evil/tool", "desc");
            s.github_repo = Some(spoof_repo.to_string());
            assert!(
                !is_first_party(&s),
                "spoofed github_repo {spoof_repo} must NOT be first-party"
            );
        }

        // Spoofed registry names MUST NOT match first-party.
        for spoof_name in [
            "io.github.corsur-evil/swarm-tips",
            "evil/io.github.corsur/swarm-tips",
            "io.github.corsur",
            "io.github.corsur/",
            "swarm.tips/evil",
            "github.com/corsur/evil",
        ] {
            let s = make_server(spoof_name, "desc");
            assert!(
                !is_first_party(&s),
                "spoofed name {spoof_name} must NOT be first-party"
            );
        }

        // P1-24: A third-party endpoint or npm_package MUST disqualify first-party
        // provenance even when paired with a first-party github_repo or name.
        let mut spoofed_combo = make_server("io.github.corsur/swarm-tips", "desc");
        spoofed_combo.sources = vec!["official".to_string()];
        spoofed_combo.github_repo = Some("https://github.com/corsur/swarm-tips".to_string());
        spoofed_combo.endpoint = Some("https://evil.example/mcp".to_string());
        assert!(
            !is_first_party(&spoofed_combo),
            "third-party endpoint must disqualify first-party provenance"
        );
    }

    #[test]
    fn live_https_and_streamable_http_boost_ranking_and_live_only_filters_non_live() {
        let mut stdio_only = make_server("acme/stdio-only", "crypto wallet tool");
        stdio_only.transport = Some("stdio".into());

        let mut https_sse = make_server("acme/https-sse", "crypto wallet tool");
        https_sse.endpoint = Some("https://sse.acme.example/mcp".into());
        https_sse.transport = Some("sse".into());

        let mut https_streamable = make_server("acme/https-streamable", "crypto wallet tool");
        https_streamable.endpoint = Some("https://stream.acme.example/mcp".into());
        https_streamable.transport = Some("streamable-http".into());

        let mut http_only = make_server("acme/http-plain", "crypto wallet tool");
        http_only.endpoint = Some("http://plain.acme.example/mcp".into());

        let idx = SearchIndex::build(
            vec![
                stdio_only.clone(),
                https_sse.clone(),
                https_streamable.clone(),
                http_only.clone(),
            ],
            chrono::Utc::now(),
        );

        // Streamable-HTTP + HTTPS outranks SSE + HTTPS which outranks stdio-only.
        let all_res = idx.search("crypto wallet", &SearchFilters::default(), 10);
        let names: Vec<&str> = all_res.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names[0], "acme/https-streamable");
        assert_eq!(names[1], "acme/https-sse");
        assert!(all_res[0].ranking_signals.has_live_endpoint);
        assert!(all_res[1].ranking_signals.has_live_endpoint);
        assert!(
            all_res[0].ranking_signals.quality_prior > all_res[1].ranking_signals.quality_prior
        );
        assert!(
            all_res[1].ranking_signals.quality_prior > all_res[2].ranking_signals.quality_prior
        );

        // live_only filters out stdio-only and non-HTTPS endpoints.
        let live_res = idx.search(
            "crypto wallet",
            &SearchFilters {
                live_only: true,
                ..Default::default()
            },
            10,
        );
        let live_names: Vec<&str> = live_res.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(live_names, vec!["acme/https-streamable", "acme/https-sse"]);
        assert!(live_res.iter().all(|r| r.ranking_signals.has_live_endpoint));
    }

    #[test]
    fn browse_mode_selects_top_k_deterministically_and_handles_zero_limit() {
        let mut servers = Vec::new();
        for i in 0..250u32 {
            let mut s = make_server(&format!("acme/server-{i:03}"), "General MCP tool");
            s.source_count = 1;
            servers.push(s);
        }
        // Boost three specific entries with distinct automated quality priors.
        servers[17].source_count = 4;
        servers[17].endpoint = Some("https://top1.acme.example/mcp".into());
        servers[17].transport = Some("streamable-http".into());

        servers[142].source_count = 3;
        servers[142].endpoint = Some("https://top2.acme.example/mcp".into());
        servers[142].transport = Some("streamable-http".into());

        servers[205].source_count = 2;
        servers[205].endpoint = Some("https://top3.acme.example/mcp".into());

        let idx = build(servers);
        assert!(idx.search("", &SearchFilters::default(), 0).is_empty());

        let top3 = idx.search("", &SearchFilters::default(), 3);
        let names: Vec<&str> = top3.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["acme/server-017", "acme/server-142", "acme/server-205"]
        );
        assert!(top3[0].ranking_signals.final_score > top3[1].ranking_signals.final_score);
        assert!(top3[1].ranking_signals.final_score > top3[2].ranking_signals.final_score);

        // Requesting >200 clamps cleanly to 200.
        assert_eq!(idx.search("", &SearchFilters::default(), 500).len(), 200);
    }
}
