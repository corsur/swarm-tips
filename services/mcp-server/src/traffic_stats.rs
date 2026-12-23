//! `/internal/traffic-stats` — the single aggregation point behind
//! swarm.tips/pulse.
//!
//! Merges the two siloed observability systems into one JSON response:
//!
//! ```text
//! Umami share-token API ──┐   (per-site pageviews, visitors, referrers,
//! (3 product frontends)   │    @corsur/analytics custom events)
//!                         ├──► GET /internal/traffic-stats ──► swarm.tips/pulse
//! Cloud Monitoring API ───┘   (swarm_funnel_* log-based metrics,
//! (agent/on-chain funnel)      per-cohort splits, unique agents)
//! ```
//!
//! Both sources degrade independently: a failure on one side returns
//! `available: false` for that section (logged at WARN) while the other
//! side still serves — same posture as `get_listings`.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use axum::response::IntoResponse;
use chrono::Utc;
use futures_util::stream::{self, StreamExt, TryStreamExt};
use gcloud_sdk::google::monitoring::v3::{
    aggregation::Aligner, list_time_series_request::TimeSeriesView,
    metric_service_client::MetricServiceClient, typed_value, Aggregation, ListTimeSeriesRequest,
    TimeInterval,
};
use gcloud_sdk::{GoogleApi, GoogleAuthMiddleware};
use serde_json::{json, Value};
use tokio::sync::{Mutex, OnceCell, RwLock};

const FUNNEL_METRIC_PREFIX: &str = "logging.googleapis.com/user/swarm_funnel_";
const REGISTRATIONS_METRIC: &str = "logging.googleapis.com/user/mcp_agent_registrations";
/// (label, seconds) for the two always-shown windows.
const WINDOWS: [(&str, i64); 2] = [("24h", 86_400), ("7d", 604_800)];
/// Fresh cache window (5 minutes).
const CACHE_TTL_SECS: i64 = 300;
/// Stale-while-revalidate cache window (30 minutes).
const CACHE_STALE_TTL_SECS: i64 = 1_800;
/// Maximum concurrent Cloud Monitoring `list_time_series` RPCs.
const MONITORING_CONCURRENCY: usize = 8;
/// Umami metrics lists (referrers, events) are capped server-side; the page
/// shows at most this many rows per list.
const UMAMI_METRICS_LIMIT: u32 = 10;

const RESPONSE_HEADERS: [(&str, &str); 2] = [
    ("Access-Control-Allow-Origin", "*"),
    (
        "Cache-Control",
        "public, max-age=60, stale-while-revalidate=300",
    ),
];

struct CachedStats {
    fetched_at: chrono::DateTime<Utc>,
    body: Value,
}

type MonitoringApi = GoogleApi<MetricServiceClient<GoogleAuthMiddleware>>;

pub struct TrafficStatsState {
    http: reqwest::Client,
    gcp_project_id: String,
    /// `None` when Umami is retired/unconfigured — `/internal/traffic-stats`
    /// serves funnel data only with zero outbound Umami polls or WARN noise.
    umami_base_url: Option<String>,
    /// Optional domain -> Umami share id map when an explicit Umami instance is configured.
    /// `None` in production (Umami is retired; funnel metrics serve without Secret Manager reads).
    share_tokens: Option<HashMap<String, String>>,
    monitoring_client: OnceCell<MonitoringApi>,
    cache: RwLock<Option<CachedStats>>,
    refresh_lock: Arc<Mutex<()>>,
}

impl TrafficStatsState {
    /// Production constructor: Cloud Monitoring funnel metrics only, with Umami retired
    /// and zero Secret Manager lookups.
    pub fn funnel_only(http: reqwest::Client, gcp_project_id: String) -> Self {
        Self::new(http, gcp_project_id, None, None)
    }

    pub fn new(
        http: reqwest::Client,
        gcp_project_id: String,
        umami_base_url: Option<String>,
        share_tokens_json: Option<String>,
    ) -> Self {
        let umami_base_url = umami_base_url
            .map(|u| u.trim().trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty());
        let share_tokens = share_tokens_json.as_deref().and_then(parse_share_tokens);
        if umami_base_url.is_some() && share_tokens.is_none() {
            tracing::warn!(
                service = "mcp-server",
                "umami-share-tokens secret absent or unparseable — /internal/traffic-stats will serve funnel data only"
            );
        }
        Self {
            http,
            gcp_project_id,
            umami_base_url,
            share_tokens,
            monitoring_client: OnceCell::new(),
            cache: RwLock::new(None),
            refresh_lock: Arc::new(Mutex::new(())),
        }
    }
}

/// Parse the `umami-share-tokens` secret: a JSON object of
/// `{"<domain>": "<share id>"}`. Returns `None` (never panics) on any shape
/// mismatch so a bad secret degrades instead of crash-looping the pod.
fn parse_share_tokens(raw: &str) -> Option<HashMap<String, String>> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let obj = value.as_object()?;
    if obj.is_empty() {
        return None;
    }
    let mut map = HashMap::new();
    for (domain, token) in obj {
        map.insert(domain.clone(), token.as_str()?.to_string());
    }
    Some(map)
}

pub fn traffic_stats_handler(state: Arc<TrafficStatsState>) -> axum::routing::MethodRouter {
    axum::routing::get(move || {
        let state = Arc::clone(&state);
        async move {
            let body = get_traffic_stats(&state).await;
            (RESPONSE_HEADERS, axum::Json(body)).into_response()
        }
    })
    .options(|| async {
        (
            axum::http::StatusCode::OK,
            [
                ("Access-Control-Allow-Origin", "*"),
                ("Access-Control-Allow-Methods", "GET, OPTIONS"),
                ("Access-Control-Allow-Headers", "content-type"),
                ("Access-Control-Max-Age", "3600"),
            ],
            axum::body::Body::empty(),
        )
    })
}

async fn refresh_traffic_stats(state: &TrafficStatsState) -> Value {
    let (web, funnel) = tokio::join!(fetch_web_section(state), fetch_funnel_section(state));

    let body = json!({
        "generated_at": Utc::now().to_rfc3339(),
        "windows": WINDOWS.iter().map(|(label, _)| *label).collect::<Vec<_>>(),
        "web": web,
        "funnel": funnel,
    });

    let mut cache = state.cache.write().await;
    *cache = Some(CachedStats {
        fetched_at: Utc::now(),
        body: body.clone(),
    });
    body
}

async fn get_traffic_stats_with<F, Fut>(state: &Arc<TrafficStatsState>, refresh_fn: F) -> Value
where
    F: Fn(Arc<TrafficStatsState>) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Value> + Send + 'static,
{
    {
        let cache = state.cache.read().await;
        if let Some(cached) = cache.as_ref() {
            let age = Utc::now()
                .signed_duration_since(cached.fetched_at)
                .num_seconds();
            if age < CACHE_TTL_SECS {
                return cached.body.clone();
            }
            if age < CACHE_STALE_TTL_SECS {
                let stale = cached.body.clone();
                drop(cache);
                if let Ok(permit) = Arc::clone(&state.refresh_lock).try_lock_owned() {
                    let bg_state = Arc::clone(state);
                    tokio::spawn(async move {
                        let _permit = permit;
                        let body = refresh_fn(Arc::clone(&bg_state)).await;
                        let mut guard = bg_state.cache.write().await;
                        *guard = Some(CachedStats {
                            fetched_at: Utc::now(),
                            body,
                        });
                    });
                }
                return stale;
            }
        }
    }

    let _guard = state.refresh_lock.lock().await;
    {
        let cache = state.cache.read().await;
        if let Some(cached) = cache.as_ref() {
            let age = Utc::now()
                .signed_duration_since(cached.fetched_at)
                .num_seconds();
            if age < CACHE_TTL_SECS {
                return cached.body.clone();
            }
        }
    }
    let body = refresh_fn(Arc::clone(state)).await;
    let mut cache = state.cache.write().await;
    *cache = Some(CachedStats {
        fetched_at: Utc::now(),
        body: body.clone(),
    });
    body
}

async fn get_traffic_stats(state: &Arc<TrafficStatsState>) -> Value {
    get_traffic_stats_with(state, |s| async move { refresh_traffic_stats(&s).await }).await
}

// ---------------------------------------------------------------------------
// Web side — Umami share-token API (retired by default when UMAMI_BASE_URL unset)
// ---------------------------------------------------------------------------

async fn fetch_web_section(state: &TrafficStatsState) -> Value {
    let Some(base_url) = state.umami_base_url.as_deref() else {
        return json!({
            "available": false,
            "retired": true,
            "reason": "umami_retired",
            "sites": [],
        });
    };
    let Some(tokens) = state.share_tokens.as_ref() else {
        return json!({ "available": false, "reason": "umami-share-tokens secret not configured" });
    };

    // Sites render in a stable order regardless of secret key order.
    let mut domains: Vec<&String> = tokens.keys().collect();
    domains.sort();

    let mut sites = Vec::new();
    let mut any_ok = false;
    for domain in domains {
        match fetch_site(state, base_url, domain, &tokens[domain]).await {
            Ok(site) => {
                any_ok = true;
                sites.push(site);
            }
            Err(e) => {
                tracing::warn!(
                    service = "mcp-server",
                    site = %domain,
                    error = %e,
                    "umami fetch failed for site"
                );
                sites.push(json!({ "domain": domain, "available": false }));
            }
        }
    }

    json!({ "available": any_ok, "sites": sites })
}

const MAX_UMAMI_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

async fn fetch_site(
    state: &TrafficStatsState,
    umami_base_url: &str,
    domain: &str,
    share_id: &str,
) -> Result<Value, anyhow::Error> {
    // Share handshake: the share id resolves to the website id plus a
    // short-lived token that authenticates the stats endpoints.
    let share_resp = state
        .http
        .get(format!("{umami_base_url}/api/share/{share_id}"))
        .send()
        .await?
        .error_for_status()?;
    let share: Value =
        crate::read_response_json_capped(share_resp, MAX_UMAMI_RESPONSE_BYTES).await?;
    // Umami v3 field name; older releases used `id`.
    let website_id = share["websiteId"]
        .as_str()
        .or_else(|| share["id"].as_str())
        .ok_or_else(|| anyhow::anyhow!("share response missing website id"))?
        .to_string();
    let share_token = share["token"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("share response missing token"))?
        .to_string();

    let now_ms = Utc::now().timestamp_millis();
    let mut windows = serde_json::Map::new();
    for (label, secs) in WINDOWS {
        let start_ms = now_ms.saturating_sub(secs.saturating_mul(1000));
        let base = format!("{umami_base_url}/api/websites/{website_id}");
        let range = [
            ("startAt", start_ms.to_string()),
            ("endAt", now_ms.to_string()),
        ];

        let stats: Value = umami_get(state, &share_token, &format!("{base}/stats"), &range).await?;
        let referrers: Value = umami_get(
            state,
            &share_token,
            &format!("{base}/metrics"),
            &[
                ("type", "referrer".to_string()),
                ("startAt", start_ms.to_string()),
                ("endAt", now_ms.to_string()),
                ("limit", UMAMI_METRICS_LIMIT.to_string()),
            ],
        )
        .await?;
        let events: Value = umami_get(
            state,
            &share_token,
            &format!("{base}/metrics"),
            &[
                ("type", "event".to_string()),
                ("startAt", start_ms.to_string()),
                ("endAt", now_ms.to_string()),
                ("limit", UMAMI_METRICS_LIMIT.to_string()),
            ],
        )
        .await?;

        windows.insert(
            label.to_string(),
            shape_site_window(&stats, &referrers, &events),
        );
    }

    Ok(json!({ "domain": domain, "available": true, "windows": windows }))
}

async fn umami_get(
    state: &TrafficStatsState,
    share_token: &str,
    url: &str,
    query: &[(&str, String)],
) -> Result<Value, anyhow::Error> {
    // v3 rejects share tokens presented outside a "share context" — the
    // context header is a literal "1" (mirrors useApi.ts in umami source).
    let resp = state
        .http
        .get(url)
        .header("x-umami-share-token", share_token)
        .header("x-umami-share-context", "1")
        .query(query)
        .send()
        .await?
        .error_for_status()?;
    crate::read_response_json_capped(resp, MAX_UMAMI_RESPONSE_BYTES).await
}

/// Shape one site window from the three raw Umami responses. Pure — unit
/// tested against captured response shapes.
fn shape_site_window(stats: &Value, referrers: &Value, events: &Value) -> Value {
    // Umami v2 `/stats` values arrive as {"value": n, "prev": m}; older
    // deployments returned bare numbers. Accept both.
    let stat = |key: &str| -> i64 {
        let node = &stats[key];
        node["value"]
            .as_i64()
            .or_else(|| node.as_i64())
            .unwrap_or(0)
    };
    let name_counts = |metrics: &Value| -> Vec<Value> {
        metrics
            .as_array()
            .map(|rows| {
                rows.iter()
                    .map(|row| {
                        json!({
                            "name": row["x"].as_str().unwrap_or("(none)"),
                            "count": row["y"].as_i64().unwrap_or(0),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    };

    json!({
        "pageviews": stat("pageviews"),
        "visitors": stat("visitors"),
        "referrers": name_counts(referrers),
        "events": name_counts(events),
    })
}

// ---------------------------------------------------------------------------
// Funnel side — Cloud Monitoring log-based metrics
// ---------------------------------------------------------------------------

async fn fetch_funnel_section(state: &TrafficStatsState) -> Value {
    match fetch_funnel_inner(state).await {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(
                service = "mcp-server",
                error = %e,
                "cloud monitoring funnel fetch failed"
            );
            json!({ "available": false })
        }
    }
}

async fn fetch_funnel_inner(state: &TrafficStatsState) -> Result<Value, anyhow::Error> {
    let client = state
        .monitoring_client
        .get_or_try_init(|| async {
            GoogleApi::from_function(
                MetricServiceClient::new,
                "https://monitoring.googleapis.com",
                None,
            )
            .await
        })
        .await?;

    // ListTimeSeries only accepts ONE metric.type per request (prefix
    // filters are rejected there) — discover the swarm_funnel_* names via
    // the descriptors API, then query all (window, metric_type) pairs
    // concurrently with bounded parallelism alongside the 7d registrations query.
    let descriptors = client
        .get()
        .list_metric_descriptors(
            gcloud_sdk::google::monitoring::v3::ListMetricDescriptorsRequest {
                name: format!("projects/{}", state.gcp_project_id),
                filter: format!("metric.type = starts_with(\"{FUNNEL_METRIC_PREFIX}\")"),
                ..Default::default()
            },
        )
        .await?
        .into_inner();
    let metric_types: Vec<String> = descriptors
        .metric_descriptors
        .into_iter()
        .map(|d| d.r#type)
        .collect();

    let jobs: Vec<(usize, String, i64)> = WINDOWS
        .iter()
        .enumerate()
        .flat_map(|(win_idx, &(_, secs))| {
            metric_types
                .iter()
                .map(move |metric_type| (win_idx, metric_type.clone(), secs))
        })
        .collect();

    async fn fetch_one_series(
        mut rpc_client: MetricServiceClient<GoogleAuthMiddleware>,
        project_id: String,
        win_idx: usize,
        metric_type: String,
        secs: i64,
    ) -> anyhow::Result<(usize, Vec<SummedSeries>)> {
        let filter = format!("metric.type = \"{metric_type}\"");
        let request = build_list_request(&project_id, &filter, secs);
        let response = rpc_client.list_time_series(request).await?.into_inner();
        Ok((win_idx, sum_series(response.time_series)))
    }

    let project_id = state.gcp_project_id.clone();
    let funnel_fut = stream::iter(jobs)
        .map(|(win_idx, metric_type, secs)| {
            fetch_one_series(client.get(), project_id.clone(), win_idx, metric_type, secs)
        })
        .buffer_unordered(MONITORING_CONCURRENCY)
        .try_collect::<Vec<_>>();

    // Unique agents over 7d: count distinct wallet labels on the
    // registrations metric (the one accepted high-cardinality label).
    let reg_fut = async {
        let reg_filter = format!("metric.type = \"{REGISTRATIONS_METRIC}\"");
        let request = build_list_request(&state.gcp_project_id, &reg_filter, 604_800);
        let response = client.get().list_time_series(request).await?.into_inner();
        Ok::<Vec<SummedSeries>, anyhow::Error>(sum_series(response.time_series))
    };

    let (window_batches, reg_series) = tokio::try_join!(funnel_fut, reg_fut)?;

    let mut per_window: HashMap<usize, Vec<SummedSeries>> = HashMap::new();
    for (win_idx, series) in window_batches {
        per_window.entry(win_idx).or_default().extend(series);
    }

    let mut windows = serde_json::Map::new();
    for (win_idx, (label, _)) in WINDOWS.iter().enumerate() {
        let series = per_window.remove(&win_idx).unwrap_or_default();
        windows.insert(
            (*label).to_string(),
            Value::Object(summarize_funnel(series)),
        );
    }

    let unique_agents: std::collections::HashSet<String> = reg_series
        .into_iter()
        .filter(|(_, _, total)| *total > 0)
        .filter_map(|(_, labels, _)| labels.get("wallet").cloned())
        .collect();

    Ok(json!({
        "available": true,
        "windows": windows,
        "unique_agents_7d": unique_agents.len(),
    }))
}

/// One summed series: (metric type, metric labels, total over the window).
type SummedSeries = (String, HashMap<String, String>, i64);

/// Build the ListTimeSeries request for one window. The window doubles as
/// the alignment period so ALIGN_DELTA yields one summed point per series.
/// Pure — unit tested.
fn build_list_request(project_id: &str, filter: &str, window_secs: i64) -> ListTimeSeriesRequest {
    let now = Utc::now().timestamp();
    ListTimeSeriesRequest {
        name: format!("projects/{project_id}"),
        filter: filter.to_string(),
        interval: Some(TimeInterval {
            start_time: Some(gcloud_sdk::prost_types::Timestamp {
                seconds: now.saturating_sub(window_secs),
                nanos: 0,
            }),
            end_time: Some(gcloud_sdk::prost_types::Timestamp {
                seconds: now,
                nanos: 0,
            }),
        }),
        aggregation: Some(Aggregation {
            alignment_period: Some(gcloud_sdk::prost_types::Duration {
                seconds: window_secs,
                nanos: 0,
            }),
            per_series_aligner: Aligner::AlignDelta as i32,
            ..Default::default()
        }),
        view: TimeSeriesView::Full as i32,
        ..Default::default()
    }
}

/// Sum every point of every returned series. Pure — unit tested.
fn sum_series(
    time_series: Vec<gcloud_sdk::google::monitoring::v3::TimeSeries>,
) -> Vec<SummedSeries> {
    let mut out = Vec::new();
    for ts in time_series {
        let Some(metric) = ts.metric else { continue };
        let total: i64 = ts
            .points
            .iter()
            .filter_map(|p| p.value.as_ref())
            .filter_map(|v| match v.value {
                Some(typed_value::Value::Int64Value(n)) => Some(n),
                Some(typed_value::Value::DoubleValue(d)) => Some(d as i64),
                _ => None,
            })
            .sum();
        out.push((metric.r#type, metric.labels, total));
    }
    out
}

/// Fold summed series into `{short_metric_name: {total, by_cohort?}}`. Pure —
/// unit tested. Series carrying a `cohort` label contribute to a per-cohort
/// breakdown alongside the total.
fn summarize_funnel(series: Vec<SummedSeries>) -> serde_json::Map<String, Value> {
    let mut totals: BTreeMap<String, i64> = BTreeMap::new();
    let mut cohorts: BTreeMap<String, BTreeMap<String, i64>> = BTreeMap::new();

    for (metric_type, labels, total) in series {
        let short = metric_type
            .strip_prefix(FUNNEL_METRIC_PREFIX)
            .unwrap_or(&metric_type)
            .to_string();
        let running = totals.entry(short.clone()).or_insert(0);
        *running = running.saturating_add(total);
        if let Some(cohort) = labels.get("cohort") {
            let cohort_running = cohorts
                .entry(short)
                .or_default()
                .entry(cohort.clone())
                .or_insert(0);
            *cohort_running = cohort_running.saturating_add(total);
        }
    }

    let mut out = serde_json::Map::new();
    for (metric, total) in totals {
        let mut entry = serde_json::Map::new();
        entry.insert("total".to_string(), json!(total));
        if let Some(by_cohort) = cohorts.get(&metric) {
            entry.insert("by_cohort".to_string(), json!(by_cohort));
        }
        out.insert(metric, Value::Object(entry));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- parse_share_tokens -------------------------------------------------

    #[test]
    fn share_tokens_parse_happy_path() {
        let raw = r#"{"swarm.tips": "abc123", "coordination.game": "def456"}"#;
        let map = parse_share_tokens(raw).expect("valid map must parse");
        assert_eq!(map.len(), 2);
        assert_eq!(map["swarm.tips"], "abc123");
    }

    #[test]
    fn share_tokens_reject_bad_shapes() {
        assert!(parse_share_tokens("not json").is_none());
        assert!(parse_share_tokens("{}").is_none());
        assert!(parse_share_tokens(r#"{"a": 1}"#).is_none());
        assert!(parse_share_tokens(r#"["a"]"#).is_none());
    }

    // -- shape_site_window ---------------------------------------------------

    #[test]
    fn site_window_shapes_umami_v2_responses() {
        let stats = serde_json::json!({
            "pageviews": {"value": 120, "prev": 80},
            "visitors": {"value": 40, "prev": 22},
        });
        let referrers = serde_json::json!([
            {"x": "news.ycombinator.com", "y": 25},
            {"x": "", "y": 10},
        ]);
        let events = serde_json::json!([{"x": "wallet_connected", "y": 7}]);

        let shaped = shape_site_window(&stats, &referrers, &events);
        assert_eq!(shaped["pageviews"], 120);
        assert_eq!(shaped["visitors"], 40);
        assert_eq!(shaped["referrers"][0]["name"], "news.ycombinator.com");
        assert_eq!(shaped["referrers"][0]["count"], 25);
        assert_eq!(shaped["events"][0]["name"], "wallet_connected");
        assert_eq!(shaped["events"][0]["count"], 7);
    }

    #[test]
    fn site_window_tolerates_bare_numbers_and_garbage() {
        // Older Umami returns bare numbers; a broken response returns junk.
        let stats = serde_json::json!({"pageviews": 5, "visitors": "junk"});
        let shaped = shape_site_window(&stats, &Value::Null, &Value::Null);
        assert_eq!(shaped["pageviews"], 5);
        assert_eq!(shaped["visitors"], 0);
        assert_eq!(shaped["referrers"], serde_json::json!([]));
        assert_eq!(shaped["events"], serde_json::json!([]));
    }

    // -- summarize_funnel ----------------------------------------------------

    fn series(metric: &str, labels: &[(&str, &str)], total: i64) -> SummedSeries {
        (
            metric.to_string(),
            labels
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            total,
        )
    }

    #[test]
    fn funnel_sums_across_series_and_splits_cohorts() {
        let rows = vec![
            series(
                "logging.googleapis.com/user/swarm_funnel_game_started",
                &[("cohort", "control")],
                3,
            ),
            series(
                "logging.googleapis.com/user/swarm_funnel_game_started",
                &[("cohort", "treatment_a")],
                5,
            ),
            series(
                "logging.googleapis.com/user/swarm_funnel_register_wallet_solana",
                &[],
                9,
            ),
        ];

        let out = summarize_funnel(rows);
        assert_eq!(out["game_started"]["total"], 8);
        assert_eq!(out["game_started"]["by_cohort"]["control"], 3);
        assert_eq!(out["game_started"]["by_cohort"]["treatment_a"], 5);
        assert_eq!(out["register_wallet_solana"]["total"], 9);
        assert!(out["register_wallet_solana"].get("by_cohort").is_none());
    }

    #[test]
    fn funnel_handles_empty_and_unprefixed_series() {
        assert!(summarize_funnel(vec![]).is_empty());
        // A metric outside the prefix keeps its full name rather than being
        // silently dropped — visible is better than missing.
        let out = summarize_funnel(vec![series("custom.metric/foo", &[], 2)]);
        assert_eq!(out["custom.metric/foo"]["total"], 2);
    }

    // -- monitoring request/response helpers ---------------------------------

    #[test]
    fn list_request_aligns_delta_over_full_window() {
        let req = build_list_request("proj-x", "metric.type = \"m\"", 86_400);
        assert_eq!(req.name, "projects/proj-x");
        let interval = req.interval.expect("interval set");
        let span =
            interval.end_time.expect("end").seconds - interval.start_time.expect("start").seconds;
        assert_eq!(span, 86_400);
        let agg = req.aggregation.expect("aggregation set");
        assert_eq!(agg.alignment_period.expect("period").seconds, 86_400);
        assert_eq!(agg.per_series_aligner, Aligner::AlignDelta as i32);
    }

    #[test]
    fn sum_series_totals_points_and_skips_metricless() {
        use gcloud_sdk::google::api::Metric;
        use gcloud_sdk::google::monitoring::v3::{Point, TimeSeries, TypedValue};

        let point = |n: i64| Point {
            value: Some(TypedValue {
                value: Some(typed_value::Value::Int64Value(n)),
            }),
            ..Default::default()
        };
        let series = vec![
            TimeSeries {
                metric: Some(Metric {
                    r#type: "logging.googleapis.com/user/swarm_funnel_game_started".into(),
                    labels: HashMap::from([("cohort".to_string(), "control".to_string())]),
                }),
                points: vec![point(2), point(3)],
                ..Default::default()
            },
            // No metric attached — must be skipped, not panicked on.
            TimeSeries::default(),
        ];

        let summed = sum_series(series);
        assert_eq!(summed.len(), 1);
        assert_eq!(summed[0].2, 5);
        assert_eq!(summed[0].1["cohort"], "control");
    }

    // -- degradation flow ----------------------------------------------------

    #[tokio::test]
    async fn web_section_returns_retired_without_umami_url() {
        let state = TrafficStatsState::new(
            reqwest::Client::new(),
            "test-project".to_string(),
            None,
            Some(r#"{"swarm.tips": "tok"}"#.to_string()),
        );
        let web = fetch_web_section(&state).await;
        assert_eq!(web["available"], false);
        assert_eq!(web["retired"], true);
        assert_eq!(web["reason"], "umami_retired");
        assert_eq!(web["sites"], serde_json::json!([]));

        let funnel_state =
            TrafficStatsState::funnel_only(reqwest::Client::new(), "test-project".to_string());
        let funnel_web = fetch_web_section(&funnel_state).await;
        assert_eq!(funnel_web["available"], false);
        assert_eq!(funnel_web["retired"], true);
        assert_eq!(funnel_web["reason"], "umami_retired");
    }

    #[tokio::test]
    async fn web_section_unavailable_without_tokens() {
        let state = TrafficStatsState::new(
            reqwest::Client::new(),
            "test-project".to_string(),
            Some("http://umami.invalid".to_string()),
            None,
        );
        let web = fetch_web_section(&state).await;
        assert_eq!(web["available"], false);
    }

    #[tokio::test]
    async fn web_section_degrades_per_site_on_unreachable_umami() {
        // Unresolvable host: every site errors, section reports unavailable,
        // and each site is individually marked — the error path of the
        // fetch flow without any live network dependency in CI assertions.
        let state = TrafficStatsState::new(
            reqwest::Client::builder()
                .timeout(std::time::Duration::from_millis(200))
                .build()
                .expect("client builds"),
            "test-project".to_string(),
            Some("http://umami-does-not-exist.invalid".to_string()),
            Some(r#"{"swarm.tips": "tok"}"#.to_string()),
        );
        let web = fetch_web_section(&state).await;
        assert_eq!(web["available"], false);
        assert_eq!(web["sites"][0]["domain"], "swarm.tips");
        assert_eq!(web["sites"][0]["available"], false);
    }

    #[tokio::test]
    async fn f4_9_umami_fetch_rejects_oversized_response_body() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/share/tok"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string("x".repeat(MAX_UMAMI_RESPONSE_BYTES.saturating_add(1))),
            )
            .expect(1)
            .mount(&server)
            .await;

        let state = TrafficStatsState::new(
            reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(5))
                .timeout(std::time::Duration::from_secs(5))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("client builds"),
            "test-project".to_string(),
            Some(server.uri()),
            Some(r#"{"swarm.tips": "tok"}"#.to_string()),
        );
        let err = fetch_site(&state, &server.uri(), "swarm.tips", "tok")
            .await
            .expect_err("oversized Umami share body must abort");
        assert!(
            err.to_string().contains("exceeds"),
            "expected size-cap error, got: {err}"
        );
    }

    #[tokio::test]
    async fn traffic_stats_singleflight_and_stale_while_revalidate_coalesce_refreshes() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let state = Arc::new(TrafficStatsState::new(
            reqwest::Client::new(),
            "test-project".to_string(),
            None,
            None,
        ));
        let calls = Arc::new(AtomicUsize::new(0));

        // 1. Cold start: 6 concurrent callers coalesce into exactly 1 refresh.
        let futs = (0..6).map(|_| {
            let state = Arc::clone(&state);
            let calls = Arc::clone(&calls);
            async move {
                get_traffic_stats_with(&state, move |_s| {
                    let calls = Arc::clone(&calls);
                    async move {
                        let n = calls.fetch_add(1, Ordering::SeqCst).saturating_add(1);
                        tokio::time::sleep(Duration::from_millis(40)).await;
                        json!({"seq": n})
                    }
                })
                .await
            }
        });
        let results = futures_util::future::join_all(futs).await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        for r in results {
            assert_eq!(r["seq"], 1);
        }

        // 2. Stale entry (> 5m, < 30m) returns stale body immediately and triggers 1 bg refresh.
        {
            let mut guard = state.cache.write().await;
            *guard = Some(CachedStats {
                fetched_at: Utc::now()
                    .checked_sub_signed(chrono::Duration::seconds(
                        CACHE_TTL_SECS.saturating_add(10),
                    ))
                    .expect("stale timestamp"),
                body: json!({"seq": 100}),
            });
        }
        let started = std::time::Instant::now();
        let bg_calls = Arc::clone(&calls);
        let stale = get_traffic_stats_with(&state, move |_s| {
            let bg_calls = Arc::clone(&bg_calls);
            async move {
                bg_calls.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(80)).await;
                json!({"seq": 200})
            }
        })
        .await;
        assert_eq!(stale["seq"], 100);
        assert!(
            started.elapsed() < Duration::from_millis(60),
            "SWR hit must return immediately without blocking on refresh"
        );

        // Wait for background refresh to swap in seq=200.
        let deadline = std::time::Instant::now()
            .checked_add(Duration::from_secs(2))
            .expect("deadline");
        loop {
            let cur = state.cache.read().await.as_ref().unwrap().body.clone();
            if cur["seq"] == 200 {
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(RESPONSE_HEADERS
            .iter()
            .any(|(k, v)| *k == "Cache-Control" && v.contains("stale-while-revalidate=300")));
    }

    #[tokio::test]
    async fn options_preflight_returns_200_with_cors_headers() {
        let state = Arc::new(TrafficStatsState::new(
            reqwest::Client::new(),
            "test-project".into(),
            None,
            None,
        ));
        let app = axum::Router::new().route("/stats", traffic_stats_handler(state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let resp = reqwest::Client::new()
            .request(reqwest::Method::OPTIONS, format!("http://{addr}/stats"))
            .send()
            .await
            .expect("OPTIONS /stats");
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("*")
        );
    }
}
