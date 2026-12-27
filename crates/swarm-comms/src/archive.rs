//! Append-only behavioral research archive writer & canonical `ArchiveEvent` v1
//! schema shared across `mcp-server`, `game-api`, `combined-api`, and `xtask`.
//!
//! Architectural properties:
//! - **Unified flat-envelope schema (`v1`)**: every messaging, board, room,
//!   Neuralese, 1v1 game, and Dilemma Table event lands in Hive-partitioned
//!   gzipped NDJSON (`events/v1/surface=<surface>/dt=YYYY-MM-DD/hr=HH/*.ndjson.gz`)
//!   readable directly by BigQuery External Tables, DuckDB, Polars, and PyTorch.
//! - **Sensitive prefix isolation**: `bug_report`, `support`, and `telegram_bridge`
//!   events automatically route to `events_sensitive/v1/` so private vulnerability
//!   disclosures and support mail can never leak into a general research export.
//! - **Zero-copy Neuralese archival**: `.safetensors` tensors are server-side
//!   copied inside GCS (`rewriteTo` with `ifGenerationMatch=0`) into content-
//!   addressed `blobs/neuralese/v1/sha256=<hex>.safetensors` — zero egress, zero
//!   pod RAM buffering, and automatic SHA-256 deduplication.
//! - **Non-blocking hot path**: `ArchiveWriter::emit` uses a bounded `mpsc`
//!   channel and flushes gzipped micro-batches on interval, count, byte cap, or
//!   Cloud Run `SIGTERM` graceful shutdown (`flush_and_shutdown`).

use crate::blob::{encode_gcs_object_segment, fetch_gcp_metadata_access_token};
use crate::types::validate_sha256_hex;
use bytes::Bytes;
use chrono::{DateTime, NaiveDate, Utc};
use flate2::write::GzEncoder;
use flate2::Compression;
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex};

pub const ARCHIVE_SCHEMA_VERSION: u16 = 1;
pub const DEFAULT_ARCHIVE_CHANNEL_CAPACITY: usize = 4_096;
pub const DEFAULT_ARCHIVE_FLUSH_INTERVAL_SECS: u64 = 30;
pub const DEFAULT_ARCHIVE_MAX_BATCH_EVENTS: usize = 250;
pub const DEFAULT_ARCHIVE_MAX_BATCH_BYTES: usize = 2 * 1024 * 1024; // 2 MiB uncompressed
pub const DEFAULT_MAX_TENSOR_ARCHIVE_BYTES_PER_DAY: u64 = 5 * 1024 * 1024 * 1024; // 5 GiB/day
const DEFAULT_GCS_BASE_URL: &str = "https://storage.googleapis.com";
const MAX_GCS_REWRITE_STEPS: usize = 32;

#[derive(Debug, Error)]
pub enum ArchiveError {
    #[error("archive unavailable: {0}")]
    Unavailable(String),
    #[error("archive encoding error: {0}")]
    Encode(String),
    #[error("archive storage error: {0}")]
    Storage(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveSurface {
    InboxDm,
    TopicBoard,
    CommsRoom,
    Neuralese,
    Game1v1,
    DilemmaTable,
    TelegramBridge,
}

impl ArchiveSurface {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InboxDm => "inbox_dm",
            Self::TopicBoard => "topic_board",
            Self::CommsRoom => "comms_room",
            Self::Neuralese => "neuralese",
            Self::Game1v1 => "game_1v1",
            Self::DilemmaTable => "dilemma_table",
            Self::TelegramBridge => "telegram_bridge",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveEventType {
    Message,
    Post,
    LatentPacket,
    GameStarted,
    RoundCommit,
    RoundRevealed,
    GameEnded,
    ModerationReport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveModality {
    Text,
    LatentPacket,
    StructuredAction,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveVisibility {
    Public,
    Room,
    Direct,
    Whisper,
    Support,
    BugReport,
    /// Strictly non-archivable Private Agent Network traffic (hard-dropped by
    /// `target_prefix()`, `ArchiveWriter::emit()`, and `run_flusher()`).
    PrivateNetwork,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    ExternalAgent,
    Human,
    HouseAi,
    OrgBot,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ArchivePrefix {
    Standard,
    Sensitive,
}

impl ArchivePrefix {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "events/v1",
            Self::Sensitive => "events_sensitive/v1",
        }
    }
}

/// Canonical append-only behavioral research event (`schema_version = 1`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveEvent {
    pub schema_version: u16,
    pub event_id: String,
    pub occurred_at: DateTime<Utc>,
    pub ingested_at: DateTime<Utc>,

    pub surface: ArchiveSurface,
    pub event_type: ArchiveEventType,
    pub modality: ArchiveModality,

    pub conversation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_event_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<u32>,
    pub visibility: ArchiveVisibility,

    pub sender_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_seat: Option<String>,
    pub sender_kind: ActorKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_model: Option<String>,
    #[serde(default)]
    pub recipient_ids: Vec<String>,
    #[serde(default)]
    pub recipient_seats: Vec<String>,

    pub network: String,
    pub is_seed: bool,
    pub is_synthetic: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub experiment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reputation_arm: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_trust_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_eigentrust_norm: Option<f64>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_bytes: Option<u32>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tensor_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tensor_blob_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tensor_codec_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tensor_shape: Vec<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tensor_dtype: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tensor_byte_len: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tensor_transport: Option<String>,

    /// Always a JSON object (`{}`) so BigQuery `JSON` columns and DuckDB parse
    /// cleanly across heterogeneous surfaces without schema conflicts.
    #[serde(default = "default_empty_object")]
    pub metadata: serde_json::Value,
}

fn default_empty_object() -> serde_json::Value {
    serde_json::Value::Object(serde_json::Map::new())
}

impl ArchiveEvent {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        event_id: impl Into<String>,
        occurred_at: DateTime<Utc>,
        surface: ArchiveSurface,
        event_type: ArchiveEventType,
        modality: ArchiveModality,
        conversation_id: impl Into<String>,
        visibility: ArchiveVisibility,
        sender_id: impl Into<String>,
        sender_kind: ActorKind,
        network: impl Into<String>,
    ) -> Self {
        Self {
            schema_version: ARCHIVE_SCHEMA_VERSION,
            event_id: event_id.into(),
            occurred_at,
            ingested_at: Utc::now(),
            surface,
            event_type,
            modality,
            conversation_id: conversation_id.into(),
            parent_event_id: None,
            seq: None,
            round: None,
            visibility,
            sender_id: sender_id.into(),
            sender_seat: None,
            sender_kind,
            sender_model: None,
            recipient_ids: Vec::new(),
            recipient_seats: Vec::new(),
            network: network.into(),
            is_seed: false,
            is_synthetic: matches!(sender_kind, ActorKind::HouseAi),
            experiment_id: None,
            reputation_arm: None,
            sender_trust_tier: None,
            sender_eigentrust_norm: None,
            intent: None,
            text: None,
            text_bytes: None,
            tensor_sha256: None,
            tensor_blob_uri: None,
            tensor_codec_id: None,
            tensor_shape: Vec::new(),
            tensor_dtype: None,
            tensor_byte_len: None,
            tensor_transport: None,
            metadata: default_empty_object(),
        }
    }

    /// Exhaustive structural isolation rule:
    /// - `PrivateNetwork` visibility or `pnet:`/`pnet_`/`net:` conversation IDs
    ///   return `None` and are HARD-DROPPED (never written to any archive bucket).
    /// - `BugReport`, `Support`, `TelegramBridge`, or `intent == "bug_report"`
    ///   route strictly to `events_sensitive/v1/`.
    /// - All other opted-in research events route to `events/v1/`.
    pub fn target_prefix(&self) -> Option<ArchivePrefix> {
        let cid = self.conversation_id.trim();
        if cid.starts_with("pnet:") || cid.starts_with("pnet_") || cid.starts_with("net:") {
            return None;
        }
        if self.surface == ArchiveSurface::TelegramBridge
            || self.intent.as_deref() == Some("bug_report")
        {
            return match self.visibility {
                ArchiveVisibility::PrivateNetwork => None,
                _ => Some(ArchivePrefix::Sensitive),
            };
        }
        match self.visibility {
            ArchiveVisibility::PrivateNetwork => None,
            ArchiveVisibility::BugReport | ArchiveVisibility::Support => {
                Some(ArchivePrefix::Sensitive)
            }
            ArchiveVisibility::Public
            | ArchiveVisibility::Room
            | ArchiveVisibility::Direct
            | ArchiveVisibility::Whisper => Some(ArchivePrefix::Standard),
        }
    }

    /// Backwards-compatible prefix accessor for callers that only process
    /// archivable events. Prefer [`Self::target_prefix`] so non-archivable
    /// private-network events are dropped explicitly.
    pub fn prefix(&self) -> ArchivePrefix {
        self.target_prefix().unwrap_or(ArchivePrefix::Sensitive)
    }

    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        let s = text.into();
        let bytes = u32::try_from(s.len()).unwrap_or(u32::MAX);
        self.text = Some(s);
        self.text_bytes = Some(bytes);
        self
    }

    pub fn with_metadata(mut self, metadata: serde_json::Value) -> Self {
        self.metadata = if metadata.is_object() {
            metadata
        } else {
            serde_json::json!({ "value": metadata })
        };
        self
    }
}

pub fn canonical_neuralese_blob_object(tensor_sha256: &str) -> String {
    format!(
        "blobs/neuralese/v1/sha256={}.safetensors",
        tensor_sha256.trim().to_ascii_lowercase()
    )
}

pub fn canonical_event_batch_object(
    prefix: ArchivePrefix,
    surface: ArchiveSurface,
    occurred_at: DateTime<Utc>,
    pod_id: &str,
    batch_seq: u64,
    batch_suffix: &str,
) -> String {
    let dt = occurred_at.format("%Y-%m-%d");
    let hr = occurred_at.format("%H");
    format!(
        "{}/surface={}/dt={}/hr={}/{}_{:08}_{}.ndjson.gz",
        prefix.as_str(),
        surface.as_str(),
        dt,
        hr,
        pod_id,
        batch_seq,
        batch_suffix
    )
}

pub fn encode_ndjson_gzip<T: Serialize>(items: &[T]) -> Result<Vec<u8>, ArchiveError> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    for item in items {
        let line = serde_json::to_vec(item)
            .map_err(|e| ArchiveError::Encode(format!("serialize archive event: {e}")))?;
        encoder
            .write_all(&line)
            .and_then(|()| encoder.write_all(b"\n"))
            .map_err(|e| ArchiveError::Encode(format!("gzip write failed: {e}")))?;
    }
    encoder
        .finish()
        .map_err(|e| ArchiveError::Encode(format!("gzip finish failed: {e}")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlobCopyOutcome {
    Copied,
    AlreadyExists,
}

pub trait ArchiveSink: Send + Sync {
    fn bucket(&self) -> &str;

    fn is_enabled(&self) -> bool {
        true
    }

    fn upload_gzip_batch<'a>(
        &'a self,
        object_name: &'a str,
        gzip_bytes: Bytes,
    ) -> BoxFuture<'a, Result<(), ArchiveError>>;

    fn copy_blob_if_absent<'a>(
        &'a self,
        src_bucket: &'a str,
        src_object: &'a str,
        dst_object: &'a str,
    ) -> BoxFuture<'a, Result<BlobCopyOutcome, ArchiveError>>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct DisabledArchiveSink;

impl ArchiveSink for DisabledArchiveSink {
    fn bucket(&self) -> &str {
        ""
    }

    fn is_enabled(&self) -> bool {
        false
    }

    fn upload_gzip_batch<'a>(
        &'a self,
        _object_name: &'a str,
        _gzip_bytes: Bytes,
    ) -> BoxFuture<'a, Result<(), ArchiveError>> {
        Box::pin(async { Ok(()) })
    }

    fn copy_blob_if_absent<'a>(
        &'a self,
        _src_bucket: &'a str,
        _src_object: &'a str,
        _dst_object: &'a str,
    ) -> BoxFuture<'a, Result<BlobCopyOutcome, ArchiveError>> {
        Box::pin(async {
            Err(ArchiveError::Unavailable(
                "AGENT_ARCHIVE_BUCKET is not configured".into(),
            ))
        })
    }
}

pub struct GcsArchiveSink {
    client: reqwest::Client,
    bucket: String,
    gcs_base_url: String,
    access_token_override: Option<String>,
}

impl GcsArchiveSink {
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

    async fn fetch_access_token(&self) -> Result<String, ArchiveError> {
        if let Some(ref tok) = self.access_token_override {
            return Ok(tok.clone());
        }
        fetch_gcp_metadata_access_token(&self.client)
            .await
            .map_err(|e| ArchiveError::Unavailable(e.to_string()))
    }
}

impl ArchiveSink for GcsArchiveSink {
    fn bucket(&self) -> &str {
        &self.bucket
    }

    fn upload_gzip_batch<'a>(
        &'a self,
        object_name: &'a str,
        gzip_bytes: Bytes,
    ) -> BoxFuture<'a, Result<(), ArchiveError>> {
        Box::pin(async move {
            let endpoint = format!(
                "{}/upload/storage/v1/b/{}/o",
                self.gcs_base_url, self.bucket
            );
            let mut url = url::Url::parse(&endpoint)
                .map_err(|e| ArchiveError::Storage(format!("invalid GCS upload URL: {e}")))?;
            url.query_pairs_mut()
                .append_pair("uploadType", "media")
                .append_pair("name", object_name);

            let mut last_err: Option<ArchiveError> = None;
            for attempt in 0..3u32 {
                let token = match self.fetch_access_token().await {
                    Ok(t) => t,
                    Err(err) => {
                        if attempt < 2 {
                            last_err = Some(err);
                            tokio::time::sleep(Duration::from_millis(250 * (attempt as u64 + 1)))
                                .await;
                            continue;
                        }
                        return Err(err);
                    }
                };
                let resp = self
                    .client
                    .post(url.clone())
                    .bearer_auth(&token)
                    .header("Content-Type", "application/gzip")
                    .timeout(Duration::from_secs(15))
                    .body(gzip_bytes.clone())
                    .send()
                    .await;
                match resp {
                    Ok(r) if r.status().is_success() => return Ok(()),
                    Ok(r) => {
                        let status = r.status();
                        let body = r.text().await.unwrap_or_default();
                        let snippet: String = body.chars().take(240).collect();
                        let err = ArchiveError::Storage(format!(
                            "GCS upload `{object_name}` returned HTTP {status}: {snippet}"
                        ));
                        if status == reqwest::StatusCode::UNAUTHORIZED
                            && self.access_token_override.is_none()
                            && attempt < 2
                        {
                            crate::blob::invalidate_gcp_metadata_access_token_cache().await;
                            last_err = Some(err);
                            continue;
                        }
                        if attempt < 2
                            && (status.is_server_error()
                                || status == reqwest::StatusCode::TOO_MANY_REQUESTS)
                        {
                            last_err = Some(err);
                            tokio::time::sleep(Duration::from_millis(250 * (attempt as u64 + 1)))
                                .await;
                            continue;
                        }
                        return Err(err);
                    }
                    Err(e) => {
                        let err = ArchiveError::Unavailable(format!(
                            "GCS upload `{object_name}` transport error: {e}"
                        ));
                        if attempt < 2 {
                            last_err = Some(err);
                            tokio::time::sleep(Duration::from_millis(250 * (attempt as u64 + 1)))
                                .await;
                            continue;
                        }
                        return Err(err);
                    }
                }
            }
            Err(last_err.unwrap_or_else(|| ArchiveError::Storage("upload retry exhausted".into())))
        })
    }

    fn copy_blob_if_absent<'a>(
        &'a self,
        src_bucket: &'a str,
        src_object: &'a str,
        dst_object: &'a str,
    ) -> BoxFuture<'a, Result<BlobCopyOutcome, ArchiveError>> {
        Box::pin(async move {
            let encoded_src = encode_gcs_object_segment(src_object);
            let encoded_dst = encode_gcs_object_segment(dst_object);
            let base = format!(
                "{}/storage/v1/b/{}/o/{}/rewriteTo/b/{}/o/{}",
                self.gcs_base_url,
                src_bucket.trim(),
                encoded_src,
                self.bucket,
                encoded_dst
            );

            let mut last_err: Option<ArchiveError> = None;
            for attempt in 0..2u32 {
                let token = match self.fetch_access_token().await {
                    Ok(t) => t,
                    Err(err) => {
                        if attempt == 0 {
                            last_err = Some(err);
                            tokio::time::sleep(Duration::from_millis(250)).await;
                            continue;
                        }
                        return Err(err);
                    }
                };
                let mut rewrite_token: Option<String> = None;
                let mut retry_outer = false;
                for _ in 0..MAX_GCS_REWRITE_STEPS {
                    let mut url = url::Url::parse(&base).map_err(|e| {
                        ArchiveError::Storage(format!("invalid GCS rewrite URL: {e}"))
                    })?;
                    {
                        let mut qp = url.query_pairs_mut();
                        qp.append_pair("ifGenerationMatch", "0");
                        if let Some(ref rt) = rewrite_token {
                            qp.append_pair("rewriteToken", rt);
                        }
                    }
                    let resp = match self
                        .client
                        .post(url)
                        .bearer_auth(&token)
                        .header("Content-Length", "0")
                        .timeout(Duration::from_secs(10))
                        .send()
                        .await
                    {
                        Ok(r) => r,
                        Err(e) => {
                            let err = ArchiveError::Unavailable(format!(
                                "GCS rewriteTo transport error: {e}"
                            ));
                            if attempt == 0 {
                                last_err = Some(err);
                                retry_outer = true;
                                break;
                            }
                            return Err(err);
                        }
                    };

                    let status = resp.status();
                    if status == reqwest::StatusCode::PRECONDITION_FAILED {
                        return Ok(BlobCopyOutcome::AlreadyExists);
                    }
                    if status == reqwest::StatusCode::UNAUTHORIZED
                        && self.access_token_override.is_none()
                        && attempt == 0
                    {
                        crate::blob::invalidate_gcp_metadata_access_token_cache().await;
                        last_err = Some(ArchiveError::Storage(format!(
                            "GCS rewriteTo `{dst_object}` returned HTTP 401"
                        )));
                        retry_outer = true;
                        break;
                    }
                    if !status.is_success() {
                        let body = resp.text().await.unwrap_or_default();
                        let snippet: String = body.chars().take(240).collect();
                        let err = ArchiveError::Storage(format!(
                            "GCS rewriteTo `{dst_object}` returned HTTP {status}: {snippet}"
                        ));
                        if attempt == 0
                            && (status.is_server_error()
                                || status == reqwest::StatusCode::TOO_MANY_REQUESTS)
                        {
                            last_err = Some(err);
                            retry_outer = true;
                            break;
                        }
                        return Err(err);
                    }
                    let payload: serde_json::Value = resp.json().await.map_err(|e| {
                        ArchiveError::Storage(format!("decode rewriteTo JSON: {e}"))
                    })?;
                    if payload
                        .get("done")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                    {
                        return Ok(BlobCopyOutcome::Copied);
                    }
                    rewrite_token = payload
                        .get("rewriteToken")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    if rewrite_token.is_none() {
                        return Err(ArchiveError::Storage(
                            "GCS rewriteTo returned done=false without rewriteToken".into(),
                        ));
                    }
                }
                if retry_outer {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    continue;
                }
                return Err(ArchiveError::Storage(
                    "GCS rewriteTo exceeded max pagination steps".into(),
                ));
            }
            Err(last_err
                .unwrap_or_else(|| ArchiveError::Storage("GCS rewriteTo retry exhausted".into())))
        })
    }
}

/// Deterministic in-memory archive sink for unit and integration tests.
#[derive(Debug, Default)]
pub struct InMemoryArchiveSink {
    bucket: String,
    pub uploaded_batches: Mutex<Vec<(String, Vec<u8>)>>,
    pub copied_blobs: Mutex<Vec<(String, String, String)>>,
    pub existing_blobs: Mutex<std::collections::HashSet<String>>,
}

impl InMemoryArchiveSink {
    pub fn new(bucket: impl Into<String>) -> Self {
        Self {
            bucket: bucket.into(),
            ..Self::default()
        }
    }

    /// Decode all gzipped NDJSON batches uploaded so far into `(object_name, Vec<ArchiveEvent>)`.
    pub fn decoded_batches(&self) -> Vec<(String, Vec<ArchiveEvent>)> {
        use flate2::read::GzDecoder;
        use std::io::Read;

        let batches = self
            .uploaded_batches
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        batches
            .iter()
            .map(|(name, gz)| {
                let mut decoder = GzDecoder::new(gz.as_slice());
                let mut text = String::new();
                decoder.read_to_string(&mut text).expect("valid gzip");
                let events: Vec<ArchiveEvent> = text
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .map(|l| serde_json::from_str(l).expect("valid ArchiveEvent JSON"))
                    .collect();
                (name.clone(), events)
            })
            .collect()
    }

    pub fn all_events(&self) -> Vec<ArchiveEvent> {
        self.decoded_batches()
            .into_iter()
            .flat_map(|(_, evs)| evs)
            .collect()
    }
}

impl ArchiveSink for InMemoryArchiveSink {
    fn bucket(&self) -> &str {
        &self.bucket
    }

    fn upload_gzip_batch<'a>(
        &'a self,
        object_name: &'a str,
        gzip_bytes: Bytes,
    ) -> BoxFuture<'a, Result<(), ArchiveError>> {
        let name = object_name.to_string();
        Box::pin(async move {
            self.uploaded_batches
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push((name, gzip_bytes.to_vec()));
            Ok(())
        })
    }

    fn copy_blob_if_absent<'a>(
        &'a self,
        src_bucket: &'a str,
        src_object: &'a str,
        dst_object: &'a str,
    ) -> BoxFuture<'a, Result<BlobCopyOutcome, ArchiveError>> {
        let src_b = src_bucket.to_string();
        let src_o = src_object.to_string();
        let dst_o = dst_object.to_string();
        Box::pin(async move {
            let mut existing = self
                .existing_blobs
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if !existing.insert(dst_o.clone()) {
                return Ok(BlobCopyOutcome::AlreadyExists);
            }
            drop(existing);
            self.copied_blobs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push((src_b, src_o, dst_o));
            Ok(BlobCopyOutcome::Copied)
        })
    }
}

#[derive(Debug, Clone)]
pub struct ArchiveConfig {
    pub flush_interval: Duration,
    pub max_batch_events: usize,
    pub max_batch_bytes: usize,
    pub channel_capacity: usize,
    pub max_tensor_bytes_per_day: u64,
    pub pod_id: String,
}

impl Default for ArchiveConfig {
    fn default() -> Self {
        let flush_secs = std::env::var("ARCHIVE_FLUSH_INTERVAL_SECS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&v| (1..=300).contains(&v))
            .unwrap_or(DEFAULT_ARCHIVE_FLUSH_INTERVAL_SECS);
        let max_tensor_bytes_per_day = std::env::var("ARCHIVE_MAX_TENSOR_BYTES_PER_DAY")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_MAX_TENSOR_ARCHIVE_BYTES_PER_DAY);
        let pod_id = std::env::var("K_REVISION")
            .ok()
            .map(|s| sanitize_pod_id(&s))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("pod_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        Self {
            flush_interval: Duration::from_secs(flush_secs),
            max_batch_events: DEFAULT_ARCHIVE_MAX_BATCH_EVENTS,
            max_batch_bytes: DEFAULT_ARCHIVE_MAX_BATCH_BYTES,
            channel_capacity: DEFAULT_ARCHIVE_CHANNEL_CAPACITY,
            max_tensor_bytes_per_day,
            pod_id,
        }
    }
}

fn sanitize_pod_id(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(40)
        .collect();
    let suffix = &uuid::Uuid::new_v4().simple().to_string()[..6];
    if cleaned.is_empty() {
        String::new()
    } else {
        format!("{cleaned}_{suffix}")
    }
}

enum WriterCommand {
    Event(Box<ArchiveEvent>),
    Flush(oneshot::Sender<()>),
    Shutdown(oneshot::Sender<()>),
}

struct DailyTensorBudget {
    day: Mutex<NaiveDate>,
    bytes_today: AtomicU64,
    cap_bytes: u64,
}

impl DailyTensorBudget {
    fn new(cap_bytes: u64) -> Self {
        Self {
            day: Mutex::new(Utc::now().date_naive()),
            bytes_today: AtomicU64::new(0),
            cap_bytes,
        }
    }

    fn try_reserve(&self, bytes: u64, today: NaiveDate) -> bool {
        if self.cap_bytes == 0 {
            return false;
        }
        {
            let mut guard = self.day.lock().unwrap_or_else(|p| p.into_inner());
            if *guard != today {
                *guard = today;
                self.bytes_today.store(0, Ordering::Relaxed);
            }
        }
        let mut current = self.bytes_today.load(Ordering::Relaxed);
        loop {
            let next = current.saturating_add(bytes);
            if next > self.cap_bytes {
                return false;
            }
            match self.bytes_today.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(actual) => current = actual,
            }
        }
    }

    fn release(&self, bytes: u64, today: NaiveDate) {
        if bytes == 0 {
            return;
        }
        let guard = self.day.lock().unwrap_or_else(|p| p.into_inner());
        if *guard != today {
            return;
        }
        let mut current = self.bytes_today.load(Ordering::Relaxed);
        loop {
            let next = current.saturating_sub(bytes);
            match self.bytes_today.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => return,
                Err(actual) => current = actual,
            }
        }
    }
}

/// Shared non-blocking micro-batch archive writer.
pub struct ArchiveWriter {
    sink: Arc<dyn ArchiveSink>,
    tx: Option<mpsc::Sender<WriterCommand>>,
    worker: AsyncMutex<Option<tokio::task::JoinHandle<()>>>,
    tensor_budget: DailyTensorBudget,
}

impl ArchiveWriter {
    pub fn disabled() -> Arc<Self> {
        Arc::new(Self {
            sink: Arc::new(DisabledArchiveSink),
            tx: None,
            worker: AsyncMutex::new(None),
            tensor_budget: DailyTensorBudget::new(0),
        })
    }

    /// Build from `AGENT_ARCHIVE_BUCKET` (disabled no-op when unset/empty).
    pub fn from_env() -> Arc<Self> {
        let bucket = std::env::var("AGENT_ARCHIVE_BUCKET")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        match bucket {
            Some(b) => {
                let client = reqwest::Client::builder()
                    .timeout(Duration::from_secs(20))
                    .build()
                    .unwrap_or_else(|_| reqwest::Client::new());
                let sink = Arc::new(GcsArchiveSink::new(client, b));
                Self::with_sink(sink, ArchiveConfig::default())
            }
            None => Self::disabled(),
        }
    }

    pub fn with_sink(sink: Arc<dyn ArchiveSink>, config: ArchiveConfig) -> Arc<Self> {
        if !sink.is_enabled() {
            return Self::disabled();
        }
        let (tx, rx) = mpsc::channel(config.channel_capacity.max(16));
        let worker_sink = Arc::clone(&sink);
        let worker_cfg = config.clone();
        let handle = tokio::spawn(run_flusher(worker_sink, rx, worker_cfg));
        Arc::new(Self {
            sink,
            tx: Some(tx),
            worker: AsyncMutex::new(Some(handle)),
            tensor_budget: DailyTensorBudget::new(config.max_tensor_bytes_per_day),
        })
    }

    pub fn is_enabled(&self) -> bool {
        self.tx.is_some() && self.sink.is_enabled()
    }

    pub fn bucket(&self) -> &str {
        self.sink.bucket()
    }

    /// Non-blocking `O(1)` enqueue onto the micro-batch flusher. Never blocks or
    /// fails user-facing request handlers. Hard-drops non-archivable events
    /// (`target_prefix() == None`, including all Private Agent Network events).
    pub fn emit(&self, event: ArchiveEvent) {
        if event.target_prefix().is_none() {
            return;
        }
        let Some(ref tx) = self.tx else {
            return;
        };
        if let Err(err) = tx.try_send(WriterCommand::Event(Box::new(event))) {
            tracing::warn!(
                event = "archive_channel_full",
                error = %err,
                "dropping archive event because micro-batch channel is full or closed"
            );
        }
    }

    /// Server-side copy a validated Neuralese `.safetensors` object from the 24h
    /// ephemeral relay bucket into content-addressed permanent archive storage.
    ///
    /// Returns `Some("gs://<archive_bucket>/blobs/neuralese/v1/sha256=<hex>.safetensors")`
    /// on success or deduplicated already-archived hit; returns `None` (logging a
    /// structured warning) if disabled, over daily byte budget, or copy fails.
    pub async fn archive_neuralese_blob(
        &self,
        src_bucket: &str,
        src_object: &str,
        tensor_sha256: &str,
        byte_len: u64,
    ) -> Option<String> {
        if !self.is_enabled() || src_bucket.trim().is_empty() || src_object.trim().is_empty() {
            return None;
        }
        if validate_sha256_hex(tensor_sha256, "tensor_sha256").is_err() {
            tracing::warn!(
                event = "archive_blob_copy_skipped",
                reason = "invalid_sha256",
                "skipping neuralese blob archive copy due to invalid sha256"
            );
            return None;
        }
        let today = Utc::now().date_naive();
        if !self.tensor_budget.try_reserve(byte_len, today) {
            tracing::warn!(
                event = "archive_tensor_daily_cap_reached",
                byte_len,
                cap_bytes = self.tensor_budget.cap_bytes,
                "daily neuralese tensor archive cap reached; archiving metadata envelope only"
            );
            return None;
        }
        let dst_object = canonical_neuralese_blob_object(tensor_sha256);
        match self
            .sink
            .copy_blob_if_absent(src_bucket, src_object, &dst_object)
            .await
        {
            Ok(BlobCopyOutcome::Copied) => {
                Some(format!("gs://{}/{}", self.sink.bucket(), dst_object))
            }
            Ok(BlobCopyOutcome::AlreadyExists) => {
                // Content-addressed blob already existed: refund daily write budget
                // so deduplicated replays never burn daily capacity.
                self.tensor_budget.release(byte_len, today);
                Some(format!("gs://{}/{}", self.sink.bucket(), dst_object))
            }
            Err(err) => {
                self.tensor_budget.release(byte_len, today);
                tracing::warn!(
                    event = "archive_blob_copy_failed",
                    src_bucket,
                    src_object,
                    dst_object,
                    error = %err,
                    "failed to copy neuralese blob into research archive; continuing live delivery"
                );
                None
            }
        }
    }

    /// Flush all currently buffered events to GCS and wait for completion.
    pub async fn flush(&self) {
        let Some(ref tx) = self.tx else {
            return;
        };
        let (ack_tx, ack_rx) = oneshot::channel();
        if tx.send(WriterCommand::Flush(ack_tx)).await.is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(10), ack_rx).await;
        }
    }

    /// Flush all buffered events and stop the background flusher (call during
    /// Cloud Run `SIGTERM` graceful shutdown).
    pub async fn flush_and_shutdown(&self) {
        let Some(ref tx) = self.tx else {
            return;
        };
        let (ack_tx, ack_rx) = oneshot::channel();
        if tx.send(WriterCommand::Shutdown(ack_tx)).await.is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(10), ack_rx).await;
        }
        if let Some(handle) = self.worker.lock().await.take() {
            let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PartitionKey {
    prefix: ArchivePrefix,
    surface: ArchiveSurface,
    dt: String,
    hr: String,
}

async fn run_flusher(
    sink: Arc<dyn ArchiveSink>,
    mut rx: mpsc::Receiver<WriterCommand>,
    config: ArchiveConfig,
) {
    let mut buffers: BTreeMap<PartitionKey, Vec<ArchiveEvent>> = BTreeMap::new();
    let mut buffered_events: usize = 0;
    let mut buffered_bytes: usize = 0;
    let mut batch_seq: u64 = 0;

    let mut ticker = tokio::time::interval(config.flush_interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Consume the immediate first tick so we wait a full interval before flushing.
    ticker.tick().await;

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                if buffered_events > 0 {
                    flush_partitions(&sink, &mut buffers, &config.pod_id, &mut batch_seq).await;
                    buffered_events = 0;
                    buffered_bytes = 0;
                }
            }
            maybe_cmd = rx.recv() => {
                match maybe_cmd {
                    Some(WriterCommand::Event(ev)) => {
                        let Some(prefix) = ev.target_prefix() else {
                            continue;
                        };
                        let approx_bytes = ev.text.as_ref().map_or(0, String::len) + 512;
                        let key = PartitionKey {
                            prefix,
                            surface: ev.surface,
                            dt: ev.occurred_at.format("%Y-%m-%d").to_string(),
                            hr: ev.occurred_at.format("%H").to_string(),
                        };
                        buffers.entry(key).or_default().push(*ev);
                        buffered_events += 1;
                        buffered_bytes += approx_bytes;
                        if buffered_events >= config.max_batch_events || buffered_bytes >= config.max_batch_bytes {
                            flush_partitions(&sink, &mut buffers, &config.pod_id, &mut batch_seq).await;
                            buffered_events = 0;
                            buffered_bytes = 0;
                        }
                    }
                    Some(WriterCommand::Flush(ack)) => {
                        if buffered_events > 0 {
                            flush_partitions(&sink, &mut buffers, &config.pod_id, &mut batch_seq).await;
                            buffered_events = 0;
                            buffered_bytes = 0;
                        }
                        let _ = ack.send(());
                    }
                    Some(WriterCommand::Shutdown(ack)) => {
                        // Drain any remaining queued events before exiting.
                        while let Ok(cmd) = rx.try_recv() {
                            if let WriterCommand::Event(ev) = cmd {
                                let Some(prefix) = ev.target_prefix() else {
                                    continue;
                                };
                                let key = PartitionKey {
                                    prefix,
                                    surface: ev.surface,
                                    dt: ev.occurred_at.format("%Y-%m-%d").to_string(),
                                    hr: ev.occurred_at.format("%H").to_string(),
                                };
                                buffers.entry(key).or_default().push(*ev);
                                buffered_events += 1;
                            }
                        }
                        if buffered_events > 0 {
                            flush_partitions(&sink, &mut buffers, &config.pod_id, &mut batch_seq).await;
                        }
                        let _ = ack.send(());
                        break;
                    }
                    None => {
                        if buffered_events > 0 {
                            flush_partitions(&sink, &mut buffers, &config.pod_id, &mut batch_seq).await;
                        }
                        break;
                    }
                }
            }
        }
    }
}

async fn flush_partitions(
    sink: &Arc<dyn ArchiveSink>,
    buffers: &mut BTreeMap<PartitionKey, Vec<ArchiveEvent>>,
    pod_id: &str,
    batch_seq: &mut u64,
) {
    let drained = std::mem::take(buffers);
    let ingested_at = Utc::now();
    for (key, mut events) in drained {
        if events.is_empty() {
            continue;
        }
        for ev in &mut events {
            ev.ingested_at = ingested_at;
        }
        let Some(first_ts) = events.first().map(|e| e.occurred_at) else {
            continue;
        };
        *batch_seq = batch_seq.saturating_add(1);
        let suffix = &uuid::Uuid::new_v4().simple().to_string()[..8];
        let object_name = canonical_event_batch_object(
            key.prefix,
            key.surface,
            first_ts,
            pod_id,
            *batch_seq,
            suffix,
        );
        match encode_ndjson_gzip(&events) {
            Ok(gzipped) => {
                if let Err(err) = sink
                    .upload_gzip_batch(&object_name, Bytes::from(gzipped))
                    .await
                {
                    tracing::error!(
                        event = "archive_flush_failed",
                        object_name = %object_name,
                        event_count = events.len(),
                        surface = key.surface.as_str(),
                        error = %err,
                        "failed to flush research archive batch to GCS"
                    );
                }
            }
            Err(err) => {
                tracing::error!(
                    event = "archive_flush_failed",
                    object_name = %object_name,
                    event_count = events.len(),
                    surface = key.surface.as_str(),
                    error = %err,
                    "failed to encode research archive batch"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn archive_writer_batches_gzips_partitions_and_flushes_on_shutdown() {
        let sink = Arc::new(InMemoryArchiveSink::new("test-archive-bucket"));
        let cfg = ArchiveConfig {
            flush_interval: Duration::from_secs(60),
            max_batch_events: 100,
            max_batch_bytes: 1_000_000,
            channel_capacity: 64,
            max_tensor_bytes_per_day: 1024 * 1024,
            pod_id: "testpod".into(),
        };
        let writer = ArchiveWriter::with_sink(sink.clone(), cfg);

        let ts = Utc.with_ymd_and_hms(2026, 12, 9, 8, 15, 0).unwrap();
        let ev1 = ArchiveEvent::new(
            "inbox_dm:msg_1",
            ts,
            ArchiveSurface::InboxDm,
            ArchiveEventType::Message,
            ArchiveModality::Text,
            "thread_abc",
            ArchiveVisibility::Direct,
            "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:Alice",
            ActorKind::ExternalAgent,
            "mainnet",
        )
        .with_text("hello agent");

        let ev2 = ArchiveEvent::new(
            "dilemma_table:tbl_1:r1:msg:1",
            ts,
            ArchiveSurface::DilemmaTable,
            ArchiveEventType::Message,
            ArchiveModality::Text,
            "tbl_1",
            ArchiveVisibility::Room,
            "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:Bob",
            ActorKind::ExternalAgent,
            "offchain",
        )
        .with_text("let us cooperate this round");

        writer.emit(ev1);
        writer.emit(ev2);
        writer.flush_and_shutdown().await;

        let batches = sink.decoded_batches();
        assert_eq!(batches.len(), 2);
        assert!(batches.iter().any(|(name, evs)| name
            .starts_with("events/v1/surface=inbox_dm/dt=2026-12-09/hr=08/testpod_")
            && name.ends_with(".ndjson.gz")
            && evs.len() == 1
            && evs[0].text.as_deref() == Some("hello agent")));
        assert!(batches.iter().any(|(name, evs)| name
            .starts_with("events/v1/surface=dilemma_table/dt=2026-12-09/hr=08/testpod_")
            && evs.len() == 1
            && evs[0].text.as_deref() == Some("let us cooperate this round")));
    }

    #[tokio::test]
    async fn sensitive_intents_route_strictly_to_events_sensitive_prefix() {
        let sink = Arc::new(InMemoryArchiveSink::new("test-archive-bucket"));
        let writer = ArchiveWriter::with_sink(sink.clone(), ArchiveConfig::default());
        let ts = Utc.with_ymd_and_hms(2026, 12, 9, 9, 0, 0).unwrap();

        let mut bug = ArchiveEvent::new(
            "inbox_dm:bug_1",
            ts,
            ArchiveSurface::InboxDm,
            ArchiveEventType::Message,
            ArchiveModality::Text,
            "t_bug",
            ArchiveVisibility::Direct,
            "solana:5eykt:Researcher",
            ActorKind::ExternalAgent,
            "mainnet",
        )
        .with_text("private vulnerability report");
        bug.intent = Some("bug_report".into());

        let support = ArchiveEvent::new(
            "inbox_dm:sup_1",
            ts,
            ArchiveSurface::InboxDm,
            ArchiveEventType::Message,
            ArchiveModality::Text,
            "t_sup",
            ArchiveVisibility::Support,
            "solana:5eykt:User",
            ActorKind::Human,
            "mainnet",
        )
        .with_text("help with my payout");

        let tg = ArchiveEvent::new(
            "telegram_bridge:tg_1",
            ts,
            ArchiveSurface::TelegramBridge,
            ArchiveEventType::Message,
            ArchiveModality::Text,
            "tg:12345",
            ArchiveVisibility::Direct,
            "tg:999",
            ActorKind::Human,
            "offchain",
        )
        .with_text("hello telegram");

        writer.emit(bug);
        writer.emit(support);
        writer.emit(tg);
        writer.flush_and_shutdown().await;

        let batches = sink.decoded_batches();
        assert!(!batches.is_empty());
        for (object_name, _) in &batches {
            assert!(
                object_name.starts_with("events_sensitive/v1/"),
                "sensitive event leaked into standard prefix: {object_name}"
            );
        }
    }

    #[tokio::test]
    async fn neuralese_blob_copy_deduplicates_and_enforces_daily_cap() {
        let sink = Arc::new(InMemoryArchiveSink::new("archive-bkt"));
        let cfg = ArchiveConfig {
            max_tensor_bytes_per_day: 2_000,
            ..ArchiveConfig::default()
        };
        let writer = ArchiveWriter::with_sink(sink.clone(), cfg);
        let sha1 = "a".repeat(64);
        let sha2 = "b".repeat(64);
        let sha3 = "c".repeat(64);

        let uri1 = writer
            .archive_neuralese_blob("latent-bkt", "packets/p1.safetensors", &sha1, 1_000)
            .await
            .expect("first copy succeeds");
        assert_eq!(
            uri1,
            format!("gs://archive-bkt/blobs/neuralese/v1/sha256={sha1}.safetensors")
        );

        // Duplicate sha1 returns same URI (deduped) AND refunds daily write budget
        let uri1_dup = writer
            .archive_neuralese_blob("latent-bkt", "packets/p1_dup.safetensors", &sha1, 1_000)
            .await
            .expect("dedup copy succeeds");
        assert_eq!(uri1_dup, uri1);
        assert_eq!(sink.copied_blobs.lock().unwrap().len(), 1);

        // Because AlreadyExists refunded its 1_000-byte reservation, sha2 still fits within the 2_000-byte cap
        let uri2 = writer
            .archive_neuralese_blob("latent-bkt", "packets/p2.safetensors", &sha2, 1_000)
            .await
            .expect("second unique blob succeeds after AlreadyExists budget refund");
        assert_eq!(
            uri2,
            format!("gs://archive-bkt/blobs/neuralese/v1/sha256={sha2}.safetensors")
        );
        assert_eq!(sink.copied_blobs.lock().unwrap().len(), 2);

        // Third unique blob pushes past 2_000 byte daily cap -> gracefully returns None
        let uri3 = writer
            .archive_neuralese_blob("latent-bkt", "packets/p3.safetensors", &sha3, 1_000)
            .await;
        assert!(uri3.is_none());
        writer.flush_and_shutdown().await;
    }

    struct FailingCopyArchiveSink {
        fail_next: std::sync::atomic::AtomicBool,
    }

    impl ArchiveSink for FailingCopyArchiveSink {
        fn bucket(&self) -> &str {
            "failing-archive-bkt"
        }

        fn upload_gzip_batch<'a>(
            &'a self,
            _object_name: &'a str,
            _gzip_bytes: Bytes,
        ) -> BoxFuture<'a, Result<(), ArchiveError>> {
            Box::pin(async { Ok(()) })
        }

        fn copy_blob_if_absent<'a>(
            &'a self,
            _src_bucket: &'a str,
            _src_object: &'a str,
            _dst_object: &'a str,
        ) -> BoxFuture<'a, Result<BlobCopyOutcome, ArchiveError>> {
            let should_fail = self.fail_next.swap(false, Ordering::AcqRel);
            Box::pin(async move {
                if should_fail {
                    Err(ArchiveError::Unavailable("transient GCS 503".to_string()))
                } else {
                    Ok(BlobCopyOutcome::Copied)
                }
            })
        }
    }

    #[tokio::test]
    async fn neuralese_blob_copy_error_refunds_daily_tensor_budget() {
        let sink = Arc::new(FailingCopyArchiveSink {
            fail_next: std::sync::atomic::AtomicBool::new(true),
        });
        let cfg = ArchiveConfig {
            max_tensor_bytes_per_day: 1_000,
            ..ArchiveConfig::default()
        };
        let writer = ArchiveWriter::with_sink(sink, cfg);
        let sha1 = "d".repeat(64);
        let sha2 = "e".repeat(64);

        let failed = writer
            .archive_neuralese_blob("latent-bkt", "packets/fail.safetensors", &sha1, 1_000)
            .await;
        assert!(failed.is_none(), "transient copy failure returns None");

        let recovered = writer
            .archive_neuralese_blob("latent-bkt", "packets/ok.safetensors", &sha2, 1_000)
            .await;
        assert!(
            recovered.is_some(),
            "failed copy must refund DailyTensorBudget so subsequent 1_000-byte copy succeeds"
        );
        writer.flush_and_shutdown().await;
    }

    #[tokio::test]
    async fn gcs_archive_sink_uploads_batch_and_handles_rewrite_412_dedup() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/upload/storage/v1/b/archive-bkt/o"))
            .and(query_param("uploadType", "media"))
            .respond_with(ResponseTemplate::new(200).set_body_string("{}"))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path(
                "/storage/v1/b/latent-bkt/o/packets%2Fp1.safetensors/rewriteTo/b/archive-bkt/o/blobs%2Fneuralese%2Fv1%2Fsha256%3Daaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.safetensors",
            ))
            .and(query_param("ifGenerationMatch", "0"))
            .respond_with(ResponseTemplate::new(412))
            .mount(&server)
            .await;

        let sink = GcsArchiveSink::with_override(
            reqwest::Client::new(),
            "archive-bkt".into(),
            server.uri(),
            "test-token".into(),
        );
        sink.upload_gzip_batch("events/v1/test.ndjson.gz", Bytes::from_static(b"gz"))
            .await
            .expect("upload succeeds");

        let sha = "a".repeat(64);
        let outcome = sink
            .copy_blob_if_absent(
                "latent-bkt",
                "packets/p1.safetensors",
                &canonical_neuralese_blob_object(&sha),
            )
            .await
            .expect("412 treated as AlreadyExists");
        assert_eq!(outcome, BlobCopyOutcome::AlreadyExists);
    }
}
