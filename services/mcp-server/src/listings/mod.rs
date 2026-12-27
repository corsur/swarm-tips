pub mod filters;
pub mod models;
pub mod sources;
pub mod spending;

use chrono::{DateTime, Utc};
use firestore::FirestoreDb;
use models::{
    AgentJob, HealthCheck, IngestionConfig, ListingDoc, ListingEventDoc, RawListing,
    SourceHealthDoc, INGESTION_CONFIG, LISTINGS, LISTING_EVENTS, SOURCE_HEALTH,
};
use sources::FetchResult;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::sync::Mutex;

/// Cached listings with a TTL to avoid hammering external APIs on rapid successive calls.
pub struct ListingsCache {
    listings: Vec<AgentJob>,
    fetched_at: chrono::DateTime<Utc>,
}

const CACHE_TTL_SECS: i64 = 300; // 5 minutes
/// Jitter applied to the cache-hit check so refreshes don't happen at exactly
/// a 5-minute boundary across pods. A real user loading a page doesn't fetch
/// on a metronome. Adds/subtracts up to JITTER_SECS seconds randomly, so
/// effective TTL is ~4-6 minutes.
const CACHE_TTL_JITTER_SECS: i64 = 60;

/// Drop listings whose source hasn't successfully responded in this long.
/// `keep_failed_source_listings` (rightly) preserves Firestore docs across
/// transient outages so a single Cloudflare 429 doesn't wipe a source.
/// But "transient" needs a ceiling — stale listings bait agents into
/// claiming work whose external state is unknown. Surfaced 2026-05-11 when
/// Moltlaunch's `/api/gigs` had been returning 500 for 8 days and we were
/// still surfacing their 8-day-old listings. 24h is short enough that
/// agents never see >1-day-old links, long enough to ride out weekend
/// maintenance windows on third-party sources.
const STALENESS_THRESHOLD_SECS: i64 = 24 * 60 * 60;

/// Number of consecutive failures before we back a source off.
const BACKOFF_FAILURE_THRESHOLD: u32 = 3;

/// How long to park a source after it crosses [`BACKOFF_FAILURE_THRESHOLD`].
/// Long enough to meaningfully slow request volume against a 1027-blocked
/// upstream (moltlaunch behind Cloudflare); short enough to recover within a
/// day if the block lifts. Subsequent consecutive failures double up to
/// [`MAX_BACKOFF_WINDOW_SECS`] (24h) to prevent repeated outage log/request noise.
const BACKOFF_WINDOW_SECS: i64 = 60 * 60 * 6; // 6 hours
const MAX_BACKOFF_WINDOW_SECS: i64 = 60 * 60 * 24; // 24 hours

/// Per-source rate-limit bookkeeping. Lives in memory on each pod, so a pod
/// restart resets it — that's acceptable because the outer 5-minute listing
/// cache already dampens post-restart traffic.
#[derive(Default)]
struct SourceBackoff {
    /// Consecutive failure count. Reset to 0 on any success.
    consecutive_failures: HashMap<String, u32>,
    /// Timestamp after which the source is eligible to be fetched again.
    /// If `now < skip_until`, the source is skipped this cycle.
    skip_until: HashMap<String, DateTime<Utc>>,
}

type InflightRefreshRx = tokio::sync::watch::Receiver<Option<Result<Vec<AgentJob>, String>>>;

/// State for the listings subsystem, added to SharedState.
pub struct ListingsState {
    db: Option<FirestoreDb>,
    pub http_client: reqwest::Client,
    shillbot_client: api_transport::Client,
    shillbot_url: String,
    cache: Mutex<Option<ListingsCache>>,
    /// Decoupled singleflight refresh tracker (`F4-9`, `P2-08`): runs at most one
    /// background scrape task per pod so a 5s Code Mode sub-call timeout never
    /// cancels `write_cache()` and concurrent callers share the in-flight refresh.
    inflight_refresh: Mutex<Option<InflightRefreshRx>>,
    backoff: Mutex<SourceBackoff>,
}

impl ListingsState {
    pub fn new(db: FirestoreDb, _rpc_client: reqwest::Client) -> Self {
        Self::build(Some(db))
    }

    #[cfg(test)]
    pub fn new_for_test() -> Self {
        Self::build(None)
    }

    fn build(db: Option<FirestoreDb>) -> Self {
        // Build a dedicated scrape client with browser-like default headers.
        // The caller's rpc_client (generic reqwest with shorter timeouts) is
        // accepted for API compatibility but not used — we want one client
        // tuned for this workload. A bare default client is NOT equivalent: it
        // has none of the stealth headers or the browser fingerprint these
        // sources are matched against, so it gets blocked and the failure looks
        // like "the source went quiet" rather than "our client degraded".
        // unwrap_or_default() hid that entirely, so log it loudly and still
        // enforce bounded timeouts + redirects on any fallback client (`F4-9`).
        let http_client = build_scrape_client().unwrap_or_else(|e| {
            tracing::error!(
                service = "mcp-server",
                error = %e,
                "scrape client builder FAILED — falling back to a bounded minimal client \
                 without stealth headers; fetches may be blocked"
            );
            reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(5))
                .timeout(std::time::Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::limited(3))
                .build()
                .expect("bounded fallback listings reqwest client must build")
        });
        Self {
            db,
            shillbot_client: api_transport::Client::new(
                http_client.clone(),
                std::time::Duration::from_secs(30),
            ),
            shillbot_url: "https://api.shillbot.org".into(),
            http_client,
            cache: Mutex::new(None),
            inflight_refresh: Mutex::new(None),
            backoff: Mutex::new(SourceBackoff::default()),
        }
    }

    pub fn with_shillbot(
        mut self,
        url: String,
        transport: Option<Arc<dyn api_transport::RequestTransport>>,
    ) -> Self {
        self.shillbot_url = url;
        if let Some(transport) = transport {
            self.shillbot_client = self.shillbot_client.with_transport(transport);
        }
        self
    }
}

/// Construct the reqwest client used for *external* listing scrapes. Carries
/// a Chrome-on-Mac User-Agent plus the full bundle of `Sec-Fetch-*`,
/// `Accept`, `Accept-Language`, `Accept-Encoding`, and `DNT` headers a real
/// browser would send. The retired Moltlaunch source no longer invokes a TLS
/// scraper subprocess; active sources use this bounded HTTP client.
fn build_scrape_client() -> reqwest::Result<reqwest::Client> {
    let mut headers = reqwest::header::HeaderMap::new();
    let h = |v: &'static str| reqwest::header::HeaderValue::from_static(v);
    headers.insert(
        reqwest::header::ACCEPT,
        h("text/html,application/xhtml+xml,application/xml;q=0.9,application/json;q=0.9,*/*;q=0.8"),
    );
    headers.insert(reqwest::header::ACCEPT_LANGUAGE, h("en-US,en;q=0.9"));
    headers.insert("DNT", h("1"));
    headers.insert("Sec-Fetch-Dest", h("document"));
    headers.insert("Sec-Fetch-Mode", h("navigate"));
    headers.insert("Sec-Fetch-Site", h("none"));
    headers.insert("Sec-Fetch-User", h("?1"));
    headers.insert("Upgrade-Insecure-Requests", h("1"));
    headers.insert("Sec-Ch-Ua-Mobile", h("?0"));
    headers.insert("Sec-Ch-Ua-Platform", h("\"macOS\""));
    headers.insert(
        "Sec-Ch-Ua",
        h("\"Google Chrome\";v=\"131\", \"Chromium\";v=\"131\", \"Not_A Brand\";v=\"24\""),
    );

    reqwest::Client::builder()
        .user_agent(
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 \
             (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        )
        .default_headers(headers)
        .timeout(std::time::Duration::from_secs(10))
        .connect_timeout(std::time::Duration::from_secs(4))
        .redirect(reqwest::redirect::Policy::limited(3))
        // Don't force HTTP/2 — let reqwest negotiate. Bountycaster / botbounty
        // etc. may only support HTTP/1.1 and would break on prior-knowledge.
        .build()
}

/// A source fetch "succeeded" iff the HTTP transport completed with a 2xx and
/// no decode/connect error. An empty listing array from a 200 response is
/// still a success — the upstream simply had nothing to offer. Only actual
/// HTTP errors (429, 5xx, timeouts, DNS failures) count as failures for the
/// backoff + disappearance logic.
fn is_fetch_success(result: &FetchResult) -> bool {
    let sc = result.health.status_code;
    result.health.error.is_none() && (200..=299).contains(&sc)
}

/// Cache-hit TTL with per-snapshot jitter in [-CACHE_TTL_JITTER_SECS,
/// +CACHE_TTL_JITTER_SECS]. Deterministic on the `fetched_at` timestamp so
/// we don't flap on repeated reads of the same cached blob — the jitter is
/// fixed for the life of that cache entry.
fn jittered_ttl(fetched_at: DateTime<Utc>) -> i64 {
    let seed = fetched_at.timestamp() as i128;
    // Cheap deterministic spread across [-jitter, +jitter].
    let span = CACHE_TTL_JITTER_SECS.saturating_mul(2).saturating_add(1) as i128;
    let spread = seed.rem_euclid(span) as i64;
    CACHE_TTL_SECS
        .saturating_sub(CACHE_TTL_JITTER_SECS)
        .saturating_add(spread)
}

/// Apply one cycle's fetch result to the in-memory backoff state.
/// Extracted from `get_listings` so the state transitions can be tested.
fn apply_backoff_update(bk: &mut SourceBackoff, result: &FetchResult, now: DateTime<Utc>) {
    if result.health.error.as_deref() == Some("skipped_backoff") {
        // Skipped sources don't update state — they just pass through.
        return;
    }
    if is_fetch_success(result) {
        bk.consecutive_failures.remove(&result.source);
        bk.skip_until.remove(&result.source);
        return;
    }
    let new_count = bk
        .consecutive_failures
        .get(&result.source)
        .copied()
        .unwrap_or(0)
        .saturating_add(1);
    bk.consecutive_failures
        .insert(result.source.clone(), new_count);
    if new_count >= BACKOFF_FAILURE_THRESHOLD {
        // Exponential backoff past threshold: 6h on failure #3, 12h on #4, 24h cap on #5+.
        let shift = new_count.saturating_sub(BACKOFF_FAILURE_THRESHOLD).min(3);
        let window_secs = BACKOFF_WINDOW_SECS
            .saturating_mul(1i64 << shift)
            .min(MAX_BACKOFF_WINDOW_SECS);
        let until = now
            .checked_add_signed(chrono::Duration::seconds(window_secs))
            .unwrap_or(now);
        bk.skip_until.insert(result.source.clone(), until);
    }
}

enum CacheSnapshot {
    Fresh(Vec<AgentJob>),
    Stale(Vec<AgentJob>),
    Empty,
}

/// Spawn or join a single decoupled background refresh task (`F4-9`, `P2-08`).
///
/// Running `refresh()` inside a detached `tokio::spawn` task guarantees that a
/// short caller timeout (such as Code Mode's 5s sub-call ceiling) NEVER cancels
/// `write_cache()`, eliminating the cold-cache livelock while bounding pod-wide
/// scrape concurrency to strictly 1 in-flight task.
async fn ensure_singleflight_refresh_task<F, Fut>(
    state: &Arc<ListingsState>,
    refresh: F,
) -> InflightRefreshRx
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<Option<(Vec<AgentJob>, DateTime<Utc>)>, anyhow::Error>>
        + Send
        + 'static,
{
    let mut inflight = state.inflight_refresh.lock().await;
    if let Some(rx) = inflight.as_ref() {
        return rx.clone();
    }
    let (tx, rx) = tokio::sync::watch::channel(None);
    *inflight = Some(rx.clone());
    drop(inflight);

    let bg_state = Arc::clone(state);
    tokio::spawn(async move {
        let outcome = match refresh().await {
            Ok(Some((agent_jobs, fetched_at))) => {
                write_cache(&bg_state, &agent_jobs, fetched_at).await;
                Ok(agent_jobs)
            }
            Ok(None) => Ok(Vec::new()),
            Err(err) => Err(err.to_string()),
        };
        {
            let mut guard = bg_state.inflight_refresh.lock().await;
            *guard = None;
        }
        let _ = tx.send(Some(outcome));
    });

    rx
}

/// Singleflight cache-refresh guard (`F4-9`, `P2-08`):
/// - Fresh cache returns immediately.
/// - Stale cache returns the last cached snapshot immediately while kicking off
///   at most one detached background refresh (`tokio::spawn`).
/// - Cold cache runs/joins one detached `tokio::spawn` refresh so caller
///   cancellation (e.g. 5s Code Mode timeout) never aborts `write_cache()`.
async fn get_listings_singleflight<F, Fut>(
    state: &Arc<ListingsState>,
    refresh: F,
) -> Result<Vec<AgentJob>, anyhow::Error>
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<Option<(Vec<AgentJob>, DateTime<Utc>)>, anyhow::Error>>
        + Send
        + 'static,
{
    match read_cache_snapshot(state).await {
        CacheSnapshot::Fresh(cached) => return Ok(cached),
        CacheSnapshot::Stale(stale) => {
            let _ = ensure_singleflight_refresh_task(state, refresh).await;
            return Ok(stale);
        }
        CacheSnapshot::Empty => {}
    }

    let mut rx = ensure_singleflight_refresh_task(state, refresh).await;
    let waited = rx
        .wait_for(|v| v.is_some())
        .await
        .ok()
        .and_then(|guard| guard.clone());
    match waited {
        Some(Ok(jobs)) => Ok(jobs),
        Some(Err(msg)) => Err(anyhow::anyhow!("{msg}")),
        None => match read_cache_snapshot(state).await {
            CacheSnapshot::Fresh(jobs) | CacheSnapshot::Stale(jobs) => Ok(jobs),
            CacheSnapshot::Empty => Err(anyhow::anyhow!("listings refresh task aborted")),
        },
    }
}

async fn scrape_and_persist_listings(
    state: Arc<ListingsState>,
) -> Result<Option<(Vec<AgentJob>, DateTime<Utc>)>, anyhow::Error> {
    let Some(db) = state.db.as_ref() else {
        return Ok(None);
    };

    let fetch_results = fetch_all_sources(&state).await;
    update_backoff(&state, &fetch_results).await;

    let config = load_ingestion_config(db).await;
    let all_raw = dedupe_raw_listings(&fetch_results);
    tracing::info!(
        total_fetched = all_raw.len(),
        "fetched from external sources"
    );

    let existing = load_existing_listings(db).await;
    let now = Utc::now();
    let (mut result_listings, active_doc_ids) =
        upsert_active_listings(db, &all_raw, &existing, &config, now).await;

    let successful_sources: HashSet<&str> = fetch_results
        .iter()
        .filter(|r| is_fetch_success(r))
        .map(|r| r.source.as_str())
        .collect();

    let stale_cutoff = now
        .checked_sub_signed(chrono::Duration::seconds(STALENESS_THRESHOLD_SECS))
        .unwrap_or(now);

    sweep_disappeared(
        db,
        &existing,
        &active_doc_ids,
        &successful_sources,
        stale_cutoff,
        now,
    )
    .await;
    keep_failed_source_listings(
        &existing,
        &active_doc_ids,
        &successful_sources,
        &mut result_listings,
    );

    for result in &fetch_results {
        if result.health.error.as_deref() == Some("skipped_backoff") {
            continue;
        }
        record_source_health(db, &result.source, &result.health).await;
    }

    let mut dropped_by_source: HashMap<String, usize> = HashMap::new();
    result_listings.retain(|doc| {
        if doc.last_seen_at < stale_cutoff || !is_active_listing_source(&doc.source) {
            let entry = dropped_by_source.entry(doc.source.clone()).or_insert(0);
            *entry = entry.saturating_add(1);
            false
        } else {
            true
        }
    });
    if !dropped_by_source.is_empty() {
        let dropped_total: usize = dropped_by_source
            .values()
            .fold(0usize, |a, b| a.saturating_add(*b));
        if dropped_by_source.contains_key("shillbot") {
            tracing::warn!(
                dropped_total,
                by_source = ?dropped_by_source,
                "dropped stale listings (first-party shillbot affected)"
            );
        } else {
            tracing::info!(
                dropped_total,
                by_source = ?dropped_by_source,
                "dropped stale or retired third-party listings"
            );
        }
    }

    result_listings.sort_by(|a, b| b.posted_at.cmp(&a.posted_at));
    let agent_jobs: Vec<AgentJob> = result_listings.iter().map(AgentJob::from).collect();
    tracing::info!(returned = agent_jobs.len(), "listings ingestion complete");
    Ok(Some((agent_jobs, now)))
}

async fn load_firestore_snapshot_fast(db: &FirestoreDb) -> Vec<AgentJob> {
    let existing = load_existing_listings(db).await;
    if existing.is_empty() {
        return Vec::new();
    }
    let now = Utc::now();
    let stale_cutoff = now
        .checked_sub_signed(chrono::Duration::seconds(STALENESS_THRESHOLD_SECS))
        .unwrap_or(now);
    let mut active: Vec<ListingDoc> = existing
        .into_values()
        .filter(|doc| doc.status == "open" && doc.last_seen_at >= stale_cutoff)
        .collect();
    active.sort_by(|a, b| b.posted_at.cmp(&a.posted_at));
    active.iter().map(AgentJob::from).collect()
}

/// Fetch listings, update Firestore, return filtered results.
/// Called by GET /internal/listings and `list_earning_opportunities`.
pub async fn get_listings(state: &Arc<ListingsState>) -> Result<Vec<AgentJob>, anyhow::Error> {
    match read_cache_snapshot(state).await {
        CacheSnapshot::Fresh(cached) => return Ok(cached),
        CacheSnapshot::Stale(stale) => {
            let bg = Arc::clone(state);
            let _ =
                ensure_singleflight_refresh_task(state, move || scrape_and_persist_listings(bg))
                    .await;
            return Ok(stale);
        }
        CacheSnapshot::Empty => {}
    }

    // Cold pod fast-path (`P2-08`): serve last persisted Firestore snapshot
    // immediately if available while refreshing external sources asynchronously
    // in a decoupled singleflight task.
    if let Some(db) = state.db.as_ref() {
        let snapshot = load_firestore_snapshot_fast(db).await;
        if !snapshot.is_empty() {
            let bg = Arc::clone(state);
            let _ =
                ensure_singleflight_refresh_task(state, move || scrape_and_persist_listings(bg))
                    .await;
            return Ok(snapshot);
        }
    }

    let bg = Arc::clone(state);
    get_listings_singleflight(state, move || scrape_and_persist_listings(bg)).await
}

/// Jittered TTL: sha(cached.fetched_at) mod (2*jitter) gives a
/// deterministic [-J, +J] offset so the *same* cached blob gets the same
/// TTL every call — we want pods to stagger, not flap.
async fn read_cache_snapshot(state: &Arc<ListingsState>) -> CacheSnapshot {
    let cache = state.cache.lock().await;
    let Some(cached) = cache.as_ref() else {
        return CacheSnapshot::Empty;
    };
    let age = Utc::now()
        .signed_duration_since(cached.fetched_at)
        .num_seconds();
    let effective_ttl = jittered_ttl(cached.fetched_at);
    if age < effective_ttl {
        tracing::debug!(
            cache_age_secs = age,
            effective_ttl = effective_ttl,
            "serving listings from cache"
        );
        CacheSnapshot::Fresh(cached.listings.clone())
    } else {
        tracing::debug!(
            cache_age_secs = age,
            effective_ttl = effective_ttl,
            "serving stale listings snapshot while refreshing in background"
        );
        CacheSnapshot::Stale(cached.listings.clone())
    }
}

async fn write_cache(state: &Arc<ListingsState>, agent_jobs: &[AgentJob], now: DateTime<Utc>) {
    let mut cache = state.cache.lock().await;
    *cache = Some(ListingsCache {
        listings: agent_jobs.to_vec(),
        fetched_at: now,
    });
}

#[cfg(test)]
pub(crate) async fn write_cache_for_test(state: &Arc<ListingsState>, agent_jobs: &[AgentJob]) {
    write_cache(state, agent_jobs, Utc::now()).await;
}

/// Active live-bounty upstream sources fetched on refresh (excludes `defillama-ai`,
/// which downloaded up to 64 MiB of non-bounty protocols only to discard 100% of rows).
const ACTIVE_LISTING_SOURCES: &[&str] = &["shillbot", "botbounty", "bountycaster", "0xwork"];

fn is_active_listing_source(source: &str) -> bool {
    ACTIVE_LISTING_SOURCES.contains(&source)
}

/// Fetch all active upstream bounty sources concurrently, skipping ones in backoff.
async fn fetch_all_sources(state: &Arc<ListingsState>) -> Vec<sources::FetchResult> {
    let client = &state.http_client;
    let skipped = {
        let bk = state.backoff.lock().await;
        let now = Utc::now();
        let mut set = HashSet::new();
        for (source, until) in bk.skip_until.iter() {
            if now < *until {
                set.insert(source.clone());
            }
        }
        set
    };
    let (shillbot, botbounty, bountycaster, oxwork) = tokio::join!(
        fetch_if_not_skipped(
            &skipped,
            ACTIVE_LISTING_SOURCES[0],
            sources::fetch_shillbot(&state.shillbot_client, &state.shillbot_url),
        ),
        fetch_if_not_skipped(
            &skipped,
            ACTIVE_LISTING_SOURCES[1],
            sources::fetch_botbounty(client),
        ),
        fetch_if_not_skipped(
            &skipped,
            ACTIVE_LISTING_SOURCES[2],
            sources::fetch_bountycaster(client),
        ),
        fetch_if_not_skipped(
            &skipped,
            ACTIVE_LISTING_SOURCES[3],
            sources::fetch_0xwork(client),
        ),
    );
    vec![shillbot, botbounty, bountycaster, oxwork]
}

async fn update_backoff(state: &Arc<ListingsState>, fetch_results: &[sources::FetchResult]) {
    let mut bk = state.backoff.lock().await;
    let now = Utc::now();
    for result in fetch_results {
        let was_parked = bk.skip_until.contains_key(&result.source);
        apply_backoff_update(&mut bk, result, now);
        let is_parked = bk.skip_until.contains_key(&result.source);
        if !was_parked && is_parked {
            if result.source == "shillbot" {
                tracing::warn!(source = %result.source, "source parked in backoff");
            } else {
                tracing::info!(source = %result.source, "third-party source parked in backoff");
            }
        }
    }
}

fn dedupe_raw_listings(fetch_results: &[sources::FetchResult]) -> Vec<RawListing> {
    let mut seen = HashSet::new();
    let mut all_raw: Vec<RawListing> = Vec::new();
    for result in fetch_results {
        for listing in &result.listings {
            if seen.insert(listing.doc_id()) {
                all_raw.push(listing.clone());
            }
        }
    }
    all_raw
}

/// For each fetched listing, build (or update) its `ListingDoc`, write to
/// Firestore, and return the docs that should appear in the response plus
/// the set of doc IDs we saw this cycle.
async fn upsert_active_listings(
    db: &FirestoreDb,
    all_raw: &[RawListing],
    existing: &HashMap<String, ListingDoc>,
    config: &IngestionConfig,
    now: DateTime<Utc>,
) -> (Vec<ListingDoc>, HashSet<String>) {
    let mut active_doc_ids = HashSet::new();
    let mut result_listings: Vec<ListingDoc> = Vec::new();
    for raw in all_raw {
        let filter_result = filters::apply_filters(raw, config);
        let doc_id = raw.doc_id();
        active_doc_ids.insert(doc_id.clone());
        let doc = build_listing_doc(db, raw, &doc_id, existing, &filter_result, now).await;
        upsert_listing(db, &doc).await;
        if !doc.filtered && doc.status == "open" {
            result_listings.push(doc);
        }
    }
    (result_listings, active_doc_ids)
}

async fn build_listing_doc(
    db: &FirestoreDb,
    raw: &RawListing,
    doc_id: &str,
    existing: &HashMap<String, ListingDoc>,
    filter_result: &filters::FilterResult,
    now: DateTime<Utc>,
) -> ListingDoc {
    if let Some(existing_doc) = existing.get(doc_id) {
        let mut updated = existing_doc.clone();
        updated.last_seen_at = now;
        updated.filtered = filter_result.filtered;
        updated.filter_reason = filter_result.reason.clone();
        updated.title.clone_from(&raw.title);
        updated.description.clone_from(&raw.description);
        updated.reward_amount.clone_from(&raw.reward_amount);
        updated.reward_usd_estimate = raw.reward_usd_estimate;
        // Refresh derived URL fields on every cycle. Without this, a scraper
        // fix to a source's URL pattern (e.g. Moltlaunch /agents/ → /task/)
        // never propagates because the existing Firestore doc pins the stale
        // URL. The other "derived from source" fields (category, tags,
        // reward_*) follow the same logic — they're updated above. Surfaced
        // by the Moltlaunch URL fix on 2026-05-11 where the deployed pod
        // had the new code but every listings response still showed the old
        // /agents/{uuid} URL.
        updated.source_url.clone_from(&raw.source_url);
        updated.category.clone_from(&raw.category);
        updated.tags.clone_from(&raw.tags);
        updated.poster_wallet.clone_from(&raw.poster_wallet);
        updated.platform = raw.platform;
        updated.lean_policy = raw.lean_policy;
        updated.open_competition = raw.open_competition;
        if updated.status == "disappeared" {
            updated.status = "open".to_string();
            updated.disappeared_at = None;
            emit_event(db, doc_id, "reappeared", None, Some("open")).await;
        }
        updated
    } else {
        let doc = ListingDoc {
            source: raw.source.clone(),
            source_id: raw.source_id.clone(),
            source_url: raw.source_url.clone(),
            title: raw.title.clone(),
            description: raw.description.clone(),
            category: raw.category.clone(),
            tags: raw.tags.clone(),
            reward_amount: raw.reward_amount.clone(),
            reward_token: raw.reward_token.clone(),
            reward_chain: raw.reward_chain.clone(),
            reward_usd_estimate: raw.reward_usd_estimate,
            payment_model: raw.payment_model.clone(),
            escrow: raw.escrow,
            posted_at: raw.posted_at,
            deadline: raw.deadline,
            status: "open".to_string(),
            first_seen_at: now,
            last_seen_at: now,
            disappeared_at: None,
            filtered: filter_result.filtered,
            filter_reason: filter_result.reason.clone(),
            poster_wallet: raw.poster_wallet.clone(),
            platform: raw.platform,
            lean_policy: raw.lean_policy,
            open_competition: raw.open_competition,
        };
        emit_event(db, doc_id, "first_seen", None, None).await;
        doc
    }
}

/// Mark listings as `disappeared` when:
/// - the source responded 2xx this cycle and the listing is gone, OR
/// - the source has been retired (not in `ACTIVE_LISTING_SOURCES`, e.g. `moltlaunch`), OR
/// - the listing's `last_seen_at` has aged past `stale_cutoff` (>24h unreachable).
///
/// Sweeping retired and expired third-party docs once in Firestore stops dead
/// sources from remaining `status == "open"` and emitting stale-drop noise on
/// every 5-minute cycle, while transient <24h outages on active sources remain
/// protected by `keep_failed_source_listings`.
async fn sweep_disappeared(
    db: &FirestoreDb,
    existing: &HashMap<String, ListingDoc>,
    active_doc_ids: &HashSet<String>,
    successful_sources: &HashSet<&str>,
    stale_cutoff: DateTime<Utc>,
    now: DateTime<Utc>,
) {
    for (doc_id, existing_doc) in existing {
        if existing_doc.status != "open" {
            continue;
        }
        if active_doc_ids.contains(doc_id) {
            continue;
        }
        let source_succeeded = successful_sources.contains(existing_doc.source.as_str());
        let source_retired = !is_active_listing_source(&existing_doc.source);
        let expired_stale = existing_doc.last_seen_at < stale_cutoff;
        if !source_succeeded && !source_retired && !expired_stale {
            continue;
        }
        let mut disappeared = existing_doc.clone();
        disappeared.status = "disappeared".to_string();
        disappeared.disappeared_at = Some(now);
        upsert_listing(db, &disappeared).await;
        emit_event(db, doc_id, "disappeared", Some("open"), None).await;
    }
}

/// Surface last-known listings from sources that failed this cycle so the
/// frontend keeps showing them instead of going silent on a single 429.
fn keep_failed_source_listings(
    existing: &HashMap<String, ListingDoc>,
    active_doc_ids: &HashSet<String>,
    successful_sources: &HashSet<&str>,
    result_listings: &mut Vec<ListingDoc>,
) {
    for (doc_id, existing_doc) in existing {
        if existing_doc.status != "open" {
            continue;
        }
        if active_doc_ids.contains(doc_id) {
            continue;
        }
        if successful_sources.contains(existing_doc.source.as_str()) {
            continue;
        }
        if !existing_doc.filtered {
            result_listings.push(existing_doc.clone());
        }
    }
}

// -- Firestore helpers --

async fn load_ingestion_config(db: &FirestoreDb) -> IngestionConfig {
    match db
        .fluent()
        .select()
        .by_id_in(INGESTION_CONFIG)
        .obj::<IngestionConfig>()
        .one("default")
        .await
    {
        Ok(Some(config)) => config,
        Ok(None) => {
            tracing::info!("no ingestion_config/default in Firestore, using defaults");
            IngestionConfig::default()
        }
        Err(e) => {
            tracing::warn!(error = %e, "failed to load ingestion config, using defaults");
            IngestionConfig::default()
        }
    }
}

/// Wrap a fetch future so sources currently in backoff get skipped without
/// incurring a network call. Returns a synthetic `FetchResult` the main
/// pipeline can identify via `error == Some("skipped_backoff")`.
async fn fetch_if_not_skipped<F>(skipped: &HashSet<String>, source: &str, fut: F) -> FetchResult
where
    F: std::future::Future<Output = FetchResult>,
{
    if skipped.contains(source) {
        return FetchResult {
            source: source.to_string(),
            listings: vec![],
            health: HealthCheck {
                timestamp: Utc::now(),
                status_code: 0,
                response_ms: 0,
                listing_count: 0,
                error: Some("skipped_backoff".to_string()),
            },
        };
    }
    fut.await
}

async fn load_existing_listings(db: &FirestoreDb) -> HashMap<String, ListingDoc> {
    match db
        .fluent()
        .select()
        .from(LISTINGS)
        .obj::<ListingDoc>()
        .query()
        .await
    {
        Ok(docs) => docs.into_iter().map(|d| (d.doc_id(), d)).collect(),
        Err(e) => {
            tracing::warn!(error = %e, "failed to load existing listings");
            HashMap::new()
        }
    }
}

async fn upsert_listing(db: &FirestoreDb, doc: &ListingDoc) {
    let doc_id = doc.doc_id();
    if let Err(e) = db
        .fluent()
        .update()
        .in_col(LISTINGS)
        .document_id(&doc_id)
        .object(doc)
        .execute::<ListingDoc>()
        .await
    {
        tracing::warn!(doc_id = %doc_id, error = %e, "failed to upsert listing");
    }
}

async fn emit_event(
    db: &FirestoreDb,
    listing_id: &str,
    event_type: &str,
    old_value: Option<&str>,
    new_value: Option<&str>,
) {
    let event = ListingEventDoc {
        listing_id: listing_id.to_string(),
        event_type: event_type.to_string(),
        old_value: old_value.map(String::from),
        new_value: new_value.map(String::from),
        timestamp: Utc::now(),
    };

    let event_id = uuid::Uuid::new_v4().to_string();
    if let Err(e) = db
        .fluent()
        .insert()
        .into(LISTING_EVENTS)
        .document_id(&event_id)
        .object(&event)
        .execute::<ListingEventDoc>()
        .await
    {
        tracing::warn!(
            listing_id = %listing_id,
            event_type = %event_type,
            error = %e,
            "failed to emit listing event"
        );
    }
}

async fn record_source_health(db: &FirestoreDb, source: &str, check: &HealthCheck) {
    let date = Utc::now().format("%Y-%m-%d").to_string();
    let doc_id = format!("{source}:{date}");

    // Try to load existing doc and append, or create new
    let mut health_doc = match db
        .fluent()
        .select()
        .by_id_in(SOURCE_HEALTH)
        .obj::<SourceHealthDoc>()
        .one(&doc_id)
        .await
    {
        Ok(Some(existing)) => existing,
        _ => SourceHealthDoc {
            source: source.to_string(),
            date: date.clone(),
            checks: Vec::new(),
            total_checks: 0,
            successful_checks: 0,
        },
    };

    health_doc.checks.push(check.clone());
    health_doc.total_checks = health_doc.total_checks.saturating_add(1);
    if check.error.is_none() && check.status_code >= 200 && check.status_code < 300 {
        health_doc.successful_checks = health_doc.successful_checks.saturating_add(1);
    }

    if let Err(e) = db
        .fluent()
        .update()
        .in_col(SOURCE_HEALTH)
        .document_id(&doc_id)
        .object(&health_doc)
        .execute::<SourceHealthDoc>()
        .await
    {
        tracing::warn!(source = %source, error = %e, "failed to record source health");
    }
}

/// CORS headers attached to every /internal/listings response.
///
/// The swarm.tips frontend fetches this endpoint directly from the browser
/// after first paint to refresh listings, so the response must be readable
/// from any origin.
pub const LISTINGS_CORS_HEADERS: [(&str, &str); 3] = [
    ("Access-Control-Allow-Origin", "*"),
    ("Access-Control-Allow-Methods", "GET, OPTIONS"),
    ("Access-Control-Max-Age", "3600"),
];

/// Build the CORS preflight response for OPTIONS /internal/listings.
pub fn listings_preflight_response() -> axum::http::Response<axum::body::Body> {
    let mut builder = axum::http::Response::builder();
    for (name, value) in LISTINGS_CORS_HEADERS {
        builder = builder.header(name, value);
    }
    builder.body(axum::body::Body::empty()).unwrap()
}

/// Build the axum handler for GET /internal/listings.
pub fn listings_handler(state: Arc<ListingsState>) -> axum::routing::MethodRouter {
    axum::routing::get(move || {
        let state = state.clone();
        async move {
            match get_listings(&state).await {
                Ok(mut listings) => {
                    for listing in listings.iter_mut() {
                        listing.annotate_first_party_route();
                    }
                    (LISTINGS_CORS_HEADERS, axum::Json(listings)).into_response()
                }
                Err(e) => {
                    tracing::error!(error = %e, "listings ingestion failed");
                    (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        LISTINGS_CORS_HEADERS,
                        axum::Json(serde_json::json!({ "error": e.to_string() })),
                    )
                        .into_response()
                }
            }
        }
    })
    .options(|| async { listings_preflight_response() })
}

use axum::response::IntoResponse;

#[cfg(test)]
mod backoff_tests {
    use super::*;

    fn mk_result(source: &str, status: u16, err: Option<&str>) -> FetchResult {
        FetchResult {
            source: source.to_string(),
            listings: vec![],
            health: HealthCheck {
                timestamp: Utc::now(),
                status_code: status,
                response_ms: 0,
                listing_count: 0,
                error: err.map(String::from),
            },
        }
    }

    #[test]
    fn is_fetch_success_on_200_no_error() {
        assert!(is_fetch_success(&mk_result("s", 200, None)));
    }

    #[test]
    fn is_fetch_success_rejects_5xx_and_429() {
        assert!(!is_fetch_success(&mk_result("s", 429, None)));
        assert!(!is_fetch_success(&mk_result("s", 500, None)));
        assert!(!is_fetch_success(&mk_result("s", 503, None)));
    }

    #[test]
    fn is_fetch_success_rejects_error_even_with_200() {
        assert!(!is_fetch_success(&mk_result(
            "s",
            200,
            Some("decode failed"),
        )));
    }

    #[test]
    fn is_fetch_success_rejects_zero_status() {
        // Our synthetic "skipped_backoff" and transport-error cases set 0.
        assert!(!is_fetch_success(&mk_result(
            "s",
            0,
            Some("skipped_backoff")
        )));
        assert!(!is_fetch_success(&mk_result("s", 0, Some("timeout"))));
    }

    #[test]
    fn success_clears_failure_count_and_skip() {
        let mut bk = SourceBackoff::default();
        bk.consecutive_failures.insert("s".to_string(), 2);
        let now = Utc::now();
        apply_backoff_update(&mut bk, &mk_result("s", 200, None), now);
        assert!(!bk.consecutive_failures.contains_key("s"));
        assert!(!bk.skip_until.contains_key("s"));
    }

    #[test]
    fn two_failures_below_threshold_do_not_park() {
        let mut bk = SourceBackoff::default();
        let now = Utc::now();
        apply_backoff_update(&mut bk, &mk_result("s", 429, None), now);
        apply_backoff_update(&mut bk, &mk_result("s", 429, None), now);
        assert_eq!(bk.consecutive_failures.get("s"), Some(&2));
        assert!(!bk.skip_until.contains_key("s"));
    }

    #[test]
    fn third_failure_parks_for_backoff_window() {
        let mut bk = SourceBackoff::default();
        let now = Utc::now();
        for _ in 0..3 {
            apply_backoff_update(&mut bk, &mk_result("s", 429, None), now);
        }
        assert_eq!(bk.consecutive_failures.get("s"), Some(&3));
        let until = bk.skip_until.get("s").expect("should be parked");
        let delta = until.signed_duration_since(now).num_seconds();
        assert_eq!(delta, BACKOFF_WINDOW_SECS);
    }

    #[test]
    fn success_after_park_clears_park() {
        let mut bk = SourceBackoff::default();
        let now = Utc::now();
        for _ in 0..3 {
            apply_backoff_update(&mut bk, &mk_result("s", 429, None), now);
        }
        assert!(bk.skip_until.contains_key("s"));
        apply_backoff_update(&mut bk, &mk_result("s", 200, None), now);
        assert!(!bk.skip_until.contains_key("s"));
        assert!(!bk.consecutive_failures.contains_key("s"));
    }

    #[test]
    fn skipped_backoff_does_not_update_state() {
        let mut bk = SourceBackoff::default();
        bk.consecutive_failures.insert("s".to_string(), 2);
        let now = Utc::now();
        apply_backoff_update(&mut bk, &mk_result("s", 0, Some("skipped_backoff")), now);
        // failure count unchanged — the skip doesn't count as a failure OR
        // a success.
        assert_eq!(bk.consecutive_failures.get("s"), Some(&2));
    }

    #[test]
    fn jittered_ttl_within_bounds() {
        // For any timestamp, the jittered TTL stays in
        // [TTL - jitter, TTL + jitter].
        let min = CACHE_TTL_SECS - CACHE_TTL_JITTER_SECS;
        let max = CACHE_TTL_SECS + CACHE_TTL_JITTER_SECS;
        for ts in [0_i64, 1, 100, 1_700_000_000, i64::MAX / 2] {
            let dt = DateTime::<Utc>::from_timestamp(ts, 0).unwrap_or(Utc::now());
            let t = jittered_ttl(dt);
            assert!(
                t >= min && t <= max,
                "jittered_ttl({ts}) = {t}, expected in [{min}, {max}]"
            );
        }
    }

    #[test]
    fn jittered_ttl_is_deterministic_for_same_timestamp() {
        let dt = DateTime::<Utc>::from_timestamp(1_700_000_000, 0).unwrap();
        assert_eq!(jittered_ttl(dt), jittered_ttl(dt));
    }

    #[test]
    fn jittered_ttl_spreads_across_timestamps() {
        // Ten neighboring timestamps should not all collapse to the same
        // effective TTL. If they did, the spread function is broken.
        let mut values = std::collections::HashSet::new();
        for i in 0..10 {
            let dt = DateTime::<Utc>::from_timestamp(1_700_000_000 + i, 0).unwrap();
            values.insert(jittered_ttl(dt));
        }
        assert!(
            values.len() > 1,
            "all 10 neighboring timestamps mapped to the same TTL ({values:?})"
        );
    }

    #[test]
    fn backoff_per_source_is_independent() {
        let mut bk = SourceBackoff::default();
        let now = Utc::now();
        for _ in 0..3 {
            apply_backoff_update(&mut bk, &mk_result("a", 429, None), now);
        }
        apply_backoff_update(&mut bk, &mk_result("b", 200, None), now);
        assert!(bk.skip_until.contains_key("a"));
        assert!(!bk.skip_until.contains_key("b"));
    }

    #[test]
    fn repeated_failures_escalate_backoff_up_to_24h_cap_and_retired_source_is_inactive() {
        let mut bk = SourceBackoff::default();
        let now = Utc::now();
        for _ in 0..3 {
            apply_backoff_update(&mut bk, &mk_result("0xwork", 502, None), now);
        }
        assert_eq!(
            bk.skip_until["0xwork"]
                .signed_duration_since(now)
                .num_seconds(),
            BACKOFF_WINDOW_SECS
        );
        apply_backoff_update(&mut bk, &mk_result("0xwork", 502, None), now);
        assert_eq!(
            bk.skip_until["0xwork"]
                .signed_duration_since(now)
                .num_seconds(),
            BACKOFF_WINDOW_SECS * 2
        );
        apply_backoff_update(&mut bk, &mk_result("0xwork", 502, None), now);
        assert_eq!(
            bk.skip_until["0xwork"]
                .signed_duration_since(now)
                .num_seconds(),
            MAX_BACKOFF_WINDOW_SECS
        );
        apply_backoff_update(&mut bk, &mk_result("0xwork", 502, None), now);
        assert_eq!(
            bk.skip_until["0xwork"]
                .signed_duration_since(now)
                .num_seconds(),
            MAX_BACKOFF_WINDOW_SECS
        );
        assert!(!is_active_listing_source("moltlaunch"));
        assert!(is_active_listing_source("shillbot"));
    }
}

#[cfg(test)]
mod cors_tests {
    use super::*;

    #[test]
    fn preflight_response_has_cors_headers() {
        let resp = listings_preflight_response();
        let headers = resp.headers();
        assert_eq!(headers.get("access-control-allow-origin").unwrap(), "*");
        assert_eq!(
            headers.get("access-control-allow-methods").unwrap(),
            "GET, OPTIONS"
        );
        assert_eq!(headers.get("access-control-max-age").unwrap(), "3600");
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
    }

    #[test]
    fn cors_headers_constant_matches_browser_expectations() {
        // The swarm.tips client script (frontend/swarm-tips/src/lib/
        // listings-transform.ts) does a simple GET fetch with no custom
        // headers, so a wildcard Allow-Origin is sufficient. If we ever
        // add credentialed fetches we must echo the Origin instead of "*".
        let map: std::collections::HashMap<_, _> = LISTINGS_CORS_HEADERS.iter().copied().collect();
        assert_eq!(map.get("Access-Control-Allow-Origin"), Some(&"*"));
        assert!(map
            .get("Access-Control-Allow-Methods")
            .unwrap()
            .contains("GET"));
    }

    #[tokio::test]
    async fn listings_handler_annotates_first_party_routes_on_rest_response() {
        let mk_job = |source: &str, id: &str, category: &str, tags: &[&str]| AgentJob {
            id: format!("{source}:{id}"),
            source: source.to_string(),
            source_id: id.to_string(),
            source_url: "https://shillbot.org/tasks".to_string(),
            title: format!("Job {id}"),
            description: "Job description".to_string(),
            category: category.to_string(),
            tags: tags.iter().map(|s| (*s).to_string()).collect(),
            reward_amount: "0.0500".to_string(),
            reward_token: "SOL".to_string(),
            reward_chain: "solana".to_string(),
            reward_usd_estimate: Some(7.5),
            payment_model: "fixed".to_string(),
            escrow: true,
            posted_at: "2026-12-04T00:00:00Z".to_string(),
            deadline: None,
            status: "open".to_string(),
            indexed_at: "2026-12-04T00:00:00Z".to_string(),
            claim_via: None,
            mcp_url: None,
            poster_wallet: None,
            poster_reputation: None,
            platform: None,
            lean_policy: None,
            open_competition: None,
            similar_count: 1,
        };

        let cached_jobs = vec![
            mk_job(
                "shillbot",
                "c1:t10",
                "formal-proof",
                &["solana", "lean-proof", "open-competition"],
            ),
            mk_job(
                "shillbot",
                "c2:t11",
                "onchain-action",
                &["solana", "onchain-action", "open-competition"],
            ),
            mk_job("shillbot", "c3:t5", "content", &["solana", "game-play"]),
            mk_job("bountycaster", "bc1", "formal-proof", &["open-competition"]),
        ];

        let state = Arc::new(ListingsState::new_for_test());
        write_cache(&state, &cached_jobs, Utc::now()).await;

        let app = axum::Router::new().route("/internal/listings", listings_handler(state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let resp = reqwest::Client::new()
            .get(format!("http://{addr}/internal/listings"))
            .send()
            .await
            .expect("GET /internal/listings");
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("*")
        );

        let body: Vec<serde_json::Value> = resp.json().await.expect("valid json array");
        assert_eq!(body.len(), 4);

        let by_id = |source_id: &str| {
            body.iter()
                .find(|v| v["source_id"].as_str() == Some(source_id))
                .expect("listing present")
        };

        let lean = by_id("c1:t10");
        assert_eq!(lean["claim_via"].as_str(), Some("shillbot_submit_work"));
        assert_eq!(lean["mcp_url"].as_str(), Some(models::SHILLBOT_MCP_URL));

        let onchain = by_id("c2:t11");
        assert_eq!(onchain["claim_via"].as_str(), Some("shillbot_submit_work"));
        assert_eq!(onchain["mcp_url"].as_str(), Some(models::SHILLBOT_MCP_URL));

        let gameplay = by_id("c3:t5");
        assert_eq!(gameplay["claim_via"].as_str(), Some("shillbot_claim_task"));
        assert_eq!(gameplay["mcp_url"].as_str(), Some(models::SHILLBOT_MCP_URL));

        let external = by_id("bc1");
        assert!(external.get("claim_via").is_none());
        assert!(external.get("mcp_url").is_none());
    }
}

#[cfg(test)]
mod singleflight_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn sample_job(id: &str) -> AgentJob {
        AgentJob {
            id: format!("shillbot:{id}"),
            source: "shillbot".to_string(),
            source_id: id.to_string(),
            source_url: "https://shillbot.org/tasks".to_string(),
            title: format!("Job {id}"),
            description: "Job description".to_string(),
            category: "content".to_string(),
            tags: vec!["solana".to_string()],
            reward_amount: "0.0500".to_string(),
            reward_token: "SOL".to_string(),
            reward_chain: "solana".to_string(),
            reward_usd_estimate: Some(7.5),
            payment_model: "fixed".to_string(),
            escrow: true,
            posted_at: "2026-12-04T00:00:00Z".to_string(),
            deadline: None,
            status: "open".to_string(),
            indexed_at: "2026-12-04T00:00:00Z".to_string(),
            claim_via: None,
            mcp_url: None,
            poster_wallet: None,
            poster_reputation: None,
            platform: None,
            lean_policy: None,
            open_competition: None,
            similar_count: 1,
        }
    }

    #[tokio::test]
    async fn f4_9_get_listings_singleflight_deduplicates_concurrent_cold_cache_burst() {
        let state = Arc::new(ListingsState::new_for_test());
        let loads = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(tokio::sync::Barrier::new(8));

        let mut handles = Vec::new();
        for _ in 0..8usize {
            let st = Arc::clone(&state);
            let cnt = Arc::clone(&loads);
            let bar = Arc::clone(&barrier);
            handles.push(tokio::spawn(async move {
                bar.wait().await;
                get_listings_singleflight(&st, move || async move {
                    cnt.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    Ok(Some((vec![sample_job("sf-1")], Utc::now())))
                })
                .await
                .expect("singleflight load must succeed")
            }));
        }

        for h in handles {
            let jobs = h.await.expect("task join");
            assert_eq!(jobs.len(), 1);
            assert_eq!(jobs[0].source_id, "sf-1");
        }
        assert_eq!(
            loads.load(Ordering::SeqCst),
            1,
            "8 concurrent cold-cache callers must trigger exactly one upstream refresh"
        );
    }

    #[test]
    fn s09a_p1_06_active_listing_sources_exclude_discarded_defillama_fetch() {
        assert!(!ACTIVE_LISTING_SOURCES.contains(&"defillama-ai"));
        assert_eq!(
            ACTIVE_LISTING_SOURCES,
            &["shillbot", "botbounty", "bountycaster", "0xwork"]
        );
    }

    #[tokio::test]
    async fn p2_08_caller_timeout_does_not_cancel_cold_cache_refresh_and_stale_serves_immediately()
    {
        let state = Arc::new(ListingsState::new_for_test());
        let loads = Arc::new(AtomicUsize::new(0));

        // 1. Cold-cache caller times out after 20ms while decoupled scrape takes 120ms.
        let cnt1 = Arc::clone(&loads);
        let timed_out = tokio::time::timeout(
            std::time::Duration::from_millis(20),
            get_listings_singleflight(&state, move || async move {
                cnt1.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                Ok(Some((vec![sample_job("cold-decoupled-1")], Utc::now())))
            }),
        )
        .await;
        assert!(timed_out.is_err(), "first caller should hit 20ms timeout");

        // Wait for detached refresh task to complete write_cache().
        tokio::time::sleep(std::time::Duration::from_millis(180)).await;

        // 2. Subsequent caller receives instant cache hit without re-scraping (zero livelock!).
        let cnt2 = Arc::clone(&loads);
        let jobs = get_listings_singleflight(&state, move || async move {
            cnt2.fetch_add(1, Ordering::SeqCst);
            Ok(Some((vec![sample_job("should-not-run")], Utc::now())))
        })
        .await
        .expect("warmed cache hit succeeds");
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].source_id, "cold-decoupled-1");
        assert_eq!(loads.load(Ordering::SeqCst), 1);

        // 3. Stale cache serves stale snapshot immediately while refreshing once in background.
        let stale_ts =
            Utc::now() - chrono::Duration::seconds(CACHE_TTL_SECS + CACHE_TTL_JITTER_SECS + 10);
        write_cache(&state, &[sample_job("stale-v1")], stale_ts).await;
        let cnt3 = Arc::clone(&loads);
        let started = std::time::Instant::now();
        let swr = get_listings_singleflight(&state, move || async move {
            cnt3.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            Ok(Some((vec![sample_job("fresh-v2")], Utc::now())))
        })
        .await
        .expect("stale snapshot returns immediately");
        assert_eq!(swr[0].source_id, "stale-v1");
        assert!(started.elapsed() < std::time::Duration::from_millis(50));

        tokio::time::sleep(std::time::Duration::from_millis(140)).await;
        let refreshed = get_listings_singleflight(&state, || async {
            Ok(Some((vec![sample_job("unused")], Utc::now())))
        })
        .await
        .expect("fresh v2 cached");
        assert_eq!(refreshed[0].source_id, "fresh-v2");
        assert_eq!(loads.load(Ordering::SeqCst), 2);
    }
}
