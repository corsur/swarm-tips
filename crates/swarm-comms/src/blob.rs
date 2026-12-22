//! Ephemeral binary blob storage for Universal Neuralese `.safetensors` packets.
//!
//! Mirrors the zero-static-key GCP metadata OAuth + GCS Resumable Upload pattern
//! in `shillbot-api/src/services/lean_uploads.rs`:
//! - Uploads go directly from the agent to GCS via a length-locked Resumable
//!   Upload Session URI (never hitting `combined-api`'s 1 MiB body limit).
//! - Server-side validation reads ONLY `Range: bytes=0-65535` to verify valid
//!   `safetensors` framing without buffering full blobs.
//! - Downloads stream directly from GCS (`<= 4 MiB`, bounded semaphore) after
//!   verifying room/recipient authorization — zero `serviceAccountTokenCreator`
//!   privilege escalation needed.

use bytes::Bytes;
use futures_util::future::BoxFuture;
use futures_util::Stream;
use std::pin::Pin;
use std::time::Duration;
use thiserror::Error;

const DEFAULT_GCS_BASE_URL: &str = "https://storage.googleapis.com";
const GCP_METADATA_TOKEN_URL: &str =
    "http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/token";

#[derive(Debug, Error)]
pub enum BlobError {
    #[error("latent blob storage unavailable: {0}")]
    Unavailable(String),
    #[error("latent blob not found: {0}")]
    NotFound(String),
    #[error("latent blob storage error: {0}")]
    Internal(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobHeadMeta {
    pub size_bytes: u64,
    pub content_type: Option<String>,
}

/// Result of a single streaming read over a staged `.safetensors` object:
/// verifies full-object SHA-256 and exact byte length while retaining only the
/// first `<= 64 KiB` header prefix in memory (`O(64 KiB)` RAM).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobInspection {
    pub size_bytes: u64,
    pub sha256_hex: String,
    pub prefix: Vec<u8>,
}

pub type BlobStream = Pin<Box<dyn Stream<Item = Result<Bytes, BlobError>> + Send>>;

pub trait LatentBlobStorage: Send + Sync {
    fn bucket(&self) -> &str;

    fn is_configured(&self) -> bool {
        true
    }

    fn initiate_resumable_upload<'a>(
        &'a self,
        object_name: &'a str,
        content_length: u64,
        content_type: &'a str,
    ) -> BoxFuture<'a, Result<String, BlobError>>;

    fn head_object<'a>(
        &'a self,
        object_name: &'a str,
    ) -> BoxFuture<'a, Result<Option<BlobHeadMeta>, BlobError>>;

    fn read_prefix_range<'a>(
        &'a self,
        object_name: &'a str,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Vec<u8>, BlobError>>;

    fn stream_object<'a>(
        &'a self,
        object_name: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<(u64, BlobStream), BlobError>>;

    /// Stream an uploaded object once (`<= max_bytes`) to compute its exact
    /// byte length and lowercase hex SHA-256 while capturing only the first
    /// `prefix_bytes` for `safetensors` header verification.
    fn inspect_object<'a>(
        &'a self,
        object_name: &'a str,
        max_bytes: u64,
        prefix_bytes: usize,
    ) -> BoxFuture<'a, Result<BlobInspection, BlobError>> {
        Box::pin(async move {
            use futures_util::TryStreamExt;
            use sha2::{Digest, Sha256};

            let (_declared_len, mut stream) = self.stream_object(object_name, max_bytes).await?;
            let mut hasher = Sha256::new();
            let mut prefix = Vec::with_capacity(prefix_bytes.min(65_536));
            let mut total: u64 = 0;

            while let Some(chunk) = stream.try_next().await? {
                total = total.saturating_add(chunk.len() as u64);
                if total > max_bytes {
                    return Err(BlobError::Internal(format!(
                        "streamed GCS object exceeded max_bytes ({max_bytes} B)"
                    )));
                }
                hasher.update(&chunk);
                if prefix.len() < prefix_bytes {
                    let take = (prefix_bytes - prefix.len()).min(chunk.len());
                    prefix.extend_from_slice(&chunk[..take]);
                }
            }

            Ok(BlobInspection {
                size_bytes: total,
                sha256_hex: hex::encode(hasher.finalize()),
                prefix,
            })
        })
    }
}

/// Fail-closed fallback when `LATENT_PACKETS_BUCKET` is unset (`peer_direct`
/// still works cleanly with zero cloud storage configured).
#[derive(Debug, Default, Clone, Copy)]
pub struct DisabledLatentBlobStorage;

impl DisabledLatentBlobStorage {
    fn unavailable() -> BlobError {
        BlobError::Unavailable(
            "LATENT_PACKETS_BUCKET is not configured; gcs_ephemeral latent relay is unavailable (use peer_direct)"
                .to_string(),
        )
    }
}

impl LatentBlobStorage for DisabledLatentBlobStorage {
    fn bucket(&self) -> &str {
        ""
    }

    fn is_configured(&self) -> bool {
        false
    }

    fn initiate_resumable_upload<'a>(
        &'a self,
        _object_name: &'a str,
        _content_length: u64,
        _content_type: &'a str,
    ) -> BoxFuture<'a, Result<String, BlobError>> {
        Box::pin(async { Err(Self::unavailable()) })
    }

    fn head_object<'a>(
        &'a self,
        _object_name: &'a str,
    ) -> BoxFuture<'a, Result<Option<BlobHeadMeta>, BlobError>> {
        Box::pin(async { Err(Self::unavailable()) })
    }

    fn read_prefix_range<'a>(
        &'a self,
        _object_name: &'a str,
        _max_bytes: usize,
    ) -> BoxFuture<'a, Result<Vec<u8>, BlobError>> {
        Box::pin(async { Err(Self::unavailable()) })
    }

    fn stream_object<'a>(
        &'a self,
        _object_name: &'a str,
        _max_bytes: u64,
    ) -> BoxFuture<'a, Result<(u64, BlobStream), BlobError>> {
        Box::pin(async { Err(Self::unavailable()) })
    }
}

/// Percent-encode a GCS object name for `/storage/v1/b/{bucket}/o/{object}`.
pub fn encode_gcs_object_segment(object_name: &str) -> String {
    let mut out = String::with_capacity(object_name.len());
    for byte in object_name.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            let hi = (byte >> 4) & 0x0f;
            let lo = byte & 0x0f;
            let to_hex = |n: u8| match n {
                0..=9 => char::from(b'0'.saturating_add(n)),
                _ => char::from(b'A'.saturating_add(n.saturating_sub(10))),
            };
            out.push(to_hex(hi));
            out.push(to_hex(lo));
        }
    }
    out
}

pub struct GcsLatentBlobStorage {
    client: reqwest::Client,
    bucket: String,
    gcs_base_url: String,
    access_token_override: Option<String>,
}

impl GcsLatentBlobStorage {
    pub fn new(client: reqwest::Client, bucket: String) -> Self {
        let gcs_base_url = std::env::var("GCS_UPLOAD_BASE_URL")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_GCS_BASE_URL.to_string());
        let access_token_override = std::env::var("GCS_ACCESS_TOKEN")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Self {
            client,
            bucket: bucket.trim().to_string(),
            gcs_base_url,
            access_token_override,
        }
    }

    pub fn with_override(
        client: reqwest::Client,
        bucket: String,
        gcs_base_url: String,
        access_token: String,
    ) -> Self {
        Self {
            client,
            bucket: bucket.trim().to_string(),
            gcs_base_url: gcs_base_url.trim_end_matches('/').to_string(),
            access_token_override: Some(access_token),
        }
    }

    async fn fetch_access_token(&self) -> Result<String, BlobError> {
        if let Some(ref tok) = self.access_token_override {
            return Ok(tok.clone());
        }
        fetch_gcp_metadata_access_token(&self.client).await
    }
}

#[derive(Debug, Clone)]
struct CachedGcpToken {
    token: String,
    expires_at: std::time::Instant,
}

static GCP_METADATA_TOKEN_CACHE: std::sync::OnceLock<tokio::sync::RwLock<Option<CachedGcpToken>>> =
    std::sync::OnceLock::new();

fn gcp_token_cache() -> &'static tokio::sync::RwLock<Option<CachedGcpToken>> {
    GCP_METADATA_TOKEN_CACHE.get_or_init(|| tokio::sync::RwLock::new(None))
}

pub(crate) async fn invalidate_gcp_metadata_access_token_cache() {
    *gcp_token_cache().write().await = None;
}

pub(crate) async fn fetch_gcp_metadata_access_token(
    client: &reqwest::Client,
) -> Result<String, BlobError> {
    fetch_gcp_metadata_access_token_from(client, GCP_METADATA_TOKEN_URL, gcp_token_cache()).await
}

async fn fetch_gcp_metadata_access_token_from(
    client: &reqwest::Client,
    url: &str,
    cache: &tokio::sync::RwLock<Option<CachedGcpToken>>,
) -> Result<String, BlobError> {
    {
        let guard = cache.read().await;
        if let Some(ref cached) = *guard {
            if std::time::Instant::now() < cached.expires_at {
                return Ok(cached.token.clone());
            }
        }
    }

    let mut last_err: Option<BlobError> = None;
    for attempt in 0..3u32 {
        // Send `Connection: close` so reqwest never reuses a stale keep-alive
        // socket closed by Cloud Run's metadata server between idle flush ticks.
        let resp = client
            .get(url)
            .header("Metadata-Flavor", "Google")
            .header("Connection", "close")
            .timeout(Duration::from_secs(5))
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => {
                let body: serde_json::Value = r
                    .json()
                    .await
                    .map_err(|e| BlobError::Internal(format!("decode GCP token JSON: {e}")))?;
                let token = body
                    .get("access_token")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .ok_or_else(|| {
                        BlobError::Internal("missing access_token in metadata response".into())
                    })?;
                let expires_in = body
                    .get("expires_in")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(3600);
                let ttl_secs = expires_in.saturating_sub(120).clamp(30, 3300);
                *cache.write().await = Some(CachedGcpToken {
                    token: token.clone(),
                    expires_at: std::time::Instant::now() + Duration::from_secs(ttl_secs),
                });
                return Ok(token);
            }
            Ok(r) => {
                let status = r.status();
                let err =
                    BlobError::Unavailable(format!("GCP metadata token returned HTTP {status}"));
                if attempt < 2
                    && (status.is_server_error()
                        || status == reqwest::StatusCode::TOO_MANY_REQUESTS)
                {
                    last_err = Some(err);
                    tokio::time::sleep(Duration::from_millis(150 * (attempt as u64 + 1))).await;
                    continue;
                }
                return Err(err);
            }
            Err(e) => {
                let err = BlobError::Unavailable(format!("GCP metadata token failed: {e}"));
                if attempt < 2 {
                    last_err = Some(err);
                    tokio::time::sleep(Duration::from_millis(150 * (attempt as u64 + 1))).await;
                    continue;
                }
                return Err(err);
            }
        }
    }
    Err(last_err
        .unwrap_or_else(|| BlobError::Unavailable("GCP metadata token retry exhausted".into())))
}

impl LatentBlobStorage for GcsLatentBlobStorage {
    fn bucket(&self) -> &str {
        &self.bucket
    }

    fn initiate_resumable_upload<'a>(
        &'a self,
        object_name: &'a str,
        content_length: u64,
        content_type: &'a str,
    ) -> BoxFuture<'a, Result<String, BlobError>> {
        Box::pin(async move {
            let token = self.fetch_access_token().await?;
            let endpoint = format!(
                "{}/upload/storage/v1/b/{}/o",
                self.gcs_base_url, self.bucket
            );
            let mut url = url::Url::parse(&endpoint)
                .map_err(|e| BlobError::Internal(format!("invalid GCS upload URL: {e}")))?;
            url.query_pairs_mut()
                .append_pair("uploadType", "resumable")
                .append_pair("name", object_name);

            let resp = self
                .client
                .post(url)
                .bearer_auth(&token)
                .header("X-Upload-Content-Length", content_length.to_string())
                .header("X-Upload-Content-Type", content_type)
                .header("Content-Type", "application/json; charset=UTF-8")
                .timeout(Duration::from_secs(15))
                .body("{}")
                .send()
                .await
                .map_err(|e| BlobError::Unavailable(format!("GCS resumable init failed: {e}")))?;

            let status = resp.status();
            if !status.is_success() {
                let snippet: String = resp
                    .text()
                    .await
                    .unwrap_or_default()
                    .chars()
                    .take(240)
                    .collect();
                if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                    return Err(BlobError::Unavailable(format!(
                        "GCS init HTTP {status}: {snippet}"
                    )));
                }
                return Err(BlobError::Internal(format!(
                    "GCS init HTTP {status}: {snippet}"
                )));
            }

            resp.headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .ok_or_else(|| {
                    BlobError::Internal("GCS init response missing Location header".into())
                })
        })
    }

    fn head_object<'a>(
        &'a self,
        object_name: &'a str,
    ) -> BoxFuture<'a, Result<Option<BlobHeadMeta>, BlobError>> {
        Box::pin(async move {
            let token = self.fetch_access_token().await?;
            let encoded = encode_gcs_object_segment(object_name);
            let url = format!(
                "{}/storage/v1/b/{}/o/{}",
                self.gcs_base_url, self.bucket, encoded
            );
            let resp = self
                .client
                .get(&url)
                .bearer_auth(&token)
                .timeout(Duration::from_secs(10))
                .send()
                .await
                .map_err(|e| BlobError::Unavailable(format!("GCS metadata read failed: {e}")))?;
            if resp.status() == reqwest::StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if !resp.status().is_success() {
                return Err(BlobError::Internal(format!(
                    "GCS metadata read HTTP {}",
                    resp.status()
                )));
            }
            let json: serde_json::Value = resp
                .json()
                .await
                .map_err(|e| BlobError::Internal(format!("decode GCS metadata JSON: {e}")))?;
            let size_bytes = json
                .get("size")
                .and_then(|v| {
                    v.as_str()
                        .and_then(|s| s.parse::<u64>().ok())
                        .or_else(|| v.as_u64())
                })
                .ok_or_else(|| BlobError::Internal("GCS metadata missing size".into()))?;
            let content_type = json
                .get("contentType")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            Ok(Some(BlobHeadMeta {
                size_bytes,
                content_type,
            }))
        })
    }

    fn read_prefix_range<'a>(
        &'a self,
        object_name: &'a str,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Vec<u8>, BlobError>> {
        Box::pin(async move {
            if max_bytes == 0 {
                return Ok(Vec::new());
            }
            let token = self.fetch_access_token().await?;
            let encoded = encode_gcs_object_segment(object_name);
            let url = format!(
                "{}/storage/v1/b/{}/o/{}?alt=media",
                self.gcs_base_url, self.bucket, encoded
            );
            let last_byte = max_bytes.saturating_sub(1);
            let resp = self
                .client
                .get(&url)
                .bearer_auth(&token)
                .header(reqwest::header::RANGE, format!("bytes=0-{last_byte}"))
                .timeout(Duration::from_secs(10))
                .send()
                .await
                .map_err(|e| BlobError::Unavailable(format!("GCS range read failed: {e}")))?;
            if resp.status() == reqwest::StatusCode::NOT_FOUND {
                return Err(BlobError::NotFound(object_name.to_string()));
            }
            if !resp.status().is_success() {
                return Err(BlobError::Internal(format!(
                    "GCS range read HTTP {}",
                    resp.status()
                )));
            }
            let mut resp = resp;
            let mut buf = Vec::with_capacity(max_bytes.min(64 * 1024));
            while buf.len() < max_bytes {
                let Some(chunk) = resp.chunk().await.map_err(|e| {
                    BlobError::Unavailable(format!("GCS range read body failed: {e}"))
                })?
                else {
                    break;
                };
                let remaining = max_bytes.saturating_sub(buf.len());
                let take = chunk.len().min(remaining);
                buf.extend_from_slice(&chunk[..take]);
                if buf.len() >= max_bytes {
                    break;
                }
            }
            Ok(buf)
        })
    }

    fn stream_object<'a>(
        &'a self,
        object_name: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<(u64, BlobStream), BlobError>> {
        Box::pin(async move {
            let token = self.fetch_access_token().await?;
            let encoded = encode_gcs_object_segment(object_name);
            let url = format!(
                "{}/storage/v1/b/{}/o/{}?alt=media",
                self.gcs_base_url, self.bucket, encoded
            );
            let resp = self
                .client
                .get(&url)
                .bearer_auth(&token)
                .timeout(Duration::from_secs(30))
                .send()
                .await
                .map_err(|e| BlobError::Unavailable(format!("GCS stream open failed: {e}")))?;
            if resp.status() == reqwest::StatusCode::NOT_FOUND {
                return Err(BlobError::NotFound(object_name.to_string()));
            }
            if !resp.status().is_success() {
                return Err(BlobError::Internal(format!(
                    "GCS stream HTTP {}",
                    resp.status()
                )));
            }
            let content_length = resp
                .content_length()
                .ok_or_else(|| BlobError::Internal("GCS response missing Content-Length".into()))?;
            if content_length > max_bytes {
                return Err(BlobError::Internal(format!(
                    "GCS object ({content_length} B) exceeds max_bytes ({max_bytes} B)"
                )));
            }
            use futures_util::TryStreamExt;
            let stream: BlobStream = Box::pin(
                resp.bytes_stream()
                    .map_err(|e| BlobError::Unavailable(format!("GCS stream read error: {e}"))),
            );
            Ok((content_length, stream))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::TryStreamExt;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn gcs_blob_storage_resumable_head_range_and_stream_roundtrip() {
        let server = MockServer::start().await;
        let storage = GcsLatentBlobStorage::with_override(
            reqwest::Client::new(),
            "test-bucket".into(),
            server.uri(),
            "tok-123".into(),
        );

        Mock::given(method("POST"))
            .and(path("/upload/storage/v1/b/test-bucket/o"))
            .and(query_param("uploadType", "resumable"))
            .and(query_param("name", "latent-packets/pkt1.safetensors"))
            .and(header("X-Upload-Content-Length", "128"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Location", "https://upload.example/session-1"),
            )
            .mount(&server)
            .await;

        let upload_url = storage
            .initiate_resumable_upload(
                "latent-packets/pkt1.safetensors",
                128,
                "application/octet-stream",
            )
            .await
            .unwrap();
        assert_eq!(upload_url, "https://upload.example/session-1");

        Mock::given(method("GET"))
            .and(path(
                "/storage/v1/b/test-bucket/o/latent-packets%2Fpkt1.safetensors",
            ))
            .and(query_param("alt", "media"))
            .and(header("range", "bytes=0-63"))
            .respond_with(ResponseTemplate::new(206).set_body_bytes(vec![7u8; 64]))
            .mount(&server)
            .await;

        let prefix = storage
            .read_prefix_range("latent-packets/pkt1.safetensors", 64)
            .await
            .unwrap();
        assert_eq!(prefix.len(), 64);

        Mock::given(method("GET"))
            .and(path(
                "/storage/v1/b/test-bucket/o/latent-packets%2Fpkt1.safetensors",
            ))
            .and(query_param("alt", "media"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![9u8; 128]))
            .mount(&server)
            .await;

        let (len, mut stream) = storage
            .stream_object("latent-packets/pkt1.safetensors", 1024)
            .await
            .unwrap();
        assert_eq!(len, 128);
        let mut collected = Vec::new();
        while let Some(chunk) = stream.try_next().await.unwrap() {
            collected.extend_from_slice(&chunk);
        }
        assert_eq!(collected.len(), 128);
    }

    #[tokio::test]
    async fn gcp_metadata_token_retries_transient_503_and_caches_token() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/token"))
            .and(header("Metadata-Flavor", "Google"))
            .and(header("Connection", "close"))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/token"))
            .and(header("Metadata-Flavor", "Google"))
            .and(header("Connection", "close"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "tok_cached_123",
                "expires_in": 3600
            })))
            .expect(1)
            .mount(&server)
            .await;

        let client = reqwest::Client::new();
        let cache = tokio::sync::RwLock::new(None);
        let url = format!("{}/token", server.uri());

        // First call recovers from transient 503 and populates cache.
        let tok1 = fetch_gcp_metadata_access_token_from(&client, &url, &cache)
            .await
            .unwrap();
        assert_eq!(tok1, "tok_cached_123");

        // Second call hits cache (wiremock `expect(1)` proves no second 200 fetch).
        let tok2 = fetch_gcp_metadata_access_token_from(&client, &url, &cache)
            .await
            .unwrap();
        assert_eq!(tok2, "tok_cached_123");
    }

    #[tokio::test]
    async fn read_prefix_range_stream_bounds_oversized_200_response() {
        let server = MockServer::start().await;
        let storage = GcsLatentBlobStorage::with_override(
            reqwest::Client::new(),
            "test-bucket".into(),
            server.uri(),
            "test-token".into(),
        );

        let mut payload = vec![0xAAu8; 64];
        payload.extend_from_slice(&vec![0xBBu8; 256 * 1024]);
        Mock::given(method("GET"))
            .and(path(
                "/storage/v1/b/test-bucket/o/latent-packets%2Foversized.safetensors",
            ))
            .and(query_param("alt", "media"))
            .and(header("range", "bytes=0-63"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(payload))
            .mount(&server)
            .await;

        let prefix = storage
            .read_prefix_range("latent-packets/oversized.safetensors", 64)
            .await
            .unwrap();
        assert_eq!(prefix.len(), 64);
        assert!(prefix.iter().all(|&b| b == 0xAA));

        let empty = storage
            .read_prefix_range("latent-packets/oversized.safetensors", 0)
            .await
            .unwrap();
        assert!(empty.is_empty());
    }
}
