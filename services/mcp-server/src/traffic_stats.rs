//! `/internal/traffic-stats` — Cloud Monitoring funnel aggregation endpoint.
//!
//! Serves `swarm_funnel_*` log-based metrics (per-cohort splits and unique
//! agents over 24h / 7d windows) with in-memory stale-while-revalidate caching
//! and singleflight refresh coalescing.
//!
//! The legacy `web` section (formerly Umami share-token analytics) is preserved
//! as a static retired stub (`available: false, retired: true, reason:
//! "umami_retired", sites: []`) for response-schema backwards compatibility.
//!
//! Cloud Monitoring errors degrade cleanly to `funnel: { "available": false }`
//! (logged at WARN) rather than failing the endpoint.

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
    gcp_project_id: String,
    monitoring_client: OnceCell<MonitoringApi>,
    cache: RwLock<Option<CachedStats>>,
    refresh_lock: Arc<Mutex<()>>,
}

impl TrafficStatsState {
    /// Production constructor: Cloud Monitoring funnel metrics only, with Umami
    /// retired and zero outbound web-analytics polls or Secret Manager lookups.
    pub fn funnel_only(gcp_project_id: String) -> Self {
        Self {
            gcp_project_id,
            monitoring_client: OnceCell::new(),
            cache: RwLock::new(None),
            refresh_lock: Arc::new(Mutex::new(())),
        }
    }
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

fn build_traffic_stats_body(funnel: Value) -> Value {
    json!({
        "generated_at": Utc::now().to_rfc3339(),
        "windows": WINDOWS.iter().map(|(label, _)| *label).collect::<Vec<_>>(),
        "web": retired_web_section(),
        "funnel": funnel,
    })
}

async fn refresh_traffic_stats(state: &TrafficStatsState) -> Value {
    let funnel = fetch_funnel_section(state).await;
    let body = build_traffic_stats_body(funnel);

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
// Legacy web section — retired static stub for response-schema compatibility
// ---------------------------------------------------------------------------

fn retired_web_section() -> Value {
    json!({
        "available": false,
        "retired": true,
        "reason": "umami_retired",
        "sites": [],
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

    // -- legacy web section compatibility & singleflight caching -------------

    #[test]
    fn web_section_returns_retired_stub() {
        let web = retired_web_section();
        assert_eq!(web["available"], false);
        assert_eq!(web["retired"], true);
        assert_eq!(web["reason"], "umami_retired");
        assert_eq!(web["sites"], serde_json::json!([]));

        let body = build_traffic_stats_body(json!({ "available": true, "unique_agents_7d": 4 }));
        assert!(body["generated_at"].as_str().is_some());
        assert_eq!(body["windows"], json!(["24h", "7d"]));
        assert_eq!(body["web"], web);
        assert_eq!(body["funnel"]["available"], true);
        assert_eq!(body["funnel"]["unique_agents_7d"], 4);
    }

    #[tokio::test]
    async fn traffic_stats_singleflight_and_stale_while_revalidate_coalesce_refreshes() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let state = Arc::new(TrafficStatsState::funnel_only("test-project".to_string()));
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
        let state = Arc::new(TrafficStatsState::funnel_only("test-project".into()));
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
