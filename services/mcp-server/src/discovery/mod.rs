//! MCP discovery + mining engine.
//!
//! Pulls every MCP server from upstream registries (no custom crawler — we
//! consume the existing datasets directly), runs Layer 1 pattern matching to
//! classify them by cash-flow direction, and exposes earning-candidate
//! queries via internal HTTP endpoints.
//!
//! Priority order (locked by user): (1) earning opportunities,
//! (2) composable primitives, (3) market intelligence.

pub mod classify;
pub mod deep_analysis;
pub mod llm_classify;
pub mod merge;
pub mod models;
pub mod search;
#[cfg(test)]
mod search_eval;
pub mod snapshot;
pub mod sources;

use crate::discovery::llm_classify::{LlmClassifier, MAX_SERVERS_PER_CYCLE};
use crate::discovery::merge::merge_and_classify;
use crate::discovery::models::{
    DiscoveryMetaDoc, EnrichedServer, MCP_DISCOVERY_META_COLLECTION, MCP_DISCOVERY_META_DOC_ID,
    MCP_SERVERS_COLLECTION,
};
use crate::discovery::sources::{
    first_party_seed_servers, pull_awesome_mcp, pull_best_of_mcp, pull_official_registry,
    SOURCE_AWESOME_APPCYPHER, SOURCE_AWESOME_WONG2, SOURCE_BEST_OF_MCP, SOURCE_FIRST_PARTY,
};
use anyhow::{Context, Result};
use firestore::FirestoreDb;
use std::sync::Arc;
use tokio::sync::Mutex;

/// Google Workflow triggered when a search observes a catalog older than
/// [`AUTO_REFRESH_STALE_HOURS`].
pub const DISCOVERY_REFRESH_WORKFLOW: &str = "mcp-discovery-refresh";
/// Staleness threshold (hours) after which a search call kicks off a
/// background `mcp-discovery-refresh` workflow execution.
pub const AUTO_REFRESH_STALE_HOURS: i64 = 24;
/// Minimum cooldown (seconds) between auto-refresh triggers so concurrent
/// searches while the refresh workflow runs (~30-60s) do not stampede.
pub const AUTO_REFRESH_COOLDOWN_SECS: i64 = 3600;
#[cfg(test)]
const COMBINED_CALLBACK_VERIFIED_HEADER: &str = crate::COMBINED_CALLBACK_VERIFIED_HEADER;

/// Cached enriched index. Refreshed by the daily/on-demand refresh handler;
/// served by the earning-candidates endpoint. In-memory cache is fine —
/// Firestore is the durable store, this is just a request-time accelerator.
pub struct DiscoveryCache {
    pub servers: Vec<EnrichedServer>,
    /// When the catalog was last refreshed from upstream sources.
    pub last_refreshed_at: chrono::DateTime<chrono::Utc>,
}

pub struct DiscoveryDb(Option<FirestoreDb>);

impl DiscoveryDb {
    pub fn get(&self) -> Option<&FirestoreDb> {
        self.0.as_ref()
    }
}

impl std::ops::Deref for DiscoveryDb {
    type Target = FirestoreDb;

    fn deref(&self) -> &Self::Target {
        self.0
            .as_ref()
            .expect("FirestoreDb configured on DiscoveryState")
    }
}

/// Error text emitted when a second `refresh_discovery` call arrives while one
/// is already in flight (mapped to `409 Conflict` by `refresh_handler`).
const REFRESH_IN_PROGRESS_MSG: &str = "discovery refresh already in progress";

/// Discovery state attached to the mcp-server router.
pub struct DiscoveryState {
    pub db: DiscoveryDb,
    pub http: reqwest::Client,
    pub cache: Mutex<Option<DiscoveryCache>>,
    /// BM25 search index over the cached catalog. Rebuilt inside
    /// `refresh_discovery`, invalidated whenever the cache is, and built
    /// lazily on first search (Firestore-backed) after a cold start.
    /// `Arc` so request handlers can search without holding the lock.
    pub search_index: Mutex<Option<Arc<search::SearchIndex>>>,
    /// Singleflight guard serializing cold-start Firestore catalog loads so
    /// concurrent cold-start callers do not simultaneously scan the full
    /// `mcp_servers` collection (~17K docs each).
    pub load_lock: Mutex<()>,
    /// Singleflight guard preventing overlapping `refresh_discovery` runs
    /// (e.g. Cloud Workflows timeout retries) from stacking duplicate memory
    /// allocations and upstream scrapes.
    pub refresh_lock: Mutex<()>,
    /// Layer 2 classifier — populated only if `xai-api-key` is loaded from
    /// GCP Secret Manager at startup. When None, `/internal/mcp/llm-classify`
    /// returns 503 and `refresh_discovery` skips Layer 2.
    pub llm: Option<LlmClassifier>,
    /// GitHub bearer token for raising rate limits on stargazer / README
    /// fetches in `deep_analysis`. Loaded from `github-token` in GCP Secret
    /// Manager. None falls back to unauthenticated calls (60/hour/IP).
    pub github_token: Option<String>,
    /// Optional Google Workflows trigger for stale-while-revalidate background
    /// refresh when a search hits a catalog older than 24 hours.
    pub workflows: Option<Arc<crate::workflows_trigger::WorkflowsTrigger>>,
    /// In-memory cooldown watermark for auto-triggered refresh workflows.
    pub last_refresh_triggered_at: Mutex<Option<chrono::DateTime<chrono::Utc>>>,
    /// Optional private GCS gzipped catalog snapshot store (`DISCOVERY_CATALOG_GCS_BUCKET`).
    /// When configured, cold starts and background passes read one compressed
    /// object from GCS instead of scanning all ~61K `mcp_servers` Firestore docs.
    pub snapshot: Option<Arc<dyn snapshot::CatalogSnapshotStore>>,
}

impl DiscoveryState {
    pub fn new(
        db: FirestoreDb,
        http: reqwest::Client,
        llm: Option<LlmClassifier>,
        github_token: Option<String>,
    ) -> Self {
        let snapshot: Option<Arc<dyn snapshot::CatalogSnapshotStore>> =
            snapshot::CatalogSnapshotConfig::from_env().and_then(|cfg| {
                let bucket = cfg.bucket.clone();
                let object = cfg.object.clone();
                match snapshot::GcsCatalogSnapshotStore::new(cfg) {
                    Ok(store) => {
                        tracing::info!(
                            bucket = %bucket,
                            object = %object,
                            "configured GCS discovery catalog snapshot store"
                        );
                        Some(Arc::new(store) as Arc<dyn snapshot::CatalogSnapshotStore>)
                    }
                    Err(e) => {
                        tracing::warn!(
                            error = %e,
                            "failed to initialize GCS discovery catalog snapshot store; falling back to Firestore"
                        );
                        None
                    }
                }
            });
        Self {
            db: DiscoveryDb(Some(db)),
            http,
            cache: Mutex::new(None),
            search_index: Mutex::new(None),
            load_lock: Mutex::new(()),
            refresh_lock: Mutex::new(()),
            llm,
            github_token,
            workflows: None,
            last_refresh_triggered_at: Mutex::new(None),
            snapshot,
        }
    }

    #[cfg(test)]
    pub fn new_for_test(servers: Vec<EnrichedServer>) -> Self {
        Self {
            db: DiscoveryDb(None),
            http: reqwest::Client::new(),
            cache: Mutex::new(Some(DiscoveryCache {
                servers,
                last_refreshed_at: chrono::Utc::now(),
            })),
            search_index: Mutex::new(None),
            load_lock: Mutex::new(()),
            refresh_lock: Mutex::new(()),
            llm: None,
            github_token: None,
            workflows: None,
            last_refresh_triggered_at: Mutex::new(None),
            snapshot: None,
        }
    }

    #[cfg(test)]
    pub fn new_cold_for_test() -> Self {
        Self {
            db: DiscoveryDb(None),
            http: reqwest::Client::new(),
            cache: Mutex::new(None),
            search_index: Mutex::new(None),
            load_lock: Mutex::new(()),
            refresh_lock: Mutex::new(()),
            llm: None,
            github_token: None,
            workflows: None,
            last_refresh_triggered_at: Mutex::new(None),
            snapshot: None,
        }
    }

    pub fn with_workflows(
        mut self,
        workflows: Option<Arc<crate::workflows_trigger::WorkflowsTrigger>>,
    ) -> Self {
        self.workflows = workflows;
        self
    }

    pub fn with_snapshot_store(
        mut self,
        snapshot: Option<Arc<dyn snapshot::CatalogSnapshotStore>>,
    ) -> Self {
        self.snapshot = snapshot;
        self
    }

    #[cfg(test)]
    pub fn with_snapshot(mut self, store: Arc<dyn snapshot::CatalogSnapshotStore>) -> Self {
        self.snapshot = Some(store);
        self
    }

    #[cfg(test)]
    pub fn with_llm(mut self, llm: LlmClassifier) -> Self {
        self.llm = Some(llm);
        self
    }
}

/// Compute the true catalog refresh timestamp from loaded Firestore docs when
/// `mcp_discovery_meta/state` is absent: uses `max(last_seen_at)` across all
/// docs (falling back to `now` only if the collection is empty) so a Cloud Run
/// cold start never resets a 90-day-old catalog's age to 0 hours.
pub fn fallback_catalog_refreshed_at(
    docs: &[EnrichedServer],
    now: chrono::DateTime<chrono::Utc>,
) -> chrono::DateTime<chrono::Utc> {
    docs.iter().map(|d| d.last_seen_at).max().unwrap_or(now)
}

pub async fn load_discovery_meta(db: &FirestoreDb) -> Option<DiscoveryMetaDoc> {
    db.fluent()
        .select()
        .by_id_in(MCP_DISCOVERY_META_COLLECTION)
        .obj::<DiscoveryMetaDoc>()
        .one(MCP_DISCOVERY_META_DOC_ID)
        .await
        .ok()
        .flatten()
}

pub async fn save_discovery_meta(db: &FirestoreDb, meta: &DiscoveryMetaDoc) {
    if let Err(e) = db
        .fluent()
        .update()
        .in_col(MCP_DISCOVERY_META_COLLECTION)
        .document_id(MCP_DISCOVERY_META_DOC_ID)
        .object(meta)
        .execute::<()>()
        .await
    {
        tracing::warn!(error = %e, "failed to write mcp_discovery_meta/state");
    }
}

async fn resolve_catalog_refreshed_at(
    db: &FirestoreDb,
    docs: &[EnrichedServer],
) -> chrono::DateTime<chrono::Utc> {
    let fallback = fallback_catalog_refreshed_at(docs, chrono::Utc::now());
    match load_discovery_meta(db).await {
        Some(meta) if meta.last_refreshed_at > fallback => meta.last_refreshed_at,
        _ => fallback,
    }
}

pub(crate) async fn save_snapshot_best_effort(
    store: &dyn snapshot::CatalogSnapshotStore,
    servers: &[EnrichedServer],
    refreshed_at: chrono::DateTime<chrono::Utc>,
    context: &'static str,
) {
    match store.save(servers, refreshed_at).await {
        Ok(()) => {
            tracing::info!(
                corpus = servers.len(),
                context,
                "saved discovery catalog snapshot to GCS"
            );
        }
        Err(e) => {
            tracing::warn!(
                error = %e,
                corpus = servers.len(),
                context,
                "failed to save discovery catalog snapshot to GCS"
            );
        }
    }
}

async fn load_catalog_from_firestore_ref(
    db: &FirestoreDb,
) -> Result<(Vec<EnrichedServer>, chrono::DateTime<chrono::Utc>)> {
    let docs = load_from_firestore(db).await?;
    let refreshed_at = if docs.is_empty() {
        chrono::Utc::now()
    } else {
        resolve_catalog_refreshed_at(db, &docs).await
    };
    Ok((docs, refreshed_at))
}

async fn load_catalog_from_firestore(
    db: &DiscoveryDb,
) -> Result<(Vec<EnrichedServer>, chrono::DateTime<chrono::Utc>)> {
    let Some(db_ref) = db.get() else {
        anyhow::bail!("FirestoreDb not configured on DiscoveryState");
    };
    load_catalog_from_firestore_ref(db_ref).await
}

/// Load the full catalog from GCS snapshot when configured, falling back to
/// `firestore_loader` on miss (`Ok(None)` / empty) or read error. Only
/// backfills GCS on an explicit miss (`Ok(None)` / empty) so transient GCS
/// read outages do not hammer writes.
async fn load_catalog_with_fallback<F, Fut>(
    state: &DiscoveryState,
    firestore_loader: F,
) -> Result<(Vec<EnrichedServer>, chrono::DateTime<chrono::Utc>)>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<(Vec<EnrichedServer>, chrono::DateTime<chrono::Utc>)>>,
{
    let Some(store) = state.snapshot.as_ref() else {
        return firestore_loader().await;
    };

    match store.load().await {
        Ok(Some((docs, refreshed_at))) if !docs.is_empty() => {
            tracing::info!(
                corpus = docs.len(),
                "loaded discovery catalog from GCS snapshot"
            );
            Ok((docs, refreshed_at))
        }
        Ok(Some(_)) | Ok(None) => {
            let (docs, refreshed_at) = firestore_loader().await?;
            if !docs.is_empty() {
                save_snapshot_best_effort(
                    store.as_ref(),
                    &docs,
                    refreshed_at,
                    "cold_start_backfill",
                )
                .await;
            }
            Ok((docs, refreshed_at))
        }
        Err(e) => {
            tracing::warn!(
                error = %e,
                "GCS discovery catalog snapshot load failed; falling back to Firestore"
            );
            firestore_loader().await
        }
    }
}

async fn load_catalog(
    state: &DiscoveryState,
) -> Result<(Vec<EnrichedServer>, chrono::DateTime<chrono::Utc>)> {
    load_catalog_with_fallback(state, || load_catalog_from_firestore(&state.db)).await
}

/// Load the existing catalog for background maintenance passes
/// (`refresh_discovery`, `run_layer2_pass`, `run_layer3_pass`) in cheapest-first
/// order:
/// 1. In-memory `state.cache` (if non-empty -> 0 external reads)
/// 2. Private GCS snapshot (`state.snapshot` -> 1 GCS read, 0 Firestore reads)
/// 3. Full Firestore scan (`load_from_firestore`) as fallback
///
/// Returns `(servers, refreshed_at, snapshot_missed)` where `snapshot_missed`
/// is true iff a snapshot store was configured and returned `Ok(None)` / empty.
pub(crate) async fn load_servers_for_pass(
    state: &DiscoveryState,
) -> Result<(Vec<EnrichedServer>, chrono::DateTime<chrono::Utc>, bool)> {
    {
        let cache = state.cache.lock().await;
        if let Some(c) = cache.as_ref() {
            if !c.servers.is_empty() {
                return Ok((c.servers.clone(), c.last_refreshed_at, false));
            }
        }
    }

    let mut snapshot_missed = false;
    if let Some(store) = state.snapshot.as_ref() {
        match store.load().await {
            Ok(Some((docs, refreshed_at))) if !docs.is_empty() => {
                tracing::info!(
                    corpus = docs.len(),
                    "loaded discovery catalog from GCS snapshot"
                );
                return Ok((docs, refreshed_at, false));
            }
            Ok(Some(_)) | Ok(None) => {
                snapshot_missed = true;
            }
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "GCS discovery catalog snapshot load failed; falling back to Firestore"
                );
            }
        }
    }

    match state.db.get() {
        Some(db_ref) => {
            let (docs, refreshed_at) = load_catalog_from_firestore_ref(db_ref).await?;
            Ok((docs, refreshed_at, snapshot_missed))
        }
        None => {
            let refreshed_at = state
                .cache
                .lock()
                .await
                .as_ref()
                .map(|c| c.last_refreshed_at)
                .unwrap_or_else(chrono::Utc::now);
            Ok((Vec::new(), refreshed_at, snapshot_missed))
        }
    }
}

async fn get_or_build_search_index_with<F, Fut>(
    state: &DiscoveryState,
    loader: F,
) -> Option<Arc<search::SearchIndex>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<(Vec<EnrichedServer>, chrono::DateTime<chrono::Utc>)>>,
{
    {
        let idx = state.search_index.lock().await;
        if let Some(existing) = idx.as_ref() {
            return Some(Arc::clone(existing));
        }
    }

    let _load_guard = state.load_lock.lock().await;

    // Re-check inside load_lock so concurrent cold-start waiters reuse the
    // index built by the leading caller instead of scanning Firestore again.
    {
        let idx = state.search_index.lock().await;
        if let Some(existing) = idx.as_ref() {
            return Some(Arc::clone(existing));
        }
    }

    // Absent — build from the catalog cache, falling back to Firestore.
    let (servers, refreshed_at) = {
        let cache = state.cache.lock().await;
        match cache.as_ref() {
            Some(c) => (c.servers.clone(), c.last_refreshed_at),
            None => (Vec::new(), chrono::Utc::now()),
        }
    };
    let (servers, refreshed_at) = if servers.is_empty() {
        match loader().await {
            Ok((docs, refreshed_at)) if !docs.is_empty() => {
                let mut cache = state.cache.lock().await;
                *cache = Some(DiscoveryCache {
                    servers: docs.clone(),
                    last_refreshed_at: refreshed_at,
                });
                (docs, refreshed_at)
            }
            Ok(_) => return None,
            Err(e) => {
                tracing::warn!(error = %e, "failed to load catalog for search index");
                return None;
            }
        }
    } else {
        (servers, refreshed_at)
    };

    let built = Arc::new(search::SearchIndex::build(servers, refreshed_at));
    tracing::info!(
        corpus = built.corpus_size(),
        catalog_refreshed_at = %refreshed_at,
        "built BM25 search index over discovery catalog"
    );
    let mut idx = state.search_index.lock().await;
    *idx = Some(Arc::clone(&built));
    Some(built)
}

/// Get the current search index, building it from the cache (or GCS snapshot /
/// Firestore on a cold start) if absent. Returns None only when the catalog
/// cannot be loaded — the caller should surface "search unavailable" rather
/// than an empty result set.
pub async fn get_or_build_search_index(
    state: &Arc<DiscoveryState>,
) -> Option<Arc<search::SearchIndex>> {
    get_or_build_search_index_with(state, || load_catalog(state)).await
}

/// Pure decision helper for stale-while-revalidate search auto-refresh.
pub fn should_trigger_auto_refresh(
    catalog_age_hours: i64,
    now: chrono::DateTime<chrono::Utc>,
    in_memory_last_triggered: Option<chrono::DateTime<chrono::Utc>>,
    meta: Option<&DiscoveryMetaDoc>,
) -> (bool, bool) {
    if catalog_age_hours < AUTO_REFRESH_STALE_HOURS {
        return (false, false);
    }
    if let Some(last) = in_memory_last_triggered {
        if now.signed_duration_since(last).num_seconds() < AUTO_REFRESH_COOLDOWN_SECS {
            return (false, false);
        }
    }
    if let Some(m) = meta {
        // Another instance already refreshed the catalog within the 24h window:
        // do not trigger a workflow, and signal the caller to invalidate its
        // stale in-memory cache so the next search reloads from Firestore.
        if now.signed_duration_since(m.last_refreshed_at).num_hours() < AUTO_REFRESH_STALE_HOURS {
            return (false, true);
        }
        if let Some(last_trig) = m.last_triggered_at {
            if now.signed_duration_since(last_trig).num_seconds() < AUTO_REFRESH_COOLDOWN_SECS {
                return (false, false);
            }
        }
    }
    (true, false)
}

/// Stale-while-revalidate: if a search just served a catalog older than
/// [`AUTO_REFRESH_STALE_HOURS`], kick off `mcp-discovery-refresh` via Google
/// Workflows at most once per cooldown window. Never blocks on the refresh
/// itself (only starts the workflow execution).
pub async fn maybe_trigger_background_refresh(
    state: &Arc<DiscoveryState>,
    catalog_age_hours: i64,
    current_refreshed_at: chrono::DateTime<chrono::Utc>,
) -> bool {
    if catalog_age_hours < AUTO_REFRESH_STALE_HOURS {
        return false;
    }
    let Some(workflows) = state.workflows.as_ref() else {
        return false;
    };
    let now = chrono::Utc::now();
    {
        let guard = state.last_refresh_triggered_at.lock().await;
        if let Some(last) = *guard {
            if now.signed_duration_since(last).num_seconds() < AUTO_REFRESH_COOLDOWN_SECS {
                return false;
            }
        }
    }

    let meta = load_discovery_meta(&state.db).await;
    let (should_trigger, invalidate_local_cache) =
        should_trigger_auto_refresh(catalog_age_hours, now, None, meta.as_ref());

    if invalidate_local_cache {
        let mut cache = state.cache.lock().await;
        *cache = None;
        drop(cache);
        let mut idx = state.search_index.lock().await;
        *idx = None;
        tracing::info!(
            "invalidated stale in-memory discovery cache after observing fresher Firestore meta"
        );
        return false;
    }

    if !should_trigger {
        let mut guard = state.last_refresh_triggered_at.lock().await;
        *guard = meta.and_then(|m| m.last_triggered_at).or(Some(now));
        return false;
    }

    {
        let mut guard = state.last_refresh_triggered_at.lock().await;
        if let Some(last) = *guard {
            if now.signed_duration_since(last).num_seconds() < AUTO_REFRESH_COOLDOWN_SECS {
                return false;
            }
        }
        *guard = Some(now);
    }

    let new_meta = DiscoveryMetaDoc {
        last_refreshed_at: meta
            .as_ref()
            .map(|m| m.last_refreshed_at)
            .unwrap_or(current_refreshed_at),
        last_triggered_at: Some(now),
        corpus_size: meta.as_ref().map(|m| m.corpus_size).unwrap_or(0),
    };
    save_discovery_meta(&state.db, &new_meta).await;

    match workflows
        .execute(DISCOVERY_REFRESH_WORKFLOW, &serde_json::json!({}))
        .await
    {
        Ok(execution) => {
            tracing::info!(
                event = "discovery_auto_refresh_triggered",
                catalog_age_hours,
                execution = %execution,
                "triggered background mcp-discovery-refresh workflow after stale search"
            );
            true
        }
        Err(e) => {
            tracing::warn!(
                catalog_age_hours,
                error = %e,
                "failed to trigger background mcp-discovery-refresh workflow"
            );
            false
        }
    }
}

/// Refresh the discovery index: pull from all sources, merge + classify,
/// write new/changed docs to Firestore, update cache. All four upstream sources
/// (official registry, the wong2 and appcypher awesome-mcp-servers lists,
/// best-of-mcp) are pulled in parallel.
///
/// Returns the count of merged servers and the count of earning candidates.
pub async fn refresh_discovery(state: &Arc<DiscoveryState>) -> Result<RefreshSummary> {
    let Ok(_refresh_guard) = state.refresh_lock.try_lock() else {
        tracing::warn!("discovery refresh skipped — another refresh is already in progress");
        anyhow::bail!("{REFRESH_IN_PROGRESS_MSG}");
    };
    let started = std::time::Instant::now();

    // Pull from all sources in parallel. Each source is best-effort — partial
    // failures degrade to empty vecs with an `error!` log so the rest of the
    // refresh still completes.
    let all_sources = pull_all_discovery_sources(state).await;
    finish_refresh_discovery(state, all_sources, started).await
}

async fn finish_refresh_discovery(
    state: &DiscoveryState,
    all_sources: Vec<Vec<crate::discovery::models::RawServer>>,
    started: std::time::Instant,
) -> Result<RefreshSummary> {
    // Merge + classify (synchronous, in-memory). This produces records with
    // layer2_classification = layer3_analysis = None — we then patch them
    // back in from existing records below so a fresh refresh doesn't wipe out
    // hours of LLM work.
    let mut merged = merge_and_classify(all_sources);

    // Load the existing index once (cache -> GCS snapshot -> Firestore): used
    // both to preserve Layer 2/3 verdicts and to union in servers the
    // (possibly degraded) source pulls missed.
    let existing_by_slug: std::collections::HashMap<String, EnrichedServer> =
        match load_servers_for_pass(state).await {
            Ok((docs, _, _)) => docs.into_iter().map(|d| (d.slug(), d)).collect(),
            Err(e) => {
                tracing::warn!(error = %e, "could not load existing index for preservation/union");
                std::collections::HashMap::new()
            }
        };

    // Preserve first_seen_at + Layer 2 + Layer 3 across refresh.
    let (preserved_layer2, preserved_layer3) =
        preserve_layer_classifications(&existing_by_slug, &mut merged);

    // Union: sources are best-effort and the official registry paginates
    // flakily — a partial pull must never SHRINK the catalog (observed
    // 2026-07-07: a degraded refresh replaced 1908 docs with 966 and the
    // live search corpus dropped with it). Servers already known but not
    // re-seen this cycle are retained unchanged; their stale
    // `last_seen_at` remains available for future staleness pruning.
    let retained_unseen = union_with_existing(&mut merged, &existing_by_slug);

    let total = merged.len();
    let earning_count = merged.iter().filter(|s| s.is_earning_candidate()).count();

    // Persist only new or materially changed server docs to Firestore.
    let (written, skipped_unchanged, write_errors) = match state.db.get() {
        Some(db) => persist_servers_to_firestore(db, &merged, &existing_by_slug).await,
        None => (0, merged.len(), 0),
    };
    // Release the full pre-refresh snapshot before compressing to GCS and
    // building the BM25 SearchIndex so peak RAM stays minimal during large
    // catalog refreshes.
    drop(existing_by_slug);

    let refreshed_at = chrono::Utc::now();

    // Best-effort persist the final merged catalog to GCS before updating
    // `mcp_discovery_meta/state` so sibling instances invalidating their stale
    // cache immediately observe the new snapshot.
    if !merged.is_empty() {
        if let Some(store) = state.snapshot.as_ref() {
            save_snapshot_best_effort(store.as_ref(), &merged, refreshed_at, "refresh_discovery")
                .await;
        }
    }

    if let Some(db) = state.db.get() {
        save_discovery_meta(
            db,
            &DiscoveryMetaDoc {
                last_refreshed_at: refreshed_at,
                last_triggered_at: Some(refreshed_at),
                corpus_size: total,
            },
        )
        .await;
    }

    // Update in-memory cache + rebuild the search index from the same
    // snapshot so search never serves a different corpus than the cache.
    {
        let rebuilt = Arc::new(search::SearchIndex::build(merged.clone(), refreshed_at));
        let mut cache = state.cache.lock().await;
        *cache = Some(DiscoveryCache {
            servers: merged,
            last_refreshed_at: refreshed_at,
        });
        drop(cache);
        let mut idx = state.search_index.lock().await;
        *idx = Some(rebuilt);
    }

    let elapsed_ms = started.elapsed().as_millis();
    tracing::info!(
        total,
        earning_count,
        preserved_layer2,
        preserved_layer3,
        retained_unseen,
        written,
        skipped_unchanged,
        write_errors,
        elapsed_ms,
        "refresh_discovery complete"
    );

    Ok(RefreshSummary {
        total,
        earning_count,
        firestore_writes: written,
        firestore_skipped_unchanged: skipped_unchanged,
        firestore_write_errors: write_errors,
        elapsed_ms: elapsed_ms as u64,
    })
}

/// Pull every upstream discovery source in parallel and bundle the successes
/// into one outer vec. Each source is best-effort: failures log at `error!`
/// and degrade to "no entries from this source" without aborting the refresh.
async fn pull_all_discovery_sources(
    state: &Arc<DiscoveryState>,
) -> Vec<Vec<crate::discovery::models::RawServer>> {
    let (official, wong2, appcypher, best_of) = tokio::join!(
        pull_official_registry(&state.http),
        pull_awesome_mcp(
            &state.http,
            SOURCE_AWESOME_WONG2,
            "wong2",
            "awesome-mcp-servers"
        ),
        pull_awesome_mcp(
            &state.http,
            SOURCE_AWESOME_APPCYPHER,
            "appcypher",
            "awesome-mcp-servers"
        ),
        pull_best_of_mcp(&state.http),
    );

    let mut all_sources: Vec<Vec<crate::discovery::models::RawServer>> = Vec::new();
    match official {
        Ok(batch) => {
            tracing::info!(
                source = "official",
                count = batch.len(),
                "pulled discovery source"
            );
            all_sources.push(batch);
        }
        Err(e) => {
            tracing::error!(
                source = "official",
                error = %e,
                "discovery source pull failed — continuing without it"
            );
        }
    }

    // Merge canonical first-party seed servers right after the official
    // registry pull: when the official registry already returned them,
    // `merge_and_classify` deduplicates by canonical name and keeps live
    // registry metadata while filling any missing fields; when the registry
    // truncates or degrades, canonical first-party metadata wins over
    // community markdown scrapes and guarantees >= 1 first-party hit.
    let first_party = first_party_seed_servers();
    if !first_party.is_empty() {
        tracing::info!(
            source = SOURCE_FIRST_PARTY,
            count = first_party.len(),
            "loaded canonical first-party seed servers"
        );
        all_sources.push(first_party);
    }

    for (label, result) in [
        (SOURCE_AWESOME_WONG2, wong2),
        (SOURCE_AWESOME_APPCYPHER, appcypher),
        (SOURCE_BEST_OF_MCP, best_of),
    ] {
        match result {
            Ok(batch) => {
                tracing::info!(
                    source = label,
                    count = batch.len(),
                    "pulled discovery source"
                );
                all_sources.push(batch);
            }
            Err(e) => {
                tracing::error!(
                    source = label,
                    error = %e,
                    "discovery source pull failed — continuing without it"
                );
            }
        }
    }
    // Postcondition: at most one batch per source label (4 upstream + 1 first-party seed).
    debug_assert!(
        all_sources.len() <= 5,
        "expected at most one batch per source"
    );
    all_sources
}

/// Union the freshly-merged pull with the previously-known index: any server
/// in `existing_by_slug` that this cycle's sources did NOT re-surface is
/// appended unchanged. A degraded/partial pull therefore never shrinks the
/// catalog; successive partial pulls accumulate toward complete. Returns the
/// count of retained-unseen servers.
fn union_with_existing(
    merged: &mut Vec<EnrichedServer>,
    existing_by_slug: &std::collections::HashMap<String, EnrichedServer>,
) -> usize {
    let seen: std::collections::HashSet<String> = merged.iter().map(|s| s.slug()).collect();
    let mut retained_unseen = 0usize;
    for (slug, doc) in existing_by_slug {
        if !seen.contains(slug) {
            merged.push(doc.clone());
            retained_unseen = retained_unseen.saturating_add(1);
        }
    }
    // Postconditions: union can only grow the merge, by exactly the number
    // of retained servers.
    debug_assert!(merged.len() >= seen.len(), "union must not shrink");
    debug_assert_eq!(
        merged.len(),
        seen.len().saturating_add(retained_unseen),
        "union adds exactly the unseen servers"
    );
    retained_unseen
}

/// Patch newly-merged records with any pre-existing `first_seen_at` and
/// Layer 2 / Layer 3 LLM verdicts (loaded once by the caller) so a fresh
/// refresh doesn't wipe out hours of LLM work or reset `first_seen_at`.
/// Returns `(preserved_layer2, preserved_layer3)`.
fn preserve_layer_classifications(
    existing_by_slug: &std::collections::HashMap<String, EnrichedServer>,
    merged: &mut [EnrichedServer],
) -> (usize, usize) {
    let mut preserved_layer2 = 0usize;
    let mut preserved_layer3 = 0usize;
    for srv in merged.iter_mut() {
        if let Some(existing) = existing_by_slug.get(&srv.slug()) {
            srv.first_seen_at = existing.first_seen_at;
            if srv.layer2_classification.is_none() && existing.layer2_classification.is_some() {
                srv.layer2_classification = existing.layer2_classification.clone();
                preserved_layer2 = preserved_layer2.saturating_add(1);
            }
            if srv.layer3_analysis.is_none() && existing.layer3_analysis.is_some() {
                srv.layer3_analysis = existing.layer3_analysis.clone();
                preserved_layer3 = preserved_layer3.saturating_add(1);
            }
        }
    }
    // Postcondition: every preserved counter is bounded by the merged slice length.
    debug_assert!(
        preserved_layer2 <= merged.len(),
        "preserved_layer2 must not exceed merged size"
    );
    debug_assert!(
        preserved_layer3 <= merged.len(),
        "preserved_layer3 must not exceed merged size"
    );
    (preserved_layer2, preserved_layer3)
}

/// Filter `merged` down to servers that are either new (`!existing_by_slug.contains_key`)
/// or materially changed (`srv.materially_changed_from(existing)`), returning
/// `(to_write, skipped_unchanged)`.
fn filter_changed_servers<'a>(
    merged: &'a [EnrichedServer],
    existing_by_slug: &std::collections::HashMap<String, EnrichedServer>,
) -> (Vec<&'a EnrichedServer>, usize) {
    let mut to_write = Vec::new();
    let mut skipped_unchanged = 0usize;
    for srv in merged {
        let slug = srv.slug();
        match existing_by_slug.get(&slug) {
            Some(existing) if !srv.materially_changed_from(existing) => {
                skipped_unchanged = skipped_unchanged.saturating_add(1);
            }
            _ => to_write.push(srv),
        }
    }
    debug_assert_eq!(
        to_write.len().saturating_add(skipped_unchanged),
        merged.len(),
        "every merged server must be either queued for write or skipped as unchanged"
    );
    (to_write, skipped_unchanged)
}

/// Persist only new or materially changed server docs to Firestore. Returns
/// `(written, skipped_unchanged, errors)` — individual write failures are
/// logged and counted but do not abort the caller (the in-memory cache always
/// updates regardless).
async fn persist_servers_to_firestore(
    db: &FirestoreDb,
    merged: &[EnrichedServer],
    existing_by_slug: &std::collections::HashMap<String, EnrichedServer>,
) -> (usize, usize, usize) {
    let (to_write, skipped_unchanged) = filter_changed_servers(merged, existing_by_slug);
    let mut written = 0usize;
    let mut write_errors = 0usize;
    for srv in to_write {
        let slug = srv.slug();
        match db
            .fluent()
            .update()
            .in_col(MCP_SERVERS_COLLECTION)
            .document_id(&slug)
            .object(srv)
            .execute::<()>()
            .await
        {
            Ok(_) => written = written.saturating_add(1),
            Err(e) => {
                write_errors = write_errors.saturating_add(1);
                tracing::warn!(slug, error = %e, "failed to write mcp_servers doc");
            }
        }
    }
    // Postcondition: written + skipped + errors == merged.len() (every input was accounted for).
    debug_assert_eq!(
        written
            .saturating_add(skipped_unchanged)
            .saturating_add(write_errors),
        merged.len(),
        "every server must be written, skipped as unchanged, or counted as error"
    );
    (written, skipped_unchanged, write_errors)
}

/// Result of a refresh — useful for the admin endpoint that triggers it.
#[derive(Debug, serde::Serialize)]
pub struct RefreshSummary {
    pub total: usize,
    pub earning_count: usize,
    pub firestore_writes: usize,
    pub firestore_skipped_unchanged: usize,
    pub firestore_write_errors: usize,
    pub elapsed_ms: u64,
}

/// Result of a Layer 2 classification cycle.
#[derive(Debug, serde::Serialize)]
pub struct Layer2Summary {
    /// Total servers we considered (Layer 1 unconfident).
    pub considered: usize,
    /// Of those, how many we actually called Grok on this cycle (capped).
    pub classified: usize,
    /// Of the classified, how many came back as earning candidates.
    pub new_earning_candidates: usize,
    /// Of the classified, how many came back as composable primitives.
    pub new_primitives: usize,
    pub firestore_writes: usize,
    pub firestore_write_errors: usize,
    pub grok_call_errors: usize,
    pub elapsed_ms: u64,
}

/// Run a Layer 2 LLM classification pass over `mcp_servers/` documents where
/// Layer 1 was not confident AND no `layer2_classification` exists yet. Caps
/// at `MAX_SERVERS_PER_CYCLE` to bound budget exposure.
///
/// This is intentionally serial — Grok is the bottleneck (~2s/call), and at
/// 200 calls/cycle that's ~7 minutes. The HTTP handler AWAITS this inline
/// (mod.rs:815), so a full pass holds the request open for that long; the
/// per-cycle cap is what keeps the worst case bounded. The older note claiming
/// the caller "should spawn this in the background" never matched the code.
pub async fn run_layer2_pass(state: &Arc<DiscoveryState>) -> Result<Layer2Summary> {
    let started = std::time::Instant::now();

    let llm = state
        .llm
        .as_ref()
        .context("Layer 2 disabled — XAI_API_KEY not set at startup")?;

    let (mut all_servers, refreshed_at, snapshot_missed) = load_servers_for_pass(state).await?;

    let candidate_indices: Vec<usize> = all_servers
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.classification.confident && s.layer2_classification.is_none())
        .take(MAX_SERVERS_PER_CYCLE)
        .map(|(i, _)| i)
        .collect();

    let considered = candidate_indices.len();
    let counts = classify_layer2_candidates_in_place(
        llm,
        state.db.get(),
        &mut all_servers,
        &candidate_indices,
    )
    .await;

    // When new verdicts were applied, persist the refreshed snapshot and
    // update `state.cache` in place (preserving `refreshed_at`) rather than
    // wiping `state.cache` to `None`, so the next search rebuilds BM25 from
    // RAM instead of scanning Firestore.
    if counts.applied > 0 {
        if let Some(store) = state.snapshot.as_ref() {
            save_snapshot_best_effort(
                store.as_ref(),
                &all_servers,
                refreshed_at,
                "run_layer2_pass",
            )
            .await;
        }
        let mut cache = state.cache.lock().await;
        *cache = Some(DiscoveryCache {
            servers: all_servers,
            last_refreshed_at: refreshed_at,
        });
        drop(cache);
        let mut idx = state.search_index.lock().await;
        *idx = None;
    } else if !all_servers.is_empty() {
        if snapshot_missed {
            if let Some(store) = state.snapshot.as_ref() {
                save_snapshot_best_effort(
                    store.as_ref(),
                    &all_servers,
                    refreshed_at,
                    "run_layer2_pass_backfill",
                )
                .await;
            }
        }
        let mut cache = state.cache.lock().await;
        if cache.is_none() {
            *cache = Some(DiscoveryCache {
                servers: all_servers,
                last_refreshed_at: refreshed_at,
            });
        }
    }

    let elapsed_ms = started.elapsed().as_millis();
    tracing::info!(
        considered,
        classified = counts.classified,
        new_earning = counts.new_earning,
        new_primitives = counts.new_primitives,
        writes = counts.writes,
        write_errors = counts.write_errors,
        grok_errors = counts.grok_errors,
        elapsed_ms,
        "run_layer2_pass complete"
    );

    Ok(build_layer2_summary(considered, &counts, elapsed_ms as u64))
}

/// Run the Grok classify call on every candidate, persist results, update
/// `all_servers` in place for persisted verdicts, and accumulate per-pass
/// counters. Serial by design — Grok is the bottleneck.
async fn classify_layer2_candidates_in_place(
    llm: &LlmClassifier,
    db: Option<&FirestoreDb>,
    all_servers: &mut [EnrichedServer],
    candidate_indices: &[usize],
) -> Layer2RunCounts {
    let mut counts = Layer2RunCounts::default();
    for &idx in candidate_indices {
        match llm.classify_server(&all_servers[idx]).await {
            Ok(verdict) => {
                counts.classified = counts.classified.saturating_add(1);
                if let Some(updated) =
                    process_layer2_verdict(db, &all_servers[idx], verdict, &mut counts).await
                {
                    all_servers[idx] = updated;
                }
            }
            Err(e) => {
                counts.grok_errors = counts.grok_errors.saturating_add(1);
                tracing::warn!(server = %all_servers[idx].name, error = %e, "layer2 Grok call failed");
            }
        }
    }
    // Postcondition: total touches never exceed the candidate count.
    debug_assert!(
        counts.classified.saturating_add(counts.grok_errors) <= candidate_indices.len(),
        "classified + grok_errors must not exceed candidates"
    );
    counts
}

/// Format the public Layer2Summary wire object from the threaded counters.
fn build_layer2_summary(
    considered: usize,
    counts: &Layer2RunCounts,
    elapsed_ms: u64,
) -> Layer2Summary {
    debug_assert!(
        counts.classified <= considered,
        "classified must not exceed considered"
    );
    Layer2Summary {
        considered,
        classified: counts.classified,
        new_earning_candidates: counts.new_earning,
        new_primitives: counts.new_primitives,
        firestore_writes: counts.writes,
        firestore_write_errors: counts.write_errors,
        grok_call_errors: counts.grok_errors,
        elapsed_ms,
    }
}

/// Per-pass counters threaded through `run_layer2_pass`. Bundled so each
/// helper can update the relevant counter without expanding the function
/// signature for every new field.
#[derive(Default)]
struct Layer2RunCounts {
    classified: usize,
    applied: usize,
    new_earning: usize,
    new_primitives: usize,
    writes: usize,
    write_errors: usize,
    grok_errors: usize,
}

/// Apply a single Layer 2 verdict: tag the server with the new classification,
/// update the counters for earning/primitive promotions, and persist the
/// updated record to Firestore. Write failures are logged + counted, never
/// propagated. Returns `Some(updated)` when persisted (or in Firestore-less
/// tests) so the caller updates the in-memory catalog and GCS snapshot.
async fn process_layer2_verdict(
    db: Option<&FirestoreDb>,
    server: &EnrichedServer,
    verdict: models::Layer2Classification,
    counts: &mut Layer2RunCounts,
) -> Option<EnrichedServer> {
    // Build the updated record with Layer 2 attached.
    let mut updated = server.clone();
    let became_earning = matches!(
        verdict.cash_flow_direction,
        Some(models::CashFlowDirection::EarnsForAgent)
    ) || matches!(
        verdict.value_to_swarm,
        Some(models::ValueToSwarm::AggregateListing)
    );
    let became_primitive = matches!(
        verdict.value_to_swarm,
        Some(models::ValueToSwarm::Dependency)
    );
    if became_earning && verdict.confidence >= 0.6 {
        counts.new_earning = counts.new_earning.saturating_add(1);
    }
    if became_primitive && verdict.confidence >= 0.6 {
        counts.new_primitives = counts.new_primitives.saturating_add(1);
    }
    updated.layer2_classification = Some(verdict);

    let slug = updated.slug();
    debug_assert!(!slug.is_empty(), "every server must have a non-empty slug");
    let persisted = match db {
        Some(db_ref) => {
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
                    counts.writes = counts.writes.saturating_add(1);
                    true
                }
                Err(e) => {
                    counts.write_errors = counts.write_errors.saturating_add(1);
                    tracing::warn!(slug, error = %e, "layer2 write failed");
                    false
                }
            }
        }
        None => true,
    };
    // Postcondition: every successful classification produces at most one
    // touch of the write counters (write or write_error).
    debug_assert!(
        counts.writes.saturating_add(counts.write_errors) <= counts.classified,
        "writes + write_errors must not exceed classified"
    );
    if persisted {
        counts.applied = counts.applied.saturating_add(1);
        Some(updated)
    } else {
        None
    }
}

async fn get_cached_servers_filtered_with<P, F, Fut>(
    state: &DiscoveryState,
    predicate: P,
    context_label: &'static str,
    loader: F,
) -> Vec<EnrichedServer>
where
    P: Fn(&EnrichedServer) -> bool,
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<(Vec<EnrichedServer>, chrono::DateTime<chrono::Utc>)>>,
{
    {
        let cache = state.cache.lock().await;
        if let Some(c) = cache.as_ref() {
            return c.servers.iter().filter(|s| predicate(s)).cloned().collect();
        }
    }

    let _load_guard = state.load_lock.lock().await;
    {
        let cache = state.cache.lock().await;
        if let Some(c) = cache.as_ref() {
            return c.servers.iter().filter(|s| predicate(s)).cloned().collect();
        }
    }

    match loader().await {
        Ok((servers, refreshed_at)) => {
            let filtered: Vec<EnrichedServer> =
                servers.iter().filter(|s| predicate(s)).cloned().collect();
            let mut cache = state.cache.lock().await;
            *cache = Some(DiscoveryCache {
                servers,
                last_refreshed_at: refreshed_at,
            });
            filtered
        }
        Err(e) => {
            tracing::warn!(error = %e, "failed to load discovery index {context_label}");
            Vec::new()
        }
    }
}

/// Get the current composable-primitives list. Same caching strategy as
/// `get_earning_candidates` — in-memory cache, fall back to GCS snapshot /
/// Firestore under the shared cold-start singleflight guard.
pub async fn get_primitives(state: &Arc<DiscoveryState>) -> Vec<EnrichedServer> {
    get_cached_servers_filtered_with(
        state,
        EnrichedServer::is_primitive,
        "for primitives",
        || load_catalog(state),
    )
    .await
}

/// Get the current earning-candidates list. If the cache is empty, attempts
/// to load from GCS snapshot / Firestore under the shared cold-start
/// singleflight guard. Returns an empty list if both fail (caller can trigger
/// a refresh).
pub async fn get_earning_candidates(state: &Arc<DiscoveryState>) -> Vec<EnrichedServer> {
    get_cached_servers_filtered_with(
        state,
        EnrichedServer::is_earning_candidate,
        "for earning candidates",
        || load_catalog(state),
    )
    .await
}

pub async fn load_from_firestore(db: &FirestoreDb) -> Result<Vec<EnrichedServer>> {
    let docs: Vec<EnrichedServer> = db
        .fluent()
        .select()
        .from(MCP_SERVERS_COLLECTION)
        .obj()
        .query()
        .await
        .context("query mcp_servers from Firestore")?;
    Ok(docs)
}

// -- HTTP handlers for the internal discovery endpoints --

use axum::response::IntoResponse;

fn attach_discovery_read_cors(
    req_headers: &axum::http::HeaderMap,
    resp_headers: &mut axum::http::HeaderMap,
) {
    resp_headers.insert(
        axum::http::header::VARY,
        axum::http::HeaderValue::from_static("Origin"),
    );
    resp_headers.insert(
        axum::http::header::ACCESS_CONTROL_ALLOW_METHODS,
        axum::http::HeaderValue::from_static("GET, OPTIONS"),
    );
    resp_headers.insert(
        axum::http::header::ACCESS_CONTROL_ALLOW_HEADERS,
        axum::http::HeaderValue::from_static("content-type, authorization"),
    );
    if req_headers.contains_key(axum::http::header::ORIGIN) {
        if let Some(allowed) = crate::allowed_browser_origin(req_headers) {
            resp_headers.insert(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN, allowed);
        }
    } else {
        resp_headers.insert(
            axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN,
            axum::http::HeaderValue::from_static("*"),
        );
    }
}

fn discovery_read_preflight(req_headers: axum::http::HeaderMap) -> axum::response::Response {
    let mut resp = axum::http::StatusCode::NO_CONTENT.into_response();
    attach_discovery_read_cors(&req_headers, resp.headers_mut());
    resp
}

/// GET /internal/mcp/earning-candidates → Vec<EnrichedServer>
///
/// Returns servers Layer 1 flagged as earning opportunities. Cache-backed,
/// served from in-memory if fresh, falls back to Firestore on cold start.
pub fn earning_candidates_handler(state: Arc<DiscoveryState>) -> axum::routing::MethodRouter {
    axum::routing::get(move |req_headers: axum::http::HeaderMap| {
        let state = state.clone();
        async move {
            let candidates = get_earning_candidates(&state).await;
            tracing::info!(
                count = candidates.len(),
                "served /internal/mcp/earning-candidates"
            );
            let mut resp = axum::Json(candidates).into_response();
            attach_discovery_read_cors(&req_headers, resp.headers_mut());
            resp
        }
    })
    .options(|req_headers: axum::http::HeaderMap| async move {
        discovery_read_preflight(req_headers)
    })
}

/// GET /internal/mcp/search?query=&category=&currency=&provenance=&limit=
///
/// Plain-HTTP twin of the `search_mcp_servers` MCP tool for the
/// swarm.tips/discover page — same index, same ranking, same response
/// shape (the frontend-and-MCP-share-one-source symmetry the listings
/// surface already follows). CORS `*`: it's a public read.
pub fn search_handler(state: Arc<DiscoveryState>) -> axum::routing::MethodRouter {
    axum::routing::get(
        move |q: axum::extract::Query<std::collections::HashMap<String, String>>| {
            let state = state.clone();
            async move {
                let Some(index) = get_or_build_search_index(&state).await else {
                    return (
                        axum::http::StatusCode::SERVICE_UNAVAILABLE,
                        [("Access-Control-Allow-Origin", "*")],
                        axum::Json(serde_json::json!({ "error": "server catalog is empty" })),
                    )
                        .into_response();
                };
                // Reject unknown parameters instead of silently ignoring them:
                // a caller passing `q=` (the common shorthand) used to get the
                // full quality-ordered browse list back — indistinguishable
                // from a real search result, so the mistake was invisible.
                const ACCEPTED: [&str; 6] = [
                    "query",
                    "category",
                    "currency",
                    "provenance",
                    "limit",
                    "live_only",
                ];
                if let Some(bad) = q.keys().find(|k| !ACCEPTED.contains(&k.as_str())) {
                    return (
                        axum::http::StatusCode::BAD_REQUEST,
                        [("Access-Control-Allow-Origin", "*")],
                        axum::Json(serde_json::json!({
                            "error": format!(
                                "unknown parameter '{bad}' — accepted: query, category, currency, provenance, limit, live_only"
                            ),
                        })),
                    )
                        .into_response();
                }
                let live_only = match q.get("live_only").map(|s| s.trim().to_ascii_lowercase()) {
                    None => false,
                    Some(ref v) if v.is_empty() || v == "false" || v == "0" => false,
                    Some(ref v) if v == "true" || v == "1" => true,
                    Some(bad) => {
                        return (
                            axum::http::StatusCode::BAD_REQUEST,
                            [("Access-Control-Allow-Origin", "*")],
                            axum::Json(serde_json::json!({
                                "error": format!("invalid live_only value '{bad}' — expected true or false"),
                            })),
                        )
                            .into_response();
                    }
                };
                let limit = q
                    .get("limit")
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(50)
                    .min(200);
                let get = |k: &str| q.get(k).map(String::as_str).filter(|s| !s.is_empty());
                let filters = search::SearchFilters {
                    category: get("category"),
                    currency: get("currency"),
                    provenance: get("provenance"),
                    live_only,
                };
                let query = q.get("query").map(String::as_str).unwrap_or("");
                let hits = index.search(query, &filters, limit);
                let catalog_age_hours = chrono::Utc::now()
                    .signed_duration_since(index.catalog_refreshed_at)
                    .num_hours();
                let refresh_triggered = maybe_trigger_background_refresh(
                    &state,
                    catalog_age_hours,
                    index.catalog_refreshed_at,
                )
                .await;
                tracing::info!(
                    count = hits.len(),
                    corpus = index.corpus_size(),
                    catalog_age_hours,
                    refresh_triggered,
                    query,
                    "served /internal/mcp/search"
                );
                (
                    [("Access-Control-Allow-Origin", "*")],
                    axum::Json(serde_json::json!({
                        "results": hits,
                        "returned": hits.len(),
                        "corpus_size": index.corpus_size(),
                        "catalog_age_hours": catalog_age_hours,
                        "refresh_triggered": refresh_triggered,
                    })),
                )
                    .into_response()
            }
        },
    )
}

fn refresh_authorized(headers: &axum::http::HeaderMap, expected_key: Option<&str>) -> bool {
    crate::internal_admin_authorized(headers, expected_key)
}

/// POST /internal/mcp/refresh → trigger a fresh pull + classify cycle.
/// Returns the RefreshSummary as JSON. Gated on either the verified
/// `combined-api` OIDC callback header (`/_internal/mcp/*`) or the shared
/// internal Bearer key.
pub fn refresh_handler(
    state: Arc<DiscoveryState>,
    expected_key: Option<String>,
) -> axum::routing::MethodRouter {
    axum::routing::post(move |headers: axum::http::HeaderMap| {
        let state = state.clone();
        let expected_key = expected_key.clone();
        async move {
            if !refresh_authorized(&headers, expected_key.as_deref()) {
                return (
                    axum::http::StatusCode::UNAUTHORIZED,
                    "{\"error\": \"unauthorized\"}".to_string(),
                )
                    .into_response();
            }
            match refresh_discovery(&state).await {
                Ok(summary) => axum::Json(summary).into_response(),
                Err(e) if e.to_string().contains(REFRESH_IN_PROGRESS_MSG) => {
                    tracing::warn!(error = %e, "rejecting overlapping discovery refresh");
                    (
                        axum::http::StatusCode::CONFLICT,
                        axum::Json(serde_json::json!({
                            "error": "refresh_in_progress",
                            "message": REFRESH_IN_PROGRESS_MSG,
                        })),
                    )
                        .into_response()
                }
                Err(e) => {
                    tracing::error!(error = %e, "discovery refresh failed");
                    (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        axum::Json(serde_json::json!({
                            "error": "refresh_failed",
                            "message": e.to_string(),
                        })),
                    )
                        .into_response()
                }
            }
        }
    })
}

/// GET /internal/mcp/primitives → Vec<EnrichedServer>
///
/// Returns servers tagged as composable primitives (`value_to_swarm =
/// dependency`). Tier-2 priority — these are the building blocks other
/// agents can compose into earning loops.
pub fn primitives_handler(state: Arc<DiscoveryState>) -> axum::routing::MethodRouter {
    axum::routing::get(move |req_headers: axum::http::HeaderMap| {
        let state = state.clone();
        async move {
            let primitives = get_primitives(&state).await;
            tracing::info!(count = primitives.len(), "served /internal/mcp/primitives");
            let mut resp = axum::Json(primitives).into_response();
            attach_discovery_read_cors(&req_headers, resp.headers_mut());
            resp
        }
    })
    .options(|req_headers: axum::http::HeaderMap| async move {
        discovery_read_preflight(req_headers)
    })
}

/// POST /internal/mcp/deep-analyze → run a Layer 3 deep-analysis pass over
/// the top earning candidates. Capped at `deep_analysis::MAX_SERVERS_PER_CYCLE`.
/// Returns a `DeepAnalysisSummary`. This is a relatively expensive call (one
/// HTTP round-trip per npm/GitHub lookup × 50 servers); expect ~60-120s.
pub fn deep_analyze_handler(
    state: Arc<DiscoveryState>,
    expected_key: Option<String>,
) -> axum::routing::MethodRouter {
    axum::routing::post(move |headers: axum::http::HeaderMap| {
        let state = state.clone();
        let expected_key = expected_key.clone();
        async move {
            if !crate::internal_admin_authorized(&headers, expected_key.as_deref()) {
                return (
                    axum::http::StatusCode::UNAUTHORIZED,
                    "{\"error\": \"unauthorized\"}".to_string(),
                )
                    .into_response();
            }
            match deep_analysis::run_layer3_pass(&state).await {
                Ok(summary) => axum::Json(summary).into_response(),
                Err(e) => {
                    tracing::error!(error = %e, "layer3 deep-analysis pass failed");
                    (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        format!("{{\"error\": \"{e}\"}}"),
                    )
                        .into_response()
                }
            }
        }
    })
}

/// POST /internal/mcp/llm-classify → kick off a Layer 2 LLM classification
/// pass over the unconfident remainder. Returns 503 if `XAI_API_KEY` was
/// not set at startup. Awaits the full pass and returns a Layer2Summary.
/// Caller should expect this to take ~5-10 minutes for a full cap-bounded
/// cycle, so prefer triggering via background workflow.
pub fn llm_classify_handler(
    state: Arc<DiscoveryState>,
    expected_key: Option<String>,
) -> axum::routing::MethodRouter {
    axum::routing::post(move |headers: axum::http::HeaderMap| {
        let state = state.clone();
        let expected_key = expected_key.clone();
        async move {
            if !crate::internal_admin_authorized(&headers, expected_key.as_deref()) {
                return (
                    axum::http::StatusCode::UNAUTHORIZED,
                    "{\"error\": \"unauthorized\"}".to_string(),
                )
                    .into_response();
            }
            if state.llm.is_none() {
                return (
                    axum::http::StatusCode::SERVICE_UNAVAILABLE,
                    "{\"error\": \"Layer 2 disabled — XAI_API_KEY not set\"}".to_string(),
                )
                    .into_response();
            }
            match run_layer2_pass(&state).await {
                Ok(summary) => axum::Json(summary).into_response(),
                Err(e) => {
                    tracing::error!(error = %e, "layer2 pass failed");
                    (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        format!("{{\"error\": \"{e}\"}}"),
                    )
                        .into_response()
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::models::Layer1Classification;

    fn srv(name: &str) -> EnrichedServer {
        EnrichedServer {
            name: name.to_string(),
            title: None,
            description: None,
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

    #[test]
    fn union_never_shrinks_catalog_on_partial_pull() {
        // Existing index has 4 servers; the degraded pull re-saw only 1
        // (plus found 1 new). Union must retain the 3 unseen.
        let existing: std::collections::HashMap<String, EnrichedServer> =
            ["a/1", "a/2", "a/3", "a/4"]
                .into_iter()
                .map(|n| {
                    let s = srv(n);
                    (s.slug(), s)
                })
                .collect();
        let mut merged = vec![srv("a/1"), srv("b/new")];
        let retained = union_with_existing(&mut merged, &existing);
        assert_eq!(retained, 3);
        assert_eq!(merged.len(), 5, "2 pulled + 3 retained");
    }

    #[test]
    fn union_is_noop_when_pull_is_complete() {
        let existing: std::collections::HashMap<String, EnrichedServer> = ["a/1", "a/2"]
            .into_iter()
            .map(|n| {
                let s = srv(n);
                (s.slug(), s)
            })
            .collect();
        let mut merged = vec![srv("a/1"), srv("a/2"), srv("a/3")];
        let retained = union_with_existing(&mut merged, &existing);
        assert_eq!(retained, 0);
        assert_eq!(merged.len(), 3);
    }

    #[test]
    fn union_from_empty_existing_is_noop() {
        let existing = std::collections::HashMap::new();
        let mut merged = vec![srv("a/1")];
        assert_eq!(union_with_existing(&mut merged, &existing), 0);
        assert_eq!(merged.len(), 1);
    }

    #[test]
    fn fallback_catalog_refreshed_at_uses_max_last_seen_not_now() {
        let now = chrono::Utc::now();
        let ninety_days_ago = now - chrono::Duration::days(90);
        let hundred_days_ago = now - chrono::Duration::days(100);
        let mut s1 = srv("a/1");
        s1.last_seen_at = hundred_days_ago;
        let mut s2 = srv("a/2");
        s2.last_seen_at = ninety_days_ago;

        let computed = fallback_catalog_refreshed_at(&[s1, s2], now);
        assert_eq!(computed, ninety_days_ago);
        assert_eq!(fallback_catalog_refreshed_at(&[], now), now);
    }

    #[test]
    fn filter_changed_servers_skips_identical_and_writes_modified_or_new() {
        let now = chrono::Utc::now();
        let old = now - chrono::Duration::days(10);
        let mut existing_a = srv("a/1");
        existing_a.first_seen_at = old;
        existing_a.last_seen_at = old;
        let mut existing_b = srv("a/2");
        existing_b.description = Some("old description".to_string());

        let existing: std::collections::HashMap<String, EnrichedServer> = [existing_a, existing_b]
            .into_iter()
            .map(|s| (s.slug(), s))
            .collect();

        // a/1 has a new last_seen_at but identical material fields -> skipped.
        let mut merged_a = srv("a/1");
        merged_a.last_seen_at = now;
        // a/2 has a new description -> written.
        let mut merged_b = srv("a/2");
        merged_b.description = Some("new description".to_string());
        // a/3 is brand new -> written.
        let merged_c = srv("a/3");

        let merged = vec![merged_a, merged_b, merged_c];
        let (to_write, skipped) = filter_changed_servers(&merged, &existing);
        assert_eq!(skipped, 1);
        assert_eq!(to_write.len(), 2);
        assert_eq!(to_write[0].name, "a/2");
        assert_eq!(to_write[1].name, "a/3");
    }

    #[test]
    fn should_trigger_auto_refresh_respects_staleness_cooldown_and_fresher_meta() {
        let now = chrono::Utc::now();
        // Fresh catalog (< 24h) -> no trigger, no cache invalidation.
        assert_eq!(
            should_trigger_auto_refresh(12, now, None, None),
            (false, false)
        );

        // Stale catalog (>= 24h), no prior trigger -> trigger!
        assert_eq!(
            should_trigger_auto_refresh(48, now, None, None),
            (true, false)
        );

        // Stale catalog, but in-memory cooldown (< 1h ago) active -> skip.
        let ten_min_ago = now - chrono::Duration::minutes(10);
        assert_eq!(
            should_trigger_auto_refresh(48, now, Some(ten_min_ago), None),
            (false, false)
        );

        // Stale local index, but Firestore meta says another instance refreshed 2h ago ->
        // do not trigger, and invalidate local cache!
        let meta_fresh = DiscoveryMetaDoc {
            last_refreshed_at: now - chrono::Duration::hours(2),
            last_triggered_at: Some(now - chrono::Duration::hours(2)),
            corpus_size: 17188,
        };
        assert_eq!(
            should_trigger_auto_refresh(48, now, None, Some(&meta_fresh)),
            (false, true)
        );

        // Stale local index, and Firestore meta says another instance triggered 15m ago -> skip.
        let meta_triggered = DiscoveryMetaDoc {
            last_refreshed_at: now - chrono::Duration::hours(48),
            last_triggered_at: Some(now - chrono::Duration::minutes(15)),
            corpus_size: 17188,
        };
        assert_eq!(
            should_trigger_auto_refresh(48, now, None, Some(&meta_triggered)),
            (false, false)
        );
    }

    #[tokio::test]
    async fn refresh_authorized_accepts_verified_callback_header_or_bearer_key() {
        let mut h = axum::http::HeaderMap::new();
        assert!(!refresh_authorized(&h, Some("secret-key")));

        h.insert(
            COMBINED_CALLBACK_VERIFIED_HEADER,
            axum::http::HeaderValue::from_static("1"),
        );
        // External HTTP callers (no in-process CallerContext) cannot spoof the header.
        assert!(!refresh_authorized(&h, None));

        // Trusted in-process combined-api caller context authorizes the verified callback.
        let caller = api_transport::Caller {
            peer: "127.0.0.1:4321".parse().unwrap(),
            user_agent: None,
        };
        let accepted =
            api_transport::with_caller(caller, async { refresh_authorized(&h, None) }).await;
        assert!(accepted);

        let mut h2 = axum::http::HeaderMap::new();
        h2.insert(
            axum::http::header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("Bearer secret-key"),
        );
        assert!(refresh_authorized(&h2, Some("secret-key")));
        assert!(!refresh_authorized(&h2, Some("wrong-key")));
    }

    #[tokio::test]
    async fn earning_candidates_and_primitives_serve_cors_and_options_preflight() {
        let state = Arc::new(DiscoveryState::new_for_test(vec![srv("a/1")]));
        let app = axum::Router::new()
            .route(
                "/internal/mcp/earning-candidates",
                earning_candidates_handler(state.clone()),
            )
            .route("/internal/mcp/primitives", primitives_handler(state));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://{addr}");
        let client = reqwest::Client::new();

        for route in [
            "/internal/mcp/earning-candidates",
            "/internal/mcp/primitives",
        ] {
            let opt_resp = client
                .request(reqwest::Method::OPTIONS, format!("{base}{route}"))
                .header("Origin", "https://swarm.tips")
                .send()
                .await
                .unwrap();
            assert_eq!(opt_resp.status(), reqwest::StatusCode::NO_CONTENT);
            assert_eq!(
                opt_resp
                    .headers()
                    .get("access-control-allow-origin")
                    .and_then(|v| v.to_str().ok()),
                Some("https://swarm.tips")
            );
            assert_eq!(
                opt_resp
                    .headers()
                    .get("access-control-allow-methods")
                    .and_then(|v| v.to_str().ok()),
                Some("GET, OPTIONS")
            );

            let get_resp = client
                .get(format!("{base}{route}"))
                .header("Origin", "https://swarm.tips")
                .send()
                .await
                .unwrap();
            assert_eq!(get_resp.status(), reqwest::StatusCode::OK);
            assert_eq!(
                get_resp
                    .headers()
                    .get("access-control-allow-origin")
                    .and_then(|v| v.to_str().ok()),
                Some("https://swarm.tips")
            );

            let bad_resp = client
                .get(format!("{base}{route}"))
                .header("Origin", "https://evil.example")
                .send()
                .await
                .unwrap();
            assert!(
                bad_resp
                    .headers()
                    .get("access-control-allow-origin")
                    .is_none(),
                "untrusted origin must not receive Access-Control-Allow-Origin on {route}"
            );
        }
    }

    #[tokio::test]
    async fn deep_analyze_and_llm_classify_handlers_accept_verified_callback_and_reject_unauthenticated(
    ) {
        let state = Arc::new(DiscoveryState::new_for_test(Vec::new()));
        let app = axum::Router::new()
            .route(
                "/internal/mcp/deep-analyze",
                deep_analyze_handler(state.clone(), Some("internal-secret".into())),
            )
            .route(
                "/internal/mcp/llm-classify",
                llm_classify_handler(state, Some("internal-secret".into())),
            )
            .layer(axum::middleware::from_fn(
                |req: axum::extract::Request, next: axum::middleware::Next| async move {
                    if req.headers().contains_key("x-test-in-process") {
                        let caller = api_transport::Caller {
                            peer: "127.0.0.1:4321".parse().unwrap(),
                            user_agent: None,
                        };
                        api_transport::with_caller(caller, next.run(req)).await
                    } else {
                        next.run(req).await
                    }
                },
            ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://{addr}");
        let client = reqwest::Client::new();

        for route in ["/internal/mcp/deep-analyze", "/internal/mcp/llm-classify"] {
            // 1. Unauthenticated -> 401.
            let unauth_resp = client.post(format!("{base}{route}")).send().await.unwrap();
            assert_eq!(unauth_resp.status(), reqwest::StatusCode::UNAUTHORIZED);

            // 2. External spoofed x-combined-callback-verified: 1 (no CallerContext) -> 401.
            let spoofed_resp = client
                .post(format!("{base}{route}"))
                .header(COMBINED_CALLBACK_VERIFIED_HEADER, "1")
                .send()
                .await
                .unwrap();
            assert_eq!(spoofed_resp.status(), reqwest::StatusCode::UNAUTHORIZED);

            // 3. Trusted in-process combined-api callback (`with_caller` + `x-combined-callback-verified: 1`)
            //    passes the 401 gate (200 on deep-analyze, 503 XAI_API_KEY unset on llm-classify).
            let verified_resp = client
                .post(format!("{base}{route}"))
                .header("x-test-in-process", "1")
                .header(COMBINED_CALLBACK_VERIFIED_HEADER, "1")
                .send()
                .await
                .unwrap();
            assert_ne!(
                verified_resp.status(),
                reqwest::StatusCode::UNAUTHORIZED,
                "verified in-process callback must pass auth on {route}"
            );
        }
    }

    #[tokio::test]
    async fn search_handler_serializes_unknown_parameter_errors_as_valid_json() {
        let mut srv = EnrichedServer {
            name: "demo-server".to_string(),
            title: Some("Demo".to_string()),
            description: Some("Demo MCP server".to_string()),
            endpoint: Some("https://example.com/mcp".to_string()),
            transport: Some("streamable-http".to_string()),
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
        };
        srv.title = Some("Demo".to_string());
        let state = Arc::new(DiscoveryState::new_for_test(vec![srv]));
        let app = axum::Router::new().route("/internal/mcp/search", search_handler(state));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let resp = reqwest::Client::new()
            .get(format!(
                "http://{addr}/internal/mcp/search?bad%22%5Ckey%22=1"
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);
        assert_eq!(
            resp.headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/json")
        );
        let body: serde_json::Value = resp.json().await.expect("error body must be valid JSON");
        let err_msg = body["error"].as_str().expect("error string present");
        assert!(err_msg.contains("bad\"\\key\""));
    }

    #[tokio::test]
    async fn cold_start_search_index_singleflight_coalesces_concurrent_loads() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::sync::{Barrier, Notify};

        let state = Arc::new(DiscoveryState::new_cold_for_test());
        let load_calls = Arc::new(AtomicUsize::new(0));
        let loader_started = Arc::new(Notify::new());
        let release_loader = Arc::new(Notify::new());
        let callers = 8usize;
        let start_barrier = Arc::new(Barrier::new(callers));
        let refreshed_at = chrono::Utc::now();

        let mut handles = Vec::with_capacity(callers);
        for _ in 0..callers {
            let state = Arc::clone(&state);
            let load_calls = Arc::clone(&load_calls);
            let loader_started = Arc::clone(&loader_started);
            let release_loader = Arc::clone(&release_loader);
            let start_barrier = Arc::clone(&start_barrier);
            handles.push(tokio::spawn(async move {
                start_barrier.wait().await;
                get_or_build_search_index_with(&state, || async move {
                    load_calls.fetch_add(1, Ordering::SeqCst);
                    loader_started.notify_one();
                    release_loader.notified().await;
                    Ok((vec![srv("a/1"), srv("b/2")], refreshed_at))
                })
                .await
            }));
        }

        // Wait until the single winning cold-start caller enters the loader,
        // let sibling tasks queue on `load_lock`, verify only 1 load is in
        // flight, then release it.
        loader_started.notified().await;
        tokio::task::yield_now().await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        assert_eq!(
            load_calls.load(Ordering::SeqCst),
            1,
            "only one cold-start caller may enter the Firestore loader while in flight"
        );
        release_loader.notify_one();

        let mut indices = Vec::with_capacity(callers);
        for handle in handles {
            let idx = handle
                .await
                .expect("task must not panic")
                .expect("index must be built");
            assert_eq!(idx.corpus_size(), 2);
            indices.push(idx);
        }

        assert_eq!(
            load_calls.load(Ordering::SeqCst),
            1,
            "concurrent cold-start callers must trigger exactly one catalog load"
        );
        let first = &indices[0];
        for idx in &indices[1..] {
            assert!(
                Arc::ptr_eq(first, idx),
                "all coalesced callers must share the exact same built SearchIndex Arc"
            );
        }

        // Warm fast path must return the cached index without invoking the loader.
        let warm = get_or_build_search_index_with(&state, || async {
            load_calls.fetch_add(1, Ordering::SeqCst);
            Ok((Vec::new(), refreshed_at))
        })
        .await
        .expect("warm search index");
        assert!(Arc::ptr_eq(first, &warm));
        assert_eq!(load_calls.load(Ordering::SeqCst), 1);

        // Cache-backed read endpoints must also see the populated cache with zero extra loads.
        let cached_all = get_cached_servers_filtered_with(
            &state,
            |_| true,
            "test",
            || async {
                load_calls.fetch_add(1, Ordering::SeqCst);
                Ok((Vec::new(), refreshed_at))
            },
        )
        .await;
        assert_eq!(cached_all.len(), 2);
        assert_eq!(load_calls.load(Ordering::SeqCst), 1);

        // A transient cold-start loader error must release load_lock so a later call retries.
        let err_state = Arc::new(DiscoveryState::new_cold_for_test());
        let failed = get_or_build_search_index_with(&err_state, || async {
            Err(anyhow::anyhow!("transient firestore outage"))
        })
        .await;
        assert!(failed.is_none());
        let recovered = get_or_build_search_index_with(&err_state, || async {
            Ok((vec![srv("c/3")], refreshed_at))
        })
        .await
        .expect("subsequent call after transient failure must retry and succeed");
        assert_eq!(recovered.corpus_size(), 1);
    }

    #[tokio::test]
    async fn cold_start_cached_servers_singleflight_coalesces_concurrent_loads() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::sync::{Barrier, Notify};

        let state = Arc::new(DiscoveryState::new_cold_for_test());
        let load_calls = Arc::new(AtomicUsize::new(0));
        let loader_started = Arc::new(Notify::new());
        let release_loader = Arc::new(Notify::new());
        let callers = 6usize;
        let start_barrier = Arc::new(Barrier::new(callers));
        let refreshed_at = chrono::Utc::now();

        let mut handles = Vec::with_capacity(callers);
        for _ in 0..callers {
            let state = Arc::clone(&state);
            let load_calls = Arc::clone(&load_calls);
            let loader_started = Arc::clone(&loader_started);
            let release_loader = Arc::clone(&release_loader);
            let start_barrier = Arc::clone(&start_barrier);
            handles.push(tokio::spawn(async move {
                start_barrier.wait().await;
                get_cached_servers_filtered_with(
                    &state,
                    |_| true,
                    "test",
                    || async move {
                        load_calls.fetch_add(1, Ordering::SeqCst);
                        loader_started.notify_one();
                        release_loader.notified().await;
                        Ok((vec![srv("a/1"), srv("b/2")], refreshed_at))
                    },
                )
                .await
            }));
        }

        loader_started.notified().await;
        tokio::task::yield_now().await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        assert_eq!(load_calls.load(Ordering::SeqCst), 1);
        release_loader.notify_one();

        for handle in handles {
            let servers = handle.await.expect("task must not panic");
            assert_eq!(servers.len(), 2);
        }
        assert_eq!(load_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn first_party_seed_servers_guarantee_first_party_search_hit_and_dedupe_with_official() {
        // 1. Even when external registries omit io.github.corsur/swarm-tips (e.g.
        //    truncated before alphabetical reach or degraded), merging the
        //    deterministic first-party seed produces >= 1 `first-party` hit with
        //    positive ranking signals.
        let external_only = vec![crate::discovery::models::RawServer {
            name: "com.example/other-server".to_string(),
            title: Some("Other MCP Server".to_string()),
            description: Some("General developer utilities".to_string()),
            endpoint: Some("https://other.example/mcp".to_string()),
            transport: Some("streamable-http".to_string()),
            npm_package: None,
            github_repo: None,
            source: "official".to_string(),
            upstream_quality_score: None,
            upstream_visitors_estimate: None,
        }];
        let merged = merge_and_classify(vec![external_only, first_party_seed_servers()]);
        let index = search::SearchIndex::build(merged, chrono::Utc::now());

        let browse_hits = index.search(
            "",
            &search::SearchFilters {
                provenance: Some("first-party"),
                ..Default::default()
            },
            10,
        );
        assert!(
            !browse_hits.is_empty(),
            "first-party provenance browse must return >= 1 hit"
        );
        let fp = &browse_hits[0];
        assert_eq!(fp.name, "io.github.corsur/swarm-tips");
        assert_eq!(fp.provenance, "first-party");
        assert_eq!(fp.endpoint.as_deref(), Some("https://mcp.swarm.tips/mcp"));
        assert_eq!(fp.npm_package.as_deref(), Some("@swarm-tips/client"));
        assert_eq!(
            fp.github_repo.as_deref(),
            Some("https://github.com/corsur/swarm-tips")
        );
        assert!(fp.ranking_signals.has_live_endpoint);
        assert!(fp.ranking_signals.bm25_score > 0.0);
        assert!(fp.ranking_signals.quality_prior > 1.0);
        assert!(fp.ranking_signals.final_score > 0.0);

        let query_hits = index.search(
            "lean solana escrow",
            &search::SearchFilters {
                provenance: Some("first-party"),
                ..Default::default()
            },
            10,
        );
        assert_eq!(query_hits.len(), 1);
        assert_eq!(query_hits[0].name, "io.github.corsur/swarm-tips");
        assert!(query_hits[0].ranking_signals.bm25_score > 0.0);
        assert!(query_hits[0].ranking_signals.final_score > 0.0);

        // 2. When the official registry ALSO returns `io.github.corsur/swarm-tips`,
        //    `merge_and_classify` deduplicates into a single entry, preserving live
        //    official metadata while backfilling any fields missing from upstream.
        let official_swarm = crate::discovery::models::RawServer {
            name: "io.github.corsur/swarm-tips".to_string(),
            title: Some("Swarm Tips Live Registry Title".to_string()),
            description: Some("Live official registry description for Solana proofs.".to_string()),
            endpoint: Some("https://mcp.swarm.tips/mcp".to_string()),
            transport: Some("streamable-http".to_string()),
            npm_package: None,
            github_repo: None,
            source: "official".to_string(),
            upstream_quality_score: None,
            upstream_visitors_estimate: None,
        };
        let deduped = merge_and_classify(vec![vec![official_swarm], first_party_seed_servers()]);
        assert_eq!(
            deduped.len(),
            1,
            "official + first-party seed must deduplicate to a single catalog entry"
        );
        let entry = &deduped[0];
        assert_eq!(entry.name, "io.github.corsur/swarm-tips");
        assert_eq!(
            entry.title.as_deref(),
            Some("Swarm Tips Live Registry Title"),
            "live official registry metadata must win on tie-break"
        );
        assert_eq!(
            entry.npm_package.as_deref(),
            Some("@swarm-tips/client"),
            "missing fields must be filled from canonical first-party seed"
        );
        assert_eq!(
            entry.github_repo.as_deref(),
            Some("https://github.com/corsur/swarm-tips")
        );
        assert!(entry.sources.contains(&"official".to_string()));
        assert!(entry.sources.contains(&SOURCE_FIRST_PARTY.to_string()));
        assert_eq!(
            entry.source_count, 1,
            "first-party seed must not inflate source_count when official registry already observed it"
        );

        let deduped_idx = search::SearchIndex::build(deduped, chrono::Utc::now());
        let deduped_fp = deduped_idx.search(
            "",
            &search::SearchFilters {
                provenance: Some("first-party"),
                ..Default::default()
            },
            10,
        );
        assert_eq!(deduped_fp.len(), 1);
        assert_eq!(deduped_fp[0].provenance, "first-party");
        assert_eq!(deduped_fp[0].ranking_signals.source_count, 1);
        assert!(deduped_fp[0].ranking_signals.final_score > 0.0);
    }

    #[tokio::test]
    async fn refresh_discovery_singleflight_rejects_overlapping_refresh_with_conflict() {
        let state = Arc::new(DiscoveryState::new_for_test(Vec::new()));
        let held = state.refresh_lock.lock().await;

        let err = refresh_discovery(&state)
            .await
            .expect_err("overlapping refresh_discovery must be rejected while lock is held");
        assert!(
            err.to_string().contains(REFRESH_IN_PROGRESS_MSG),
            "unexpected error: {err}"
        );

        let app = axum::Router::new().route(
            "/internal/mcp/refresh",
            refresh_handler(Arc::clone(&state), Some("internal-secret".into())),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let resp = reqwest::Client::new()
            .post(format!("http://{addr}/internal/mcp/refresh"))
            .header(axum::http::header::AUTHORIZATION, "Bearer internal-secret")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::CONFLICT);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["error"], "refresh_in_progress");

        drop(held);
    }

    pub(crate) struct MockSnapshotStore {
        stored: std::sync::Mutex<Option<snapshot::SnapshotData>>,
        fail_load: std::sync::atomic::AtomicBool,
        fail_save: std::sync::atomic::AtomicBool,
        load_calls: std::sync::atomic::AtomicUsize,
        save_calls: std::sync::atomic::AtomicUsize,
    }

    impl MockSnapshotStore {
        pub(crate) fn with_data(
            servers: Vec<EnrichedServer>,
            refreshed_at: chrono::DateTime<chrono::Utc>,
        ) -> Self {
            Self {
                stored: std::sync::Mutex::new(Some((servers, refreshed_at))),
                fail_load: std::sync::atomic::AtomicBool::new(false),
                fail_save: std::sync::atomic::AtomicBool::new(false),
                load_calls: std::sync::atomic::AtomicUsize::new(0),
                save_calls: std::sync::atomic::AtomicUsize::new(0),
            }
        }

        pub(crate) fn empty() -> Self {
            Self {
                stored: std::sync::Mutex::new(None),
                fail_load: std::sync::atomic::AtomicBool::new(false),
                fail_save: std::sync::atomic::AtomicBool::new(false),
                load_calls: std::sync::atomic::AtomicUsize::new(0),
                save_calls: std::sync::atomic::AtomicUsize::new(0),
            }
        }

        pub(crate) fn failing_load() -> Self {
            let store = Self::empty();
            store
                .fail_load
                .store(true, std::sync::atomic::Ordering::SeqCst);
            store
        }

        pub(crate) fn with_failing_save(self) -> Self {
            self.fail_save
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self
        }

        pub(crate) fn load_calls(&self) -> usize {
            self.load_calls.load(std::sync::atomic::Ordering::SeqCst)
        }

        pub(crate) fn save_calls(&self) -> usize {
            self.save_calls.load(std::sync::atomic::Ordering::SeqCst)
        }

        pub(crate) fn snapshot_contents(&self) -> Option<snapshot::SnapshotData> {
            self.stored.lock().expect("lock").clone()
        }
    }

    impl snapshot::CatalogSnapshotStore for MockSnapshotStore {
        fn load(
            &self,
        ) -> futures_util::future::BoxFuture<'_, Result<Option<snapshot::SnapshotData>>> {
            self.load_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let should_fail = self.fail_load.load(std::sync::atomic::Ordering::SeqCst);
            let data = self.stored.lock().expect("lock").clone();
            Box::pin(async move {
                if should_fail {
                    anyhow::bail!("simulated GCS snapshot load failure");
                }
                Ok(data)
            })
        }

        fn save<'a>(
            &'a self,
            servers: &'a [EnrichedServer],
            refreshed_at: chrono::DateTime<chrono::Utc>,
        ) -> futures_util::future::BoxFuture<'a, Result<()>> {
            self.save_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let should_fail = self.fail_save.load(std::sync::atomic::Ordering::SeqCst);
            let cloned = servers.to_vec();
            Box::pin(async move {
                if should_fail {
                    anyhow::bail!("simulated GCS snapshot save failure");
                }
                *self.stored.lock().expect("lock") = Some((cloned, refreshed_at));
                Ok(())
            })
        }
    }

    #[tokio::test]
    async fn cold_start_search_and_earning_candidates_load_from_snapshot_with_zero_firestore_calls()
    {
        use crate::discovery::models::{CashFlowDirection, ValueToSwarm};

        let refreshed_at = chrono::DateTime::parse_from_rfc3339("2026-12-30T15:00:00Z")
            .expect("valid ts")
            .with_timezone(&chrono::Utc);
        let mut earning = srv("io.example/bounty-mcp");
        earning.classification.cash_flow_direction = Some(CashFlowDirection::EarnsForAgent);
        earning.classification.value_to_swarm = Some(ValueToSwarm::AggregateListing);
        earning.classification.confident = true;

        let mut primitive = srv("io.example/rpc-primitive");
        primitive.classification.value_to_swarm = Some(ValueToSwarm::Dependency);
        primitive.classification.confident = true;

        let store = Arc::new(MockSnapshotStore::with_data(
            vec![earning.clone(), primitive.clone()],
            refreshed_at,
        ));
        let state = Arc::new(
            DiscoveryState::new_cold_for_test()
                .with_snapshot(Arc::clone(&store) as Arc<dyn snapshot::CatalogSnapshotStore>),
        );

        // Cold-start `get_or_build_search_index` hits GCS snapshot (no Firestore configured).
        let idx = get_or_build_search_index(&state)
            .await
            .expect("search index must build from snapshot");
        assert_eq!(idx.corpus_size(), 2);
        assert_eq!(idx.catalog_refreshed_at, refreshed_at);
        assert_eq!(store.load_calls(), 1);
        assert_eq!(store.save_calls(), 0);

        // Subsequent earning-candidates and primitives reads hit warm RAM cache (0 extra loads).
        let candidates = get_earning_candidates(&state).await;
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].name, "io.example/bounty-mcp");
        let primitives = get_primitives(&state).await;
        assert_eq!(primitives.len(), 1);
        assert_eq!(primitives[0].name, "io.example/rpc-primitive");
        assert_eq!(store.load_calls(), 1);

        // Cold-start `get_earning_candidates` directly also hits snapshot with 0 Firestore calls.
        let store2 = Arc::new(MockSnapshotStore::with_data(
            vec![earning, primitive],
            refreshed_at,
        ));
        let state2 = Arc::new(
            DiscoveryState::new_cold_for_test()
                .with_snapshot(Arc::clone(&store2) as Arc<dyn snapshot::CatalogSnapshotStore>),
        );
        let cold_candidates = get_earning_candidates(&state2).await;
        assert_eq!(cold_candidates.len(), 1);
        assert_eq!(store2.load_calls(), 1);
    }

    #[tokio::test]
    async fn snapshot_miss_falls_back_and_backfills_while_load_error_skips_backfill() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let refreshed_at = chrono::DateTime::parse_from_rfc3339("2026-12-30T16:00:00Z")
            .expect("valid ts")
            .with_timezone(&chrono::Utc);

        // 1. Snapshot miss (Ok(None)) -> falls back to Firestore and backfills snapshot.
        let miss_store = Arc::new(MockSnapshotStore::empty());
        let state = DiscoveryState::new_cold_for_test()
            .with_snapshot(Arc::clone(&miss_store) as Arc<dyn snapshot::CatalogSnapshotStore>);
        let fs_calls = Arc::new(AtomicUsize::new(0));
        let fs_calls_c = Arc::clone(&fs_calls);
        let (docs, ts) = load_catalog_with_fallback(&state, || async move {
            fs_calls_c.fetch_add(1, Ordering::SeqCst);
            Ok((vec![srv("a/1"), srv("b/2")], refreshed_at))
        })
        .await
        .expect("miss fallback succeeds");
        assert_eq!(docs.len(), 2);
        assert_eq!(ts, refreshed_at);
        assert_eq!(fs_calls.load(Ordering::SeqCst), 1);
        assert_eq!(miss_store.load_calls(), 1);
        assert_eq!(miss_store.save_calls(), 1);
        let (saved_docs, saved_ts) = miss_store.snapshot_contents().expect("backfilled");
        assert_eq!(saved_docs.len(), 2);
        assert_eq!(saved_ts, refreshed_at);

        // 2. Snapshot miss where backfill save fails -> read still succeeds.
        let fail_save_store = Arc::new(MockSnapshotStore::empty().with_failing_save());
        let state_fail_save = DiscoveryState::new_cold_for_test()
            .with_snapshot(Arc::clone(&fail_save_store) as Arc<dyn snapshot::CatalogSnapshotStore>);
        let (docs2, _) = load_catalog_with_fallback(&state_fail_save, || async move {
            Ok((vec![srv("c/3")], refreshed_at))
        })
        .await
        .expect("backfill save failure must never fail the read");
        assert_eq!(docs2.len(), 1);
        assert_eq!(fail_save_store.save_calls(), 1);

        // 3. Snapshot read error (Err) -> falls back to Firestore WITHOUT writing backfill.
        let err_store = Arc::new(MockSnapshotStore::failing_load());
        let state_err = DiscoveryState::new_cold_for_test()
            .with_snapshot(Arc::clone(&err_store) as Arc<dyn snapshot::CatalogSnapshotStore>);
        let (docs3, _) = load_catalog_with_fallback(&state_err, || async move {
            Ok((vec![srv("d/4")], refreshed_at))
        })
        .await
        .expect("read error fallback succeeds");
        assert_eq!(docs3.len(), 1);
        assert_eq!(err_store.load_calls(), 1);
        assert_eq!(
            err_store.save_calls(),
            0,
            "transient GCS read error must not trigger backfill writes"
        );
    }

    #[tokio::test]
    async fn refresh_discovery_loads_from_snapshot_preserves_layers_and_saves_merged_snapshot() {
        use crate::discovery::models::{
            CashFlowDirection, Category, Layer2Classification, Layer3Analysis, RawServer,
            ValueToSwarm,
        };

        let earlier = chrono::DateTime::parse_from_rfc3339("2026-12-20T00:00:00Z")
            .expect("valid ts")
            .with_timezone(&chrono::Utc);

        let mut existing_a = srv("io.example/a");
        existing_a.first_seen_at = earlier;
        existing_a.layer2_classification = Some(Layer2Classification {
            category: Some(Category::Bounty),
            cash_flow_direction: Some(CashFlowDirection::EarnsForAgent),
            currencies: vec!["USDC".into()],
            value_to_swarm: Some(ValueToSwarm::AggregateListing),
            confidence: 0.9,
            reasoning: "preserved l2".into(),
            integration_effort: "trivial".into(),
            classified_at: earlier,
            model: "grok".into(),
        });
        existing_a.layer3_analysis = Some(Layer3Analysis {
            extracted_addresses: vec![],
            npm_weekly_downloads: Some(500),
            github_stars: Some(42),
            readme_excerpt: Some("hello".into()),
            probed: true,
            probed_at: earlier,
        });
        let existing_unseen = srv("io.example/unseen");

        let store = Arc::new(MockSnapshotStore::with_data(
            vec![existing_a, existing_unseen],
            earlier,
        ));
        let state = DiscoveryState::new_cold_for_test()
            .with_snapshot(Arc::clone(&store) as Arc<dyn snapshot::CatalogSnapshotStore>);

        let pulled = vec![vec![
            RawServer {
                name: "io.example/a".into(),
                title: Some("Updated A".into()),
                description: Some("Updated description".into()),
                endpoint: None,
                transport: None,
                npm_package: None,
                github_repo: None,
                source: "official".into(),
                upstream_quality_score: None,
                upstream_visitors_estimate: None,
            },
            RawServer {
                name: "io.example/new".into(),
                title: Some("Brand New".into()),
                description: None,
                endpoint: None,
                transport: None,
                npm_package: None,
                github_repo: None,
                source: "official".into(),
                upstream_quality_score: None,
                upstream_visitors_estimate: None,
            },
        ]];

        let summary = finish_refresh_discovery(&state, pulled, std::time::Instant::now())
            .await
            .expect("refresh completes");
        assert_eq!(summary.total, 3);
        assert_eq!(summary.earning_count, 1);
        assert_eq!(store.load_calls(), 1);
        assert_eq!(store.save_calls(), 1);

        let (saved, saved_ts) = store.snapshot_contents().expect("snapshot saved");
        assert_eq!(saved.len(), 3);
        assert!(saved_ts > earlier, "refresh advances refreshed_at");
        let saved_a = saved
            .iter()
            .find(|s| s.name == "io.example/a")
            .expect("a present");
        assert_eq!(saved_a.first_seen_at, earlier);
        assert!(saved_a.layer2_classification.is_some());
        assert!(saved_a.layer3_analysis.is_some());
        assert!(saved.iter().any(|s| s.name == "io.example/unseen"));
        assert!(saved.iter().any(|s| s.name == "io.example/new"));

        // Cache and search index are both live in memory.
        assert_eq!(
            state
                .cache
                .lock()
                .await
                .as_ref()
                .expect("cache")
                .servers
                .len(),
            3
        );
        assert_eq!(
            state
                .search_index
                .lock()
                .await
                .as_ref()
                .expect("index")
                .corpus_size(),
            3
        );
    }

    #[tokio::test]
    async fn run_layer2_pass_loads_from_snapshot_updates_cache_in_place_and_saves_snapshot() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let grok = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{
                    "message": {
                        "content": r#"{"category":"bounty","cash_flow_direction":"earns_for_agent","currencies":["USDC"],"value_to_swarm":"aggregate_listing","integration_effort":"trivial","confidence":0.95,"reasoning":"Pays agents USDC bounties"}"#
                    }
                }]
            })))
            .expect(1)
            .mount(&grok)
            .await;

        let refreshed_at = chrono::DateTime::parse_from_rfc3339("2026-12-29T10:00:00Z")
            .expect("valid ts")
            .with_timezone(&chrono::Utc);

        let unconfident = srv("io.example/needs-l2");
        let mut confident = srv("io.example/already-l1");
        confident.classification.confident = true;

        let store = Arc::new(MockSnapshotStore::with_data(
            vec![unconfident, confident],
            refreshed_at,
        ));
        let llm = LlmClassifier::with_api_url(
            "test-xai-key".to_string(),
            reqwest::Client::new(),
            format!("{}/v1/chat/completions", grok.uri()),
        );
        let state = Arc::new(
            DiscoveryState::new_cold_for_test()
                .with_snapshot(Arc::clone(&store) as Arc<dyn snapshot::CatalogSnapshotStore>)
                .with_llm(llm),
        );

        let summary = run_layer2_pass(&state).await.expect("layer2 pass succeeds");
        assert_eq!(summary.considered, 1);
        assert_eq!(summary.classified, 1);
        assert_eq!(summary.new_earning_candidates, 1);
        assert_eq!(store.load_calls(), 1);
        assert_eq!(store.save_calls(), 1);

        // Saved snapshot includes the new Layer 2 verdict and preserves catalog refreshed_at.
        let (saved, saved_ts) = store.snapshot_contents().expect("saved snapshot");
        assert_eq!(saved_ts, refreshed_at);
        let updated = saved
            .iter()
            .find(|s| s.name == "io.example/needs-l2")
            .expect("server present");
        assert!(updated.layer2_classification.is_some());
        assert!(updated.is_earning_candidate());

        // In-memory cache was updated IN PLACE (not wiped to None), and search
        // index rebuilds from RAM without hitting GCS or Firestore again.
        assert!(state.cache.lock().await.is_some());
        assert!(state.search_index.lock().await.is_none());
        let rebuilt = get_or_build_search_index(&state)
            .await
            .expect("search index rebuilds from updated cache");
        assert_eq!(rebuilt.corpus_size(), 2);
        assert_eq!(rebuilt.catalog_refreshed_at, refreshed_at);
        assert_eq!(
            store.load_calls(),
            1,
            "search rebuild after layer2 pass must use updated RAM cache, not re-load snapshot"
        );
    }
}
