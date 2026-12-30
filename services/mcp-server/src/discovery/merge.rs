//! Merge `RawServer` records from multiple upstream sources into deduped
//! `EnrichedServer` records. Dedupe key: canonical name (case-insensitive),
//! falling back to repo URL when name is missing.
//!
//! Four upstream catalogs feed this layer (official registry, wong2 and
//! appcypher awesome-mcp-servers, best-of-mcp-servers); on duplicate keys the
//! earlier source wins, which is why the official registry is passed first.

use crate::discovery::classify::classify_layer1;
use crate::discovery::models::{EnrichedServer, RawServer};
use chrono::Utc;
use std::collections::HashMap;

/// Merge raw servers from any number of sources into deduped + classified
/// enriched records. The order of `sources_in_order` matters for tie-breaks:
/// metadata from earlier sources wins (so put the canonical source first).
pub fn merge_and_classify(sources_in_order: Vec<Vec<RawServer>>) -> Vec<EnrichedServer> {
    let now = Utc::now();
    let mut by_key: HashMap<String, EnrichedServer> = HashMap::new();
    let mut total_input = 0usize;

    for source_batch in sources_in_order {
        for raw in source_batch {
            total_input = total_input.saturating_add(1);
            let key = canonical_key(&raw);
            if key.is_empty() {
                continue;
            }

            by_key
                .entry(key)
                .and_modify(|existing| union_into(existing, &raw, now))
                .or_insert_with(|| build_enriched(&raw, now));
        }
    }

    let merged: Vec<EnrichedServer> = by_key.into_values().collect();
    tracing::info!(
        input_count = total_input,
        merged_count = merged.len(),
        "merge_and_classify complete"
    );
    merged
}

/// Canonical dedupe key. Lowercase the name; fall back to lowercased repo URL.
fn canonical_key(raw: &RawServer) -> String {
    if !raw.name.is_empty() {
        return raw.name.to_lowercase();
    }
    raw.github_repo
        .as_deref()
        .map(str::to_lowercase)
        .unwrap_or_default()
}

/// Return `true` when an optional string field is absent or blank/whitespace.
fn is_missing(value: &Option<String>) -> bool {
    value
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none()
}

/// Count distinct corroborating sources without letting the internal
/// `SOURCE_FIRST_PARTY` seed inflate `source_count` when at least one external
/// upstream source also observed the server. If `SOURCE_FIRST_PARTY` is the
/// sole source (e.g. external registry truncated or degraded), `source_count`
/// stays `1`.
fn effective_source_count(sources: &[String]) -> u32 {
    let external_count = sources
        .iter()
        .filter(|s| s.as_str() != crate::discovery::sources::SOURCE_FIRST_PARTY)
        .count();
    let count = if external_count > 0 {
        external_count
    } else {
        sources.len()
    };
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// Build a fresh EnrichedServer from a RawServer (first time we see it).
/// Runs Layer 1 classification immediately so the record is queryable.
fn build_enriched(raw: &RawServer, now: chrono::DateTime<Utc>) -> EnrichedServer {
    let classification = classify_layer1(raw);
    let sources = vec![raw.source.clone()];
    let source_count = effective_source_count(&sources);
    EnrichedServer {
        name: raw.name.clone(),
        title: raw.title.clone(),
        description: raw.description.clone(),
        endpoint: raw.endpoint.clone(),
        transport: raw.transport.clone(),
        npm_package: raw.npm_package.clone(),
        github_repo: raw.github_repo.clone(),
        sources,
        source_count,
        upstream_quality_score: raw.upstream_quality_score,
        upstream_visitors_estimate: raw.upstream_visitors_estimate,
        classification,
        layer2_classification: None,
        layer3_analysis: None,
        first_seen_at: now,
        last_seen_at: now,
    }
}

/// Add a second observation of an existing server. Union the metadata fields,
/// taking non-empty values from the new observation only when the existing
/// record is missing or blank. Always bumps last_seen_at.
fn union_into(existing: &mut EnrichedServer, raw: &RawServer, now: chrono::DateTime<Utc>) {
    if is_missing(&existing.title) && !is_missing(&raw.title) {
        existing.title = raw.title.clone();
    }
    if is_missing(&existing.description) && !is_missing(&raw.description) {
        existing.description = raw.description.clone();
    }
    if is_missing(&existing.endpoint) && !is_missing(&raw.endpoint) {
        existing.endpoint = raw.endpoint.clone();
    }
    if is_missing(&existing.transport) && !is_missing(&raw.transport) {
        existing.transport = raw.transport.clone();
    }
    if is_missing(&existing.npm_package) && !is_missing(&raw.npm_package) {
        existing.npm_package = raw.npm_package.clone();
    }
    if is_missing(&existing.github_repo) && !is_missing(&raw.github_repo) {
        existing.github_repo = raw.github_repo.clone();
    }
    if existing.upstream_quality_score.is_none() {
        existing.upstream_quality_score = raw.upstream_quality_score;
    }
    if existing.upstream_visitors_estimate.is_none() {
        existing.upstream_visitors_estimate = raw.upstream_visitors_estimate;
    }
    if !existing.sources.contains(&raw.source) {
        existing.sources.push(raw.source.clone());
        existing.source_count = effective_source_count(&existing.sources);
    }
    existing.last_seen_at = now;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(name: &str, source: &str) -> RawServer {
        RawServer {
            name: name.to_string(),
            title: None,
            description: Some("desc".to_string()),
            endpoint: None,
            transport: None,
            npm_package: None,
            github_repo: None,
            source: source.to_string(),
            upstream_quality_score: None,
            upstream_visitors_estimate: None,
        }
    }

    #[test]
    fn merge_dedupes_by_name_case_insensitive() {
        let merged = merge_and_classify(vec![vec![
            raw("io.github.foo/bar", "official"),
            raw("io.github.FOO/BAR", "best_of"),
        ]]);
        assert_eq!(merged.len(), 1, "case variants should dedupe");
        let entry = &merged[0];
        assert_eq!(entry.source_count, 2);
        assert!(entry.sources.contains(&"official".to_string()));
        assert!(entry.sources.contains(&"best_of".to_string()));
    }

    #[test]
    fn merge_unions_metadata_from_multiple_sources() {
        let mut a = raw("io.github.foo/bar", "official");
        a.endpoint = Some("https://a.example/mcp".to_string());

        let mut b = raw("io.github.foo/bar", "best_of");
        b.title = Some("Foo Bar Server".to_string());
        b.upstream_quality_score = Some(7.5);

        let merged = merge_and_classify(vec![vec![a], vec![b]]);
        assert_eq!(merged.len(), 1);
        let entry = &merged[0];
        assert_eq!(entry.endpoint.as_deref(), Some("https://a.example/mcp"));
        assert_eq!(entry.title.as_deref(), Some("Foo Bar Server"));
        assert_eq!(entry.upstream_quality_score, Some(7.5));
        assert_eq!(entry.source_count, 2);
    }

    #[test]
    fn merge_drops_unkeyable_records() {
        let mut bad = raw("", "official");
        bad.github_repo = None;
        let merged = merge_and_classify(vec![vec![bad]]);
        assert!(merged.is_empty());
    }

    #[test]
    fn merge_falls_back_to_repo_url_when_name_missing() {
        let mut a = raw("", "official");
        a.github_repo = Some("https://github.com/foo/bar".to_string());

        let mut b = raw("", "best_of");
        b.github_repo = Some("https://github.com/FOO/BAR".to_string());

        let merged = merge_and_classify(vec![vec![a], vec![b]]);
        assert_eq!(
            merged.len(),
            1,
            "should dedupe by repo URL when name is empty"
        );
    }

    #[test]
    fn merge_runs_classification_layer_1() {
        let mut bounty = raw("io.github.example/bounty-server", "official");
        bounty.description =
            Some("MCP server exposing a bounty marketplace for autonomous agents".to_string());
        let merged = merge_and_classify(vec![vec![bounty]]);
        assert_eq!(merged.len(), 1);
        // Layer 1 should fire on the "bounty" keyword + "agents"
        assert!(
            merged[0].classification.confident,
            "Layer 1 should classify bounty servers confidently"
        );
    }

    #[test]
    fn first_party_seed_never_inflates_source_count_and_backfills_blank_upstream_fields() {
        use crate::discovery::sources::{
            first_party_seed_servers, parse_official_server, SOURCE_AWESOME_WONG2,
            SOURCE_FIRST_PARTY,
        };

        // 1. Solo first-party seed -> source_count == 1.
        let solo = merge_and_classify(vec![first_party_seed_servers()]);
        assert_eq!(solo.len(), 1);
        assert_eq!(solo[0].source_count, 1);
        assert_eq!(solo[0].sources, vec![SOURCE_FIRST_PARTY.to_string()]);

        // 2. Official registry with blank/whitespace fields + first-party seed ->
        //    empty strings normalized to None and backfilled from seed, AND
        //    source_count stays 1 (no synthetic ranking inflation!).
        let official_blank = parse_official_server(&serde_json::json!({
            "server": {
                "name": "io.github.corsur/swarm-tips",
                "title": "   ",
                "description": "",
                "remotes": [{ "type": " ", "url": "" }],
                "repository": { "url": "" },
                "packages": [{ "identifier": "  " }]
            }
        }))
        .expect("official record parses");
        let deduped = merge_and_classify(vec![vec![official_blank], first_party_seed_servers()]);
        assert_eq!(deduped.len(), 1);
        assert_eq!(
            deduped[0].source_count, 1,
            "first-party seed must NOT inflate source_count when official also observed it"
        );
        assert_eq!(
            deduped[0].endpoint.as_deref(),
            Some("https://mcp.swarm.tips/mcp")
        );
        assert_eq!(deduped[0].transport.as_deref(), Some("streamable-http"));
        assert_eq!(
            deduped[0].npm_package.as_deref(),
            Some("@swarm-tips/client")
        );
        assert_eq!(
            deduped[0].github_repo.as_deref(),
            Some("https://github.com/corsur/swarm-tips")
        );
        assert!(deduped[0].title.is_some());
        assert!(deduped[0].description.is_some());

        // 3. Seed first + external awesome list -> still source_count == 1.
        let mut awesome = raw("io.github.corsur/swarm-tips", SOURCE_AWESOME_WONG2);
        awesome.endpoint = Some("".to_string());
        let seed_then_ext =
            merge_and_classify(vec![first_party_seed_servers(), vec![awesome.clone()]]);
        assert_eq!(seed_then_ext.len(), 1);
        assert_eq!(seed_then_ext[0].source_count, 1);

        // 4. Two genuine external sources + seed -> source_count == 2 (not 3).
        let official_clean = raw("io.github.corsur/swarm-tips", "official");
        let two_ext = merge_and_classify(vec![
            vec![official_clean],
            first_party_seed_servers(),
            vec![awesome],
        ]);
        assert_eq!(two_ext.len(), 1);
        assert_eq!(two_ext[0].source_count, 2);
    }
}
