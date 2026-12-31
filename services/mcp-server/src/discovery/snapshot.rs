//! Private GCS gzipped JSON catalog snapshot for MCP discovery.
//!
//! Avoids full ~61K-document Firestore scans (`mcp_servers`) on Cloud Run cold
//! starts, BM25 rebuilds, `refresh_discovery`, `run_layer2_pass`, and
//! `run_layer3_pass`. Callers read a single compressed snapshot object from
//! GCS (`GET /storage/v1/b/{bucket}/o/{encoded_object}?alt=media`), falling
//! back to Firestore on miss (`404`) or transient errors, and writing back
//! atomically with optimistic concurrency (`ifGenerationMatch`).

use crate::discovery::models::EnrichedServer;
use anyhow::{Context, Result};
use axum::body::Bytes;
use chrono::{DateTime, Utc};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io::{BufReader, Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

/// Environment variable naming the private GCS bucket holding the discovery catalog snapshot.
pub const DISCOVERY_CATALOG_GCS_BUCKET_ENV: &str = "DISCOVERY_CATALOG_GCS_BUCKET";
/// Environment variable overriding the GCS object path within the bucket.
pub const DISCOVERY_CATALOG_GCS_OBJECT_ENV: &str = "DISCOVERY_CATALOG_GCS_OBJECT";
/// Default GCS object path used when `DISCOVERY_CATALOG_GCS_OBJECT` is unset or blank.
pub const DEFAULT_CATALOG_SNAPSHOT_OBJECT: &str = "discovery/mcp-servers-catalog.json.gz";

const DEFAULT_METADATA_BASE_URL: &str = "http://metadata.google.internal";
const DEFAULT_STORAGE_BASE_URL: &str = "https://storage.googleapis.com";
const METADATA_TOKEN_PATH: &str = "/computeMetadata/v1/instance/service-accounts/default/token";

/// Wire format version for [`CatalogSnapshotEnvelope`].
pub const SNAPSHOT_VERSION: u32 = 1;

/// Hard download cap on the gzipped snapshot response (32 MiB).
pub const MAX_COMPRESSED_BYTES: usize = 32 * 1024 * 1024;
/// Hard streaming cap on the decompressed JSON payload (192 MiB) to protect
/// 2 GiB Cloud Run containers against corrupted or adversarial gzip bombs while
/// giving ample headroom as the catalog grows.
pub const MAX_DECOMPRESSED_BYTES: usize = 192 * 1024 * 1024;
/// Maximum metadata server OAuth token JSON response size (64 KiB).
const MAX_TOKEN_RESPONSE_BYTES: usize = 64 * 1024;
/// Safety buffer subtracted from OAuth token `expires_in` before refresh.
const TOKEN_REFRESH_MARGIN_SECS: u64 = 60;
/// Maximum GCS bucket name length per Google Cloud Storage limits.
const MAX_BUCKET_LEN: usize = 222;
/// Maximum GCS object name length per Google Cloud Storage limits.
const MAX_OBJECT_LEN: usize = 1024;

/// Deserialized catalog snapshot returned by [`CatalogSnapshotStore::load`],
/// carrying the GCS object generation (`x-goog-generation`) for optimistic
/// compare-and-swap writes (`ifGenerationMatch`).
#[derive(Debug, Clone)]
pub struct LoadedSnapshot {
    pub servers: Vec<EnrichedServer>,
    pub refreshed_at: DateTime<Utc>,
    pub generation: Option<u64>,
}

/// Typed save error allowing callers to distinguish optimistic-concurrency
/// conflicts (`HTTP 412 Precondition Failed`) from transport/auth/encode errors.
#[derive(Debug, thiserror::Error)]
pub enum SnapshotSaveError {
    #[error("GCS discovery catalog snapshot precondition failed (HTTP 412)")]
    PreconditionFailed,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// Validated bucket + object configuration for the GCS discovery catalog snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogSnapshotConfig {
    pub bucket: String,
    pub object: String,
}

impl CatalogSnapshotConfig {
    /// Validate and build a configuration from explicit bucket and object values.
    pub fn new(bucket: &str, object: &str) -> Result<Self> {
        let bucket = validate_bucket(bucket)
            .ok_or_else(|| anyhow::anyhow!("invalid discovery catalog GCS bucket name"))?;
        let object = validate_object(object)
            .ok_or_else(|| anyhow::anyhow!("invalid discovery catalog GCS object path"))?;
        Ok(Self { bucket, object })
    }

    /// Resolve configuration from `DISCOVERY_CATALOG_GCS_BUCKET` (required) and
    /// `DISCOVERY_CATALOG_GCS_OBJECT` (optional; defaults to
    /// [`DEFAULT_CATALOG_SNAPSHOT_OBJECT`]). Returns `None` if unconfigured or
    /// invalid (logging a warning on malformed input).
    pub fn from_env() -> Option<Self> {
        let bucket = std::env::var(DISCOVERY_CATALOG_GCS_BUCKET_ENV).ok();
        let object = std::env::var(DISCOVERY_CATALOG_GCS_OBJECT_ENV).ok();
        Self::from_values(bucket.as_deref(), object.as_deref())
    }

    /// Pure config parser used by [`Self::from_env`] and unit tests.
    pub fn from_values(bucket: Option<&str>, object: Option<&str>) -> Option<Self> {
        let raw_bucket = bucket.map(str::trim).filter(|s| !s.is_empty())?;
        let Some(valid_bucket) = validate_bucket(raw_bucket) else {
            tracing::warn!(
                env = DISCOVERY_CATALOG_GCS_BUCKET_ENV,
                "invalid GCS bucket name for discovery catalog snapshot; disabling snapshot store"
            );
            return None;
        };

        let raw_object = object
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_CATALOG_SNAPSHOT_OBJECT);
        let Some(valid_object) = validate_object(raw_object) else {
            tracing::warn!(
                env = DISCOVERY_CATALOG_GCS_OBJECT_ENV,
                "invalid GCS object path for discovery catalog snapshot; disabling snapshot store"
            );
            return None;
        };

        Some(Self {
            bucket: valid_bucket,
            object: valid_object,
        })
    }
}

/// Validate a GCS bucket name: non-empty trimmed, `[a-z0-9._-]` only, no `/`,
/// no `..`, not `.`.
pub fn validate_bucket(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_BUCKET_LEN
        || trimmed == "."
        || trimmed.contains("..")
    {
        return None;
    }
    if !trimmed
        .bytes()
        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-'))
    {
        return None;
    }
    Some(trimmed.to_string())
}

/// Validate a GCS object path: non-empty trimmed, no leading/trailing `/`,
/// no `..` or `.` segments, no empty segments, ASCII path chars only
/// (`[A-Za-z0-9._/-]`).
pub fn validate_object(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_OBJECT_LEN
        || trimmed.starts_with('/')
        || trimmed.ends_with('/')
        || trimmed.contains("..")
    {
        return None;
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'))
    {
        return None;
    }
    if trimmed
        .split('/')
        .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return None;
    }
    Some(trimmed.to_string())
}

/// Async storage abstraction for reading and writing the full discovery catalog
/// snapshot. Object-safe via `BoxFuture` so `DiscoveryState` can hold
/// `Option<Arc<dyn CatalogSnapshotStore>>`.
pub trait CatalogSnapshotStore: Send + Sync {
    /// Load the latest catalog snapshot and its GCS object generation. Returns
    /// `Ok(None)` when no snapshot exists yet (e.g. GCS `404 Not Found`), or
    /// `Err` on transport/decode/auth errors so callers can fall back cleanly.
    fn load(&self) -> BoxFuture<'_, Result<Option<LoadedSnapshot>>>;

    /// Persist a complete catalog snapshot atomically. When
    /// `if_generation_match` is `Some(gen)`, enforces optimistic CAS
    /// (`&ifGenerationMatch={gen}`, with `0` meaning create-only) and returns
    /// [`SnapshotSaveError::PreconditionFailed`] on HTTP `412`.
    fn save(
        &self,
        servers: Arc<Vec<EnrichedServer>>,
        refreshed_at: DateTime<Utc>,
        if_generation_match: Option<u64>,
    ) -> BoxFuture<'_, std::result::Result<(), SnapshotSaveError>>;
}

#[derive(Debug, Serialize, Deserialize)]
struct CatalogSnapshotEnvelope {
    version: u32,
    refreshed_at: DateTime<Utc>,
    servers: Vec<EnrichedServer>,
}

#[derive(Serialize)]
struct CatalogSnapshotEnvelopeRef<'a> {
    version: u32,
    refreshed_at: DateTime<Utc>,
    servers: &'a [EnrichedServer],
}

/// Writer wrapper that counts uncompressed bytes written and aborts cleanly
/// before exceeding `max_bytes`, preventing oversized snapshot writes.
struct BoundedCountingWriter<W> {
    inner: W,
    written: usize,
    max_bytes: usize,
}

impl<W> BoundedCountingWriter<W> {
    fn new(inner: W, max_bytes: usize) -> Self {
        Self {
            inner,
            written: 0,
            max_bytes,
        }
    }

    fn into_inner(self) -> W {
        self.inner
    }
}

impl<W: Write> Write for BoundedCountingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let next = self.written.saturating_add(buf.len());
        if next > self.max_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "discovery catalog snapshot uncompressed JSON exceeds {} bytes limit",
                    self.max_bytes
                ),
            ));
        }
        let n = self.inner.write(buf)?;
        self.written = self.written.saturating_add(n);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Streaming reader wrapper that enforces a hard upper bound on total
/// decompressed bytes without buffering the entire JSON payload in RAM.
struct BoundedCountingReader<R> {
    inner: R,
    read_bytes: usize,
    max_bytes: usize,
}

impl<R> BoundedCountingReader<R> {
    fn new(inner: R, max_bytes: usize) -> Self {
        Self {
            inner,
            read_bytes: 0,
            max_bytes,
        }
    }
}

impl<R: Read> Read for BoundedCountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n == 0 {
            return Ok(0);
        }
        let next = self.read_bytes.saturating_add(n);
        if next > self.max_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "discovery catalog snapshot exceeds decompressed size limit ({} bytes)",
                    self.max_bytes
                ),
            ));
        }
        self.read_bytes = next;
        Ok(n)
    }
}

/// Serialize and gzip-compress a catalog snapshot directly into a compressed
/// byte buffer using `Compression::fast()` (level 1), streaming JSON into
/// `GzEncoder` so we never allocate a full uncompressed JSON copy in RAM.
#[cfg(test)]
pub fn encode_snapshot_gzip(
    servers: &[EnrichedServer],
    refreshed_at: DateTime<Utc>,
) -> Result<Vec<u8>> {
    encode_snapshot_gzip_with_limits(
        servers,
        refreshed_at,
        MAX_COMPRESSED_BYTES,
        MAX_DECOMPRESSED_BYTES,
    )
}

fn encode_snapshot_gzip_with_limits(
    servers: &[EnrichedServer],
    refreshed_at: DateTime<Utc>,
    max_compressed_bytes: usize,
    max_decompressed_bytes: usize,
) -> Result<Vec<u8>> {
    let envelope = CatalogSnapshotEnvelopeRef {
        version: SNAPSHOT_VERSION,
        refreshed_at,
        servers,
    };
    let encoder = GzEncoder::new(Vec::new(), Compression::fast());
    let mut bounded = BoundedCountingWriter::new(encoder, max_decompressed_bytes);
    serde_json::to_writer(&mut bounded, &envelope)
        .context("serialize discovery catalog snapshot JSON into gzip stream")?;
    let compressed = bounded
        .into_inner()
        .finish()
        .context("finish discovery catalog snapshot gzip stream")?;
    if compressed.len() > max_compressed_bytes {
        anyhow::bail!(
            "discovery catalog snapshot compressed size ({} bytes) exceeds limit ({max_compressed_bytes} bytes)",
            compressed.len()
        );
    }
    Ok(compressed)
}

/// Stream-decompress and deserialize a gzipped catalog snapshot through an
/// 8 KiB `BufReader`, enforcing a strict upper bound on total decompressed
/// bytes and rejecting unsupported envelope versions.
#[cfg(test)]
pub fn decode_snapshot_gzip(compressed: &[u8]) -> Result<(Vec<EnrichedServer>, DateTime<Utc>)> {
    decode_snapshot_gzip_with_limit(compressed, MAX_DECOMPRESSED_BYTES)
}

pub fn decode_snapshot_gzip_with_limit(
    compressed: &[u8],
    max_decompressed_bytes: usize,
) -> Result<(Vec<EnrichedServer>, DateTime<Utc>)> {
    let decoder = GzDecoder::new(compressed);
    let bounded = BoundedCountingReader::new(decoder, max_decompressed_bytes);
    let reader = BufReader::new(bounded);
    let envelope: CatalogSnapshotEnvelope = serde_json::from_reader(reader)
        .context("decompress and deserialize discovery catalog snapshot JSON")?;
    if envelope.version != SNAPSHOT_VERSION {
        anyhow::bail!(
            "unsupported discovery catalog snapshot version {} (expected {})",
            envelope.version,
            SNAPSHOT_VERSION
        );
    }
    Ok((envelope.servers, envelope.refreshed_at))
}

#[derive(Clone)]
struct CachedToken {
    token: String,
    expires_at: Instant,
}

impl fmt::Debug for CachedToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CachedToken")
            .field("token", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

#[derive(Deserialize)]
struct MetadataTokenResponse {
    access_token: String,
    #[serde(default)]
    expires_in: Option<u64>,
}

/// Private GCS implementation of [`CatalogSnapshotStore`] authenticated via
/// the Cloud Run metadata server's default service-account OAuth token.
pub struct GcsCatalogSnapshotStore {
    config: CatalogSnapshotConfig,
    http: reqwest::Client,
    metadata_base_url: String,
    storage_base_url: String,
    token_cache: Mutex<Option<CachedToken>>,
    max_compressed_bytes: usize,
    max_decompressed_bytes: usize,
}

impl GcsCatalogSnapshotStore {
    /// Construct a production GCS snapshot store targeting the standard Cloud
    /// Run metadata server and Google Cloud Storage JSON API endpoints.
    pub fn new(config: CatalogSnapshotConfig) -> Result<Self> {
        Self::build(
            config,
            DEFAULT_METADATA_BASE_URL.to_string(),
            DEFAULT_STORAGE_BASE_URL.to_string(),
        )
    }

    /// Test constructor allowing local mock HTTP servers for metadata and GCS.
    #[cfg(test)]
    pub fn with_base_urls(
        config: CatalogSnapshotConfig,
        metadata_base_url: impl Into<String>,
        storage_base_url: impl Into<String>,
    ) -> Result<Self> {
        Self::build(config, metadata_base_url.into(), storage_base_url.into())
    }

    #[cfg(test)]
    pub fn with_size_limits(
        mut self,
        max_compressed_bytes: usize,
        max_decompressed_bytes: usize,
    ) -> Self {
        self.max_compressed_bytes = max_compressed_bytes;
        self.max_decompressed_bytes = max_decompressed_bytes;
        self
    }

    fn build(
        config: CatalogSnapshotConfig,
        metadata_base_url: String,
        storage_base_url: String,
    ) -> Result<Self> {
        // Re-validate bucket and object defensively in case a caller built
        // CatalogSnapshotConfig via struct literal.
        let validated = CatalogSnapshotConfig::new(&config.bucket, &config.object)?;
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .context("build GCS snapshot HTTP client")?;
        Ok(Self {
            config: validated,
            http,
            metadata_base_url: metadata_base_url.trim_end_matches('/').to_string(),
            storage_base_url: storage_base_url.trim_end_matches('/').to_string(),
            token_cache: Mutex::new(None),
            max_compressed_bytes: MAX_COMPRESSED_BYTES,
            max_decompressed_bytes: MAX_DECOMPRESSED_BYTES,
        })
    }

    fn read_url(&self) -> String {
        let encoded_object = urlencoding::encode(&self.config.object);
        format!(
            "{}/storage/v1/b/{}/o/{}?alt=media",
            self.storage_base_url, self.config.bucket, encoded_object
        )
    }

    fn write_url(&self, if_generation_match: Option<u64>) -> String {
        let encoded_object = urlencoding::encode(&self.config.object);
        match if_generation_match {
            Some(gen) => format!(
                "{}/upload/storage/v1/b/{}/o?uploadType=media&name={}&ifGenerationMatch={}",
                self.storage_base_url, self.config.bucket, encoded_object, gen
            ),
            None => format!(
                "{}/upload/storage/v1/b/{}/o?uploadType=media&name={}",
                self.storage_base_url, self.config.bucket, encoded_object
            ),
        }
    }

    /// Clear the cached bearer token only if it still matches `failed_token`
    /// so a slow caller encountering a 401 never evicts a fresher token
    /// already populated by a concurrent caller.
    async fn invalidate_cached_token_if(&self, failed_token: &str) {
        let mut guard = self.token_cache.lock().await;
        if guard
            .as_ref()
            .is_some_and(|cached| cached.token == failed_token)
        {
            *guard = None;
        }
    }

    /// Fetch an OAuth bearer token from the Cloud Run metadata server, caching
    /// it in memory until `expires_in - 60s`. Never logs tokens or raw bodies.
    async fn access_token(&self) -> Result<String> {
        let mut guard = self.token_cache.lock().await;
        if let Some(cached) = guard.as_ref() {
            if Instant::now() < cached.expires_at {
                return Ok(cached.token.clone());
            }
        }

        let token_url = format!("{}{METADATA_TOKEN_PATH}", self.metadata_base_url);
        let resp = self
            .http
            .get(&token_url)
            .header("Metadata-Flavor", "Google")
            .header("Connection", "close")
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .context("GCP metadata server unreachable")?;

        let status = resp.status();
        if !status.is_success() {
            anyhow::bail!(
                "GCP metadata token request failed with HTTP {}",
                status.as_u16()
            );
        }

        let parsed: MetadataTokenResponse =
            crate::read_response_json_capped(resp, MAX_TOKEN_RESPONSE_BYTES)
                .await
                .context("parse GCP metadata token response")?;
        let token = parsed.access_token.trim().to_string();
        if token.is_empty() {
            anyhow::bail!("GCP metadata server returned empty access token");
        }

        let expires_in = parsed.expires_in.unwrap_or(3600);
        let ttl_secs = expires_in.saturating_sub(TOKEN_REFRESH_MARGIN_SECS);
        if ttl_secs > 0 {
            match Instant::now().checked_add(Duration::from_secs(ttl_secs)) {
                Some(expires_at) => {
                    *guard = Some(CachedToken {
                        token: token.clone(),
                        expires_at,
                    });
                }
                None => {
                    *guard = None;
                }
            }
        } else {
            *guard = None;
        }
        Ok(token)
    }

    async fn load_impl(&self) -> Result<Option<LoadedSnapshot>> {
        let url = self.read_url();
        for attempt in 0..2u8 {
            let token = self.access_token().await?;
            let resp = self
                .http
                .get(&url)
                .bearer_auth(&token)
                .send()
                .await
                .context("GCS discovery catalog snapshot GET failed")?;

            let status = resp.status();
            if status == reqwest::StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if status == reqwest::StatusCode::UNAUTHORIZED {
                self.invalidate_cached_token_if(&token).await;
                if attempt == 0 {
                    continue;
                }
                anyhow::bail!("GCS discovery catalog snapshot GET returned HTTP 401");
            }
            if !status.is_success() {
                anyhow::bail!(
                    "GCS discovery catalog snapshot GET returned HTTP {}",
                    status.as_u16()
                );
            }

            let generation = resp
                .headers()
                .get("x-goog-generation")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().parse::<u64>().ok());

            let compressed = crate::read_response_bytes_capped(resp, self.max_compressed_bytes)
                .await
                .context("read GCS discovery catalog snapshot response body")?;
            let max_decompressed = self.max_decompressed_bytes;
            let (servers, refreshed_at) = tokio::task::spawn_blocking(move || {
                decode_snapshot_gzip_with_limit(&compressed, max_decompressed)
            })
            .await
            .context("discovery catalog snapshot decode task panicked")??;
            return Ok(Some(LoadedSnapshot {
                servers,
                refreshed_at,
                generation,
            }));
        }
        unreachable!("load_impl retry loop always returns on attempt 1")
    }

    async fn save_impl(
        &self,
        servers: Arc<Vec<EnrichedServer>>,
        refreshed_at: DateTime<Utc>,
        if_generation_match: Option<u64>,
    ) -> std::result::Result<(), SnapshotSaveError> {
        let max_compressed = self.max_compressed_bytes;
        let max_decompressed = self.max_decompressed_bytes;
        let compressed = tokio::task::spawn_blocking(move || {
            encode_snapshot_gzip_with_limits(
                &servers,
                refreshed_at,
                max_compressed,
                max_decompressed,
            )
        })
        .await
        .context("discovery catalog snapshot encode task panicked")
        .map_err(SnapshotSaveError::Other)?
        .map_err(SnapshotSaveError::Other)?;

        let payload = Bytes::from(compressed);
        let url = self.write_url(if_generation_match);
        for attempt in 0..2u8 {
            let token = self
                .access_token()
                .await
                .map_err(SnapshotSaveError::Other)?;
            let resp = self
                .http
                .post(&url)
                .bearer_auth(&token)
                .header(reqwest::header::CONTENT_TYPE, "application/gzip")
                .body(payload.clone())
                .send()
                .await
                .context("GCS discovery catalog snapshot POST failed")
                .map_err(SnapshotSaveError::Other)?;

            let status = resp.status();
            if status == reqwest::StatusCode::PRECONDITION_FAILED {
                return Err(SnapshotSaveError::PreconditionFailed);
            }
            if status == reqwest::StatusCode::UNAUTHORIZED {
                self.invalidate_cached_token_if(&token).await;
                if attempt == 0 {
                    continue;
                }
                return Err(SnapshotSaveError::Other(anyhow::anyhow!(
                    "GCS discovery catalog snapshot POST returned HTTP 401"
                )));
            }
            if !status.is_success() {
                return Err(SnapshotSaveError::Other(anyhow::anyhow!(
                    "GCS discovery catalog snapshot POST returned HTTP {}",
                    status.as_u16()
                )));
            }
            return Ok(());
        }
        unreachable!("save_impl retry loop always returns on attempt 1")
    }
}

impl CatalogSnapshotStore for GcsCatalogSnapshotStore {
    fn load(&self) -> BoxFuture<'_, Result<Option<LoadedSnapshot>>> {
        Box::pin(self.load_impl())
    }

    fn save(
        &self,
        servers: Arc<Vec<EnrichedServer>>,
        refreshed_at: DateTime<Utc>,
        if_generation_match: Option<u64>,
    ) -> BoxFuture<'_, std::result::Result<(), SnapshotSaveError>> {
        Box::pin(self.save_impl(servers, refreshed_at, if_generation_match))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::models::{
        CashFlowDirection, Category, Layer1Classification, ValueToSwarm,
    };
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn sample_server(name: &str) -> EnrichedServer {
        let ts = DateTime::parse_from_rfc3339("2026-12-30T12:00:00Z")
            .expect("valid timestamp")
            .with_timezone(&Utc);
        EnrichedServer {
            name: name.to_string(),
            title: Some(format!("Title for {name}")),
            description: Some("Sample MCP server description".to_string()),
            endpoint: Some("https://example.com/mcp".to_string()),
            transport: Some("streamable-http".to_string()),
            npm_package: Some("@example/mcp".to_string()),
            github_repo: Some("https://github.com/example/mcp".to_string()),
            sources: vec!["official".to_string()],
            source_count: 1,
            upstream_quality_score: Some(0.85),
            upstream_visitors_estimate: Some(1200),
            classification: Layer1Classification {
                category: Some(Category::Bounty),
                cash_flow_direction: Some(CashFlowDirection::EarnsForAgent),
                currencies: vec!["USDC".to_string()],
                value_to_swarm: Some(ValueToSwarm::AggregateListing),
                confident: true,
                matched_signals: vec!["bounty".to_string()],
            },
            layer2_classification: None,
            layer3_analysis: None,
            first_seen_at: ts,
            last_seen_at: ts,
        }
    }

    fn make_valid_json_gzip_bomb(padding_bytes: usize) -> Vec<u8> {
        let mut json = String::from(
            r#"{"version":1,"refreshed_at":"2026-12-30T00:00:00Z","servers":[{"name":""#,
        );
        json.push_str(&"A".repeat(padding_bytes));
        json.push_str(r#""}]}"#);
        let mut enc = GzEncoder::new(Vec::new(), Compression::best());
        enc.write_all(json.as_bytes()).expect("write bomb JSON");
        enc.finish().expect("finish bomb gzip")
    }

    #[test]
    fn cached_token_debug_redacts_secret() {
        let cached = CachedToken {
            token: "ya29.super-secret-oauth-token".to_string(),
            expires_at: Instant::now(),
        };
        let rendered = format!("{cached:?}");
        assert!(rendered.contains("[REDACTED]"), "{rendered}");
        assert!(
            !rendered.contains("ya29.super-secret-oauth-token"),
            "CachedToken Debug must never expose bearer token: {rendered}"
        );
    }

    #[test]
    fn bucket_and_object_validation_enforces_strict_allowlist() {
        // Valid bucket + default object.
        let cfg = CatalogSnapshotConfig::from_values(Some("  swarm-tips_prod.bucket-1  "), None)
            .expect("valid bucket with default object");
        assert_eq!(cfg.bucket, "swarm-tips_prod.bucket-1");
        assert_eq!(cfg.object, DEFAULT_CATALOG_SNAPSHOT_OBJECT);

        // Blank object falls back to default.
        let cfg_blank_obj =
            CatalogSnapshotConfig::from_values(Some("my-bucket"), Some("   ")).expect("valid");
        assert_eq!(cfg_blank_obj.object, DEFAULT_CATALOG_SNAPSHOT_OBJECT);

        // Custom valid nested object path.
        let cfg_custom = CatalogSnapshotConfig::from_values(
            Some("my-bucket"),
            Some("v1/discovery/catalog-prod.json.gz"),
        )
        .expect("valid custom object");
        assert_eq!(cfg_custom.object, "v1/discovery/catalog-prod.json.gz");

        // Unset or empty bucket disables snapshot store.
        assert!(CatalogSnapshotConfig::from_values(None, None).is_none());
        assert!(CatalogSnapshotConfig::from_values(Some("   "), None).is_none());

        // Invalid bucket names rejected.
        for bad_bucket in [
            "UpperCase",
            "bucket/path",
            "bucket..name",
            ".",
            "..",
            "bucket?x=1",
            "bucket#frag",
            "bucket name",
            "bucket%2fother",
        ] {
            assert!(
                validate_bucket(bad_bucket).is_none(),
                "bucket {bad_bucket:?} must be rejected"
            );
            assert!(
                CatalogSnapshotConfig::from_values(Some(bad_bucket), None).is_none(),
                "config with bad bucket {bad_bucket:?} must return None"
            );
        }

        // Invalid object paths rejected (and fail closed rather than using default).
        for bad_object in [
            "/leading/slash.json.gz",
            "trailing/slash/",
            "../escape.json.gz",
            "discovery/../escape.json.gz",
            "discovery/./dot.json.gz",
            "discovery//double.json.gz",
            "discovery/file?alt=media",
            "discovery/file#frag",
            "discovery/file with spaces.json.gz",
            "discovery/file%2Fencoded.json.gz",
            "discovery/café.json.gz",
        ] {
            assert!(
                validate_object(bad_object).is_none(),
                "object {bad_object:?} must be rejected"
            );
            assert!(
                CatalogSnapshotConfig::from_values(Some("valid-bucket"), Some(bad_object))
                    .is_none(),
                "config with bad object {bad_object:?} must fail closed"
            );
        }
    }

    #[test]
    fn gzip_snapshot_round_trip_and_version_and_streaming_decompression_cap_checks() {
        let refreshed_at = DateTime::parse_from_rfc3339("2026-12-30T18:30:00Z")
            .expect("valid timestamp")
            .with_timezone(&Utc);
        let servers = vec![sample_server("io.example/a"), sample_server("io.example/b")];

        // 1. Round-trip preserves servers and refreshed_at.
        let gz = encode_snapshot_gzip(&servers, refreshed_at).expect("encode gzip");
        assert!(
            gz.len() >= 2 && gz[0] == 0x1f && gz[1] == 0x8b,
            "gzip magic"
        );
        let (decoded, decoded_ts) = decode_snapshot_gzip(&gz).expect("decode gzip");
        assert_eq!(decoded_ts, refreshed_at);
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].name, "io.example/a");
        assert_eq!(decoded[1].name, "io.example/b");

        // 2. Unsupported version != 1 is rejected.
        let bad_version_json = serde_json::json!({
            "version": 2,
            "refreshed_at": refreshed_at,
            "servers": [],
        });
        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        serde_json::to_writer(&mut enc, &bad_version_json).expect("write v2");
        let v2_gz = enc.finish().expect("finish v2");
        let err = decode_snapshot_gzip(&v2_gz).expect_err("version 2 must fail");
        assert!(
            err.to_string().contains("unsupported"),
            "unexpected error: {err}"
        );

        // 3. Streaming decompressed size cap rejects valid-JSON gzip bombs mid-stream.
        let bomb_gz = make_valid_json_gzip_bomb(256 * 1024);
        assert!(
            bomb_gz.len() < 4096,
            "gzip bomb should be tiny compressed ({} bytes)",
            bomb_gz.len()
        );
        let bomb_err = decode_snapshot_gzip_with_limit(&bomb_gz, 8 * 1024)
            .expect_err("gzip bomb exceeding decompressed limit must fail");
        let bomb_chain = format!("{bomb_err:#}");
        assert!(
            bomb_chain.contains("decompressed size limit"),
            "expected streaming decompressed size limit error, got: {bomb_chain}"
        );

        // 4. Verify production size cap constants match spec.
        assert_eq!(MAX_COMPRESSED_BYTES, 32 * 1024 * 1024);
        assert_eq!(MAX_DECOMPRESSED_BYTES, 192 * 1024 * 1024);
    }

    #[tokio::test]
    async fn gcs_store_fetches_and_caches_token_handles_404_cas_upload_download_and_generation() {
        let metadata_mock = MockServer::start().await;
        let storage_mock = MockServer::start().await;

        // Metadata token endpoint must be called EXACTLY ONCE across 4 GCS
        // requests because the token is cached until expires_in - 60s.
        Mock::given(method("GET"))
            .and(path(METADATA_TOKEN_PATH))
            .and(header("Metadata-Flavor", "Google"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "ya29.test-secret-token",
                "expires_in": 3600,
                "token_type": "Bearer"
            })))
            .expect(1)
            .mount(&metadata_mock)
            .await;

        let config =
            CatalogSnapshotConfig::new("swarm-test-bucket", DEFAULT_CATALOG_SNAPSHOT_OBJECT)
                .expect("valid config");
        let store = GcsCatalogSnapshotStore::with_base_urls(
            config,
            metadata_mock.uri(),
            storage_mock.uri(),
        )
        .expect("build store");

        let refreshed_at = DateTime::parse_from_rfc3339("2026-12-30T20:00:00Z")
            .expect("valid timestamp")
            .with_timezone(&Utc);
        let servers = Arc::new(vec![sample_server("io.github.corsur/swarm-tips")]);
        let expected_gz = encode_snapshot_gzip(&servers, refreshed_at).expect("encode");

        // 1. First GET returns 404 -> Ok(None).
        Mock::given(method("GET"))
            .and(path(
                "/storage/v1/b/swarm-test-bucket/o/discovery%2Fmcp-servers-catalog.json.gz",
            ))
            .and(query_param("alt", "media"))
            .and(header("Authorization", "Bearer ya29.test-secret-token"))
            .respond_with(ResponseTemplate::new(404).set_body_string("No such object"))
            .up_to_n_times(1)
            .expect(1)
            .mount(&storage_mock)
            .await;

        let first = store.load().await.expect("404 must return Ok(None)");
        assert!(first.is_none());

        // 2. POST upload sends Authorization: Bearer ..., Content-Type: application/gzip,
        //    percent-encoded name query parameter, and ifGenerationMatch=0.
        Mock::given(method("POST"))
            .and(path("/upload/storage/v1/b/swarm-test-bucket/o"))
            .and(query_param("uploadType", "media"))
            .and(query_param("name", DEFAULT_CATALOG_SNAPSHOT_OBJECT))
            .and(query_param("ifGenerationMatch", "0"))
            .and(header("Authorization", "Bearer ya29.test-secret-token"))
            .and(header("Content-Type", "application/gzip"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "name": DEFAULT_CATALOG_SNAPSHOT_OBJECT,
                "generation": "1700000001"
            })))
            .expect(1)
            .mount(&storage_mock)
            .await;

        store
            .save(Arc::clone(&servers), refreshed_at, Some(0))
            .await
            .expect("create-only upload succeeds");

        // Verify the uploaded body decodes back identically and query was percent-encoded.
        let reqs = storage_mock.received_requests().await.expect("requests");
        let upload_req = reqs
            .iter()
            .find(|r| r.method.as_str() == "POST")
            .expect("POST request captured");
        assert!(
            upload_req
                .url
                .query()
                .unwrap_or_default()
                .contains("name=discovery%2Fmcp-servers-catalog.json.gz&ifGenerationMatch=0"),
            "object name must be percent-encoded with ifGenerationMatch in upload query: {:?}",
            upload_req.url.query()
        );
        let (uploaded_servers, uploaded_ts) =
            decode_snapshot_gzip(&upload_req.body).expect("uploaded body is valid snapshot");
        assert_eq!(uploaded_ts, refreshed_at);
        assert_eq!(uploaded_servers.len(), 1);
        assert_eq!(uploaded_servers[0].name, "io.github.corsur/swarm-tips");

        // 3. Subsequent GET returns 200 with gzipped snapshot + x-goog-generation header.
        Mock::given(method("GET"))
            .and(path(
                "/storage/v1/b/swarm-test-bucket/o/discovery%2Fmcp-servers-catalog.json.gz",
            ))
            .and(query_param("alt", "media"))
            .and(header("Authorization", "Bearer ya29.test-secret-token"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Content-Type", "application/gzip")
                    .insert_header("x-goog-generation", "1700000001")
                    .set_body_bytes(expected_gz),
            )
            .expect(1)
            .mount(&storage_mock)
            .await;

        let loaded = store
            .load()
            .await
            .expect("GET 200 succeeds")
            .expect("snapshot present");
        assert_eq!(loaded.refreshed_at, refreshed_at);
        assert_eq!(loaded.generation, Some(1_700_000_001));
        assert_eq!(loaded.servers.len(), 1);
        assert_eq!(loaded.servers[0].name, "io.github.corsur/swarm-tips");

        // 4. POST with stale generation gets 412 -> SnapshotSaveError::PreconditionFailed.
        Mock::given(method("POST"))
            .and(path("/upload/storage/v1/b/swarm-test-bucket/o"))
            .and(query_param("ifGenerationMatch", "1700000001"))
            .respond_with(ResponseTemplate::new(412).set_body_string("Precondition Failed"))
            .expect(1)
            .mount(&storage_mock)
            .await;

        let conflict = store
            .save(servers, refreshed_at, Some(1_700_000_001))
            .await
            .expect_err("412 must return PreconditionFailed");
        assert!(
            matches!(conflict, SnapshotSaveError::PreconditionFailed),
            "expected PreconditionFailed, got: {conflict:?}"
        );
    }

    #[tokio::test]
    async fn gcs_store_enforces_no_redirect_size_caps_and_never_leaks_error_bodies_or_tokens() {
        let metadata_mock = MockServer::start().await;
        let storage_mock = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path(METADATA_TOKEN_PATH))
            .and(header("Metadata-Flavor", "Google"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "ya29.super-secret-bearer",
                "expires_in": 3600
            })))
            .mount(&metadata_mock)
            .await;

        // 1. 302 redirect is refused (never followed).
        Mock::given(method("GET"))
            .and(path("/storage/v1/b/b1/o/redir.json.gz"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("Location", format!("{}/evil", storage_mock.uri()))
                    .set_body_string("SENSITIVE_REDIRECT_BODY"),
            )
            .mount(&storage_mock)
            .await;

        let redir_store = GcsCatalogSnapshotStore::with_base_urls(
            CatalogSnapshotConfig::new("b1", "redir.json.gz").expect("cfg"),
            metadata_mock.uri(),
            storage_mock.uri(),
        )
        .expect("store");
        let err = redir_store.load().await.expect_err("302 must fail");
        let msg = format!("{err:#}");
        assert!(msg.contains("302"), "{msg}");
        assert!(!msg.contains("SENSITIVE_REDIRECT_BODY"), "{msg}");
        assert!(!msg.contains("ya29.super-secret-bearer"), "{msg}");

        // 2. 500 error body is never leaked in error text.
        Mock::given(method("GET"))
            .and(path("/storage/v1/b/b1/o/err.json.gz"))
            .respond_with(ResponseTemplate::new(500).set_body_string("INTERNAL_SECRET_TRACEBACK"))
            .mount(&storage_mock)
            .await;

        let err_store = GcsCatalogSnapshotStore::with_base_urls(
            CatalogSnapshotConfig::new("b1", "err.json.gz").expect("cfg"),
            metadata_mock.uri(),
            storage_mock.uri(),
        )
        .expect("store");
        let err = err_store.load().await.expect_err("500 must fail");
        let msg = format!("{err:#}");
        assert!(msg.contains("500"), "{msg}");
        assert!(!msg.contains("INTERNAL_SECRET_TRACEBACK"), "{msg}");
        assert!(!msg.contains("ya29.super-secret-bearer"), "{msg}");

        // 3. Compressed download exceeding cap is rejected before buffering.
        Mock::given(method("GET"))
            .and(path("/storage/v1/b/b1/o/huge-gz.json.gz"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; 4096]))
            .mount(&storage_mock)
            .await;

        let capped_store = GcsCatalogSnapshotStore::with_base_urls(
            CatalogSnapshotConfig::new("b1", "huge-gz.json.gz").expect("cfg"),
            metadata_mock.uri(),
            storage_mock.uri(),
        )
        .expect("store")
        .with_size_limits(1024, 4096);
        let err = capped_store
            .load()
            .await
            .expect_err("oversized compressed body must fail");
        assert!(
            format!("{err:#}").contains("exceeds"),
            "expected cap error, got: {err:#}"
        );

        // 4. Valid-JSON gzip bomb exceeding streaming decompressed cap is rejected.
        let bomb_gz = make_valid_json_gzip_bomb(64 * 1024);
        Mock::given(method("GET"))
            .and(path("/storage/v1/b/b1/o/bomb.json.gz"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bomb_gz))
            .mount(&storage_mock)
            .await;

        let bomb_store = GcsCatalogSnapshotStore::with_base_urls(
            CatalogSnapshotConfig::new("b1", "bomb.json.gz").expect("cfg"),
            metadata_mock.uri(),
            storage_mock.uri(),
        )
        .expect("store")
        .with_size_limits(32 * 1024, 4096);
        let err = bomb_store
            .load()
            .await
            .expect_err("gzip bomb must fail decompressed cap");
        assert!(
            format!("{err:#}").contains("decompressed size limit"),
            "expected decompressed limit error, got: {err:#}"
        );

        // 5. Unreachable metadata server fails cleanly with Err (no panic).
        let offline_store = GcsCatalogSnapshotStore::with_base_urls(
            CatalogSnapshotConfig::new("b1", "any.json.gz").expect("cfg"),
            "http://127.0.0.1:9",
            storage_mock.uri(),
        )
        .expect("store");
        let err = offline_store
            .load()
            .await
            .expect_err("unreachable metadata server must return Err");
        assert!(format!("{err:#}").contains("metadata"), "{err:#}");
    }

    #[tokio::test]
    async fn gcs_store_retries_once_on_401_and_guards_token_invalidation_against_races() {
        let metadata_mock = MockServer::start().await;
        let storage_mock = MockServer::start().await;

        // First metadata call returns stale token, second returns fresh token.
        Mock::given(method("GET"))
            .and(path(METADATA_TOKEN_PATH))
            .and(header("Metadata-Flavor", "Google"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "tok-stale",
                "expires_in": 3600
            })))
            .up_to_n_times(1)
            .expect(1)
            .mount(&metadata_mock)
            .await;
        Mock::given(method("GET"))
            .and(path(METADATA_TOKEN_PATH))
            .and(header("Metadata-Flavor", "Google"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "tok-fresh",
                "expires_in": 3600
            })))
            .expect(1)
            .mount(&metadata_mock)
            .await;

        // GET with tok-stale returns 401 -> store automatically refreshes and retries ONCE.
        Mock::given(method("GET"))
            .and(path("/storage/v1/b/b1/o/cat.json.gz"))
            .and(header("Authorization", "Bearer tok-stale"))
            .respond_with(ResponseTemplate::new(401).set_body_string("expired"))
            .expect(1)
            .mount(&storage_mock)
            .await;
        Mock::given(method("GET"))
            .and(path("/storage/v1/b/b1/o/cat.json.gz"))
            .and(header("Authorization", "Bearer tok-fresh"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&storage_mock)
            .await;

        let store = GcsCatalogSnapshotStore::with_base_urls(
            CatalogSnapshotConfig::new("b1", "cat.json.gz").expect("cfg"),
            metadata_mock.uri(),
            storage_mock.uri(),
        )
        .expect("store");

        // Single call transparently recovers from 401 via 1 token refresh + retry!
        let loaded = store
            .load()
            .await
            .expect("single 401 retry must recover and return Ok(None) on 404");
        assert!(loaded.is_none());

        // Race-safe invalidation: evicting an older token must NOT wipe the newer `tok-fresh`.
        store.invalidate_cached_token_if("tok-stale").await;
        assert_eq!(
            store
                .token_cache
                .lock()
                .await
                .as_ref()
                .map(|c| c.token.as_str()),
            Some("tok-fresh"),
            "invalidating a different token must preserve the newer cached token"
        );

        // Save also retries once on 401 and fails closed if retry ALSO returns 401.
        let metadata_fail = MockServer::start().await;
        let storage_fail = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(METADATA_TOKEN_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "tok-always-bad",
                "expires_in": 3600
            })))
            .expect(2)
            .mount(&metadata_fail)
            .await;
        Mock::given(method("POST"))
            .and(path("/upload/storage/v1/b/b1/o"))
            .respond_with(ResponseTemplate::new(401))
            .expect(2)
            .mount(&storage_fail)
            .await;

        let fail_store = GcsCatalogSnapshotStore::with_base_urls(
            CatalogSnapshotConfig::new("b1", "cat.json.gz").expect("cfg"),
            metadata_fail.uri(),
            storage_fail.uri(),
        )
        .expect("store");
        let err = fail_store
            .save(Arc::new(vec![sample_server("a/1")]), Utc::now(), Some(0))
            .await
            .expect_err("persistent 401 must fail closed after 1 retry");
        assert!(err.to_string().contains("401"), "{err}");
    }
}
