//! Multi-instance Live Neuralese Playground relay backed by Firestore with an
//! in-memory fallback for unit tests and local runs without Firestore.
//!
//! Collections (all with native `FirestoreTimestamp` `expires_at` for TTL cleanup):
//! - `neuralese_playground_workers` (`expires_at = now + 120s`, doc id = sanitized worker wallet)
//! - `neuralese_playground_jobs` (`expires_at = now + 10 min`, doc id = `job_id`)
//!
//! Same-instance long-polls wake immediately via in-process Tokio `Notify` /
//! `broadcast` channels while multi-instance Cloud Run replicas poll Firestore
//! every 2,000ms within the caller's bounded `wait_ms` (`0..=15_000` ms).

use crate::inbox::{self, Inbox};
use anyhow::Context;
use chrono::{DateTime, Duration, Utc};
use firestore::{FirestoreDb, FirestoreTimestamp};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration as StdDuration, Instant};
use swarm_comms::is_valid_guest_principal;
use thiserror::Error;
use tokio::sync::{broadcast, Notify};

pub const PLAYGROUND_WORKERS_COLLECTION: &str = "neuralese_playground_workers";
pub const PLAYGROUND_JOBS_COLLECTION: &str = "neuralese_playground_jobs";

pub const PLAYGROUND_WORKER_TTL_SECS: i64 = 120;
pub const PLAYGROUND_WORKER_LIVE_WINDOW_SECS: i64 = 90;
pub const PLAYGROUND_JOB_TTL_SECS: i64 = 600;

pub const PLAYGROUND_MAX_INPUT_BYTES: usize = 4_096;
pub const PLAYGROUND_MAX_RAW_SUBMIT_BYTES: usize = 16_384;
pub const PLAYGROUND_MAX_RESULT_BYTES: usize = 32_768;
pub const PLAYGROUND_MAX_RESULT_DEPTH: usize = 12;
pub const PLAYGROUND_MAX_RESULT_NODES: usize = 1_024;
pub const PLAYGROUND_MAX_RAW_COMPLETE_BYTES: usize = 65_536;
pub const PLAYGROUND_MAX_RAW_HEARTBEAT_BYTES: usize = 16_384;
pub const PLAYGROUND_MAX_QUEUED_JOBS: usize = 32;
pub const PLAYGROUND_MAX_WAIT_MS: u64 = 15_000;
pub const PLAYGROUND_POLL_INTERVAL_MS: u64 = 2_000;

pub const PLAYGROUND_MAX_MODEL_CHARS: usize = 120;
pub const PLAYGROUND_MAX_CODEC_CHARS: usize = 120;
pub const PLAYGROUND_MAX_GPU_NAME_CHARS: usize = 120;
pub const PLAYGROUND_MAX_THOUGHT_CHARS: usize = 2_400;
pub const PLAYGROUND_MAX_CANDIDATE_CHARS: usize = 800;
pub const PLAYGROUND_MIN_ROUTE_CANDIDATES: usize = 2;
pub const PLAYGROUND_MAX_ROUTE_CANDIDATES: usize = 8;
pub const PLAYGROUND_MAX_QUERY_CHARS: usize = 600;
pub const PLAYGROUND_MAX_ERROR_CHARS: usize = 400;
pub const PLAYGROUND_MAX_WORKER_CODECS: usize = 8;
pub const PLAYGROUND_MAX_WORKER_SENDER_MODELS: usize = 12;

pub const PLAYGROUND_SUPPORTED_MODES: [&str; 3] = ["verbalize", "route", "dilemma_talk"];

const PLAYGROUND_WORKERS_ENV: &str = "NEURALESE_PLAYGROUND_WORKERS";
const PLAYGROUND_ORG_WORKERS_ENV: &str = "PLAYGROUND_ORG_WORKERS";
/// Explicit org treasury fallback worker used only when `NEURALESE_PLAYGROUND_WORKERS`
/// and `PLAYGROUND_ORG_WORKERS` are both unset (`HIGH-10`).
const DEFAULT_PLAYGROUND_ORG_WORKERS: &[&str] = &["CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY"];
const JOB_UPDATES_CHANNEL_CAPACITY: usize = 64;

#[derive(Debug, Error)]
pub enum PlaygroundError {
    #[error("bad request: {0}")]
    BadRequest(String),
    #[error("unauthorized: {0}")]
    Unauthorized(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("payload too large: {0}")]
    PayloadTooLarge(String),
    #[error("rate limited: {message}")]
    RateLimited {
        retry_after_secs: u64,
        message: String,
    },
    #[error("live gpu peer offline: {0}")]
    WorkerOffline(String),
    #[error("playground queue full: {0}")]
    QueueFull(String),
    #[error("internal error: {0}")]
    Internal(#[from] anyhow::Error),
}

impl PlaygroundError {
    pub fn reason(&self) -> &'static str {
        match self {
            Self::BadRequest(_) => "bad_request",
            Self::Unauthorized(_) => "unauthorized",
            Self::Forbidden(_) => "forbidden",
            Self::NotFound(_) => "not_found",
            Self::PayloadTooLarge(_) => "payload_too_large",
            Self::RateLimited { .. } => "rate_limited",
            Self::WorkerOffline(_) => "playground_worker_offline",
            Self::QueueFull(_) => "playground_queue_full",
            Self::Internal(_) => "internal_error",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaygroundMode {
    Verbalize,
    Route,
    DilemmaTalk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaygroundJobStatus {
    Queued,
    Running,
    Completed,
    Failed,
}

impl PlaygroundJobStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaygroundCompletionStatus {
    Completed,
    Failed,
}

impl From<PlaygroundCompletionStatus> for PlaygroundJobStatus {
    fn from(status: PlaygroundCompletionStatus) -> Self {
        match status {
            PlaygroundCompletionStatus::Completed => Self::Completed,
            PlaygroundCompletionStatus::Failed => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaygroundSubmitRequest {
    pub mode: PlaygroundMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidates: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaygroundSubmitResponse {
    pub job_id: String,
    pub status: PlaygroundJobStatus,
    pub poll_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaygroundHeartbeatRequest {
    pub gpu_name: String,
    #[serde(default)]
    pub codecs: Vec<String>,
    #[serde(default)]
    pub sender_models: Vec<String>,
    pub receiver_model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaygroundHeartbeatResponse {
    pub ok: bool,
    pub wallet: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaygroundCompleteRequest {
    pub status: PlaygroundCompletionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaygroundCompleteResponse {
    pub ok: bool,
    pub job_id: String,
    pub status: PlaygroundJobStatus,
    pub worker_wallet: String,
    pub completed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaygroundWorkerView {
    pub wallet: String,
    pub gpu_name: String,
    pub codecs: Vec<String>,
    pub sender_models: Vec<String>,
    pub receiver_model: String,
    pub last_seen_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub queue_depth: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaygroundStatusResponse {
    pub live_workers: usize,
    pub queued_jobs: usize,
    pub workers: Vec<PlaygroundWorkerView>,
    pub max_input_bytes: usize,
    pub supported_modes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaygroundJobView {
    pub job_id: String,
    pub status: PlaygroundJobStatus,
    pub mode: PlaygroundMode,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_wallet: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaygroundJob {
    pub job_id: String,
    pub status: PlaygroundJobStatus,
    pub mode: PlaygroundMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidates: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_wallet: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaygroundClaimResponse {
    pub job: Option<PlaygroundJob>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PlaygroundWorkerDoc {
    wallet: String,
    gpu_name: String,
    #[serde(default)]
    codecs: Vec<String>,
    #[serde(default)]
    sender_models: Vec<String>,
    receiver_model: String,
    last_seen_at: FirestoreTimestamp,
    expires_at: FirestoreTimestamp,
}

/// Firestore document for a Live Neuralese Playground relay job.
///
/// `result_json` stores the compact serialized `result` JSON string (`<= 32 KiB`)
/// so nested arrays (e.g., similarity matrices or token heatmaps) round-trip
/// losslessly without triggering Firestore's prohibition on nested array fields.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PlaygroundJobDoc {
    job_id: String,
    status: PlaygroundJobStatus,
    mode: PlaygroundMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sender_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    codec_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thought_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    candidates: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    query: Option<String>,
    created_at: FirestoreTimestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claimed_at: Option<FirestoreTimestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    completed_at: Option<FirestoreTimestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    worker_wallet: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result_json: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    expires_at: FirestoreTimestamp,
}

impl PlaygroundJobDoc {
    fn decoded_result(&self) -> Option<serde_json::Value> {
        self.result_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
    }

    fn to_public_view(&self) -> PlaygroundJobView {
        PlaygroundJobView {
            job_id: self.job_id.clone(),
            status: self.status,
            mode: self.mode,
            created_at: self.created_at.0,
            claimed_at: self.claimed_at.as_ref().map(|t| t.0),
            completed_at: self.completed_at.as_ref().map(|t| t.0),
            worker_wallet: self.worker_wallet.clone(),
            result: self.decoded_result(),
            error: self.error.clone(),
        }
    }

    fn to_worker_job(&self) -> PlaygroundJob {
        PlaygroundJob {
            job_id: self.job_id.clone(),
            status: self.status,
            mode: self.mode,
            sender_model: self.sender_model.clone(),
            codec_id: self.codec_id.clone(),
            thought_text: self.thought_text.clone(),
            candidates: self.candidates.clone(),
            query: self.query.clone(),
            created_at: self.created_at.0,
            claimed_at: self.claimed_at.as_ref().map(|t| t.0),
            completed_at: self.completed_at.as_ref().map(|t| t.0),
            worker_wallet: self.worker_wallet.clone(),
            result: self.decoded_result(),
            error: self.error.clone(),
        }
    }
}

#[derive(Default)]
struct InMemoryPlaygroundStore {
    workers: HashMap<String, PlaygroundWorkerDoc>,
    jobs: HashMap<String, PlaygroundJobDoc>,
}

/// Sanitize a canonical CAIP-10 wallet into a safe Firestore document ID.
pub fn sanitize_worker_doc_id(wallet_caip10: &str) -> String {
    wallet_caip10
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Parse `NEURALESE_PLAYGROUND_WORKERS` (comma-separated Solana pubkeys, EVM
/// `0x` addresses, or CAIP-10 addresses) into normalized CAIP-10 addresses.
/// Invalid entries are skipped with a warning so typos never break startup.
pub fn parse_playground_workers(raw: &str) -> HashSet<String> {
    let mut set = HashSet::new();
    for entry in raw.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        match inbox::mailbox_address(entry) {
            Ok(caip10) => {
                set.insert(caip10);
            }
            Err(err) => {
                tracing::warn!(
                    entry,
                    error = %err,
                    "NEURALESE_PLAYGROUND_WORKERS entry is not a valid wallet — skipped"
                );
            }
        }
    }
    if !set.is_empty() {
        tracing::info!(
            count = set.len(),
            "live neuralese playground worker allowlist loaded"
        );
    }
    set
}

fn load_workers_from_env() -> HashSet<String> {
    let mut set = HashSet::new();
    if let Ok(raw) = std::env::var(PLAYGROUND_WORKERS_ENV) {
        set.extend(parse_playground_workers(&raw));
    }
    if let Ok(raw) = std::env::var(PLAYGROUND_ORG_WORKERS_ENV) {
        set.extend(parse_playground_workers(&raw));
    }
    if set.is_empty() {
        for &org_wallet in DEFAULT_PLAYGROUND_ORG_WORKERS {
            if let Ok(caip10) = inbox::mailbox_address(org_wallet) {
                set.insert(caip10);
            }
        }
    }
    set
}

fn is_worker_live(worker: &PlaygroundWorkerDoc, now: DateTime<Utc>) -> bool {
    let cutoff = now
        .checked_sub_signed(Duration::seconds(PLAYGROUND_WORKER_LIVE_WINDOW_SECS))
        .unwrap_or(now);
    worker.expires_at.0 > now && worker.last_seen_at.0 >= cutoff
}

fn validate_job_id(job_id: &str) -> Result<(), PlaygroundError> {
    if job_id.is_empty()
        || job_id.len() > 128
        || !job_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(PlaygroundError::BadRequest(
            "invalid job_id: expected 1..=128 ASCII characters matching [A-Za-z0-9_-]".into(),
        ));
    }
    Ok(())
}

pub fn validate_submit_request(req: &PlaygroundSubmitRequest) -> Result<(), PlaygroundError> {
    let serialized_len = serde_json::to_vec(req)
        .map_err(|e| PlaygroundError::BadRequest(format!("invalid payload: {e}")))?
        .len();
    if serialized_len > PLAYGROUND_MAX_INPUT_BYTES {
        return Err(PlaygroundError::PayloadTooLarge(format!(
            "playground input exceeds {PLAYGROUND_MAX_INPUT_BYTES} bytes (got {serialized_len} bytes)"
        )));
    }
    if let Some(ref model) = req.sender_model {
        if model.chars().count() > PLAYGROUND_MAX_MODEL_CHARS {
            return Err(PlaygroundError::BadRequest(format!(
                "sender_model exceeds {PLAYGROUND_MAX_MODEL_CHARS} characters"
            )));
        }
    }
    if let Some(ref codec) = req.codec_id {
        if codec.chars().count() > PLAYGROUND_MAX_CODEC_CHARS {
            return Err(PlaygroundError::BadRequest(format!(
                "codec_id exceeds {PLAYGROUND_MAX_CODEC_CHARS} characters"
            )));
        }
    }
    if let Some(ref thought) = req.thought_text {
        if thought.chars().count() > PLAYGROUND_MAX_THOUGHT_CHARS {
            return Err(PlaygroundError::BadRequest(format!(
                "thought_text exceeds {PLAYGROUND_MAX_THOUGHT_CHARS} characters"
            )));
        }
    }
    if let Some(ref query) = req.query {
        if query.chars().count() > PLAYGROUND_MAX_QUERY_CHARS {
            return Err(PlaygroundError::BadRequest(format!(
                "query exceeds {PLAYGROUND_MAX_QUERY_CHARS} characters"
            )));
        }
    }
    if let Some(ref candidates) = req.candidates {
        if candidates.len() > PLAYGROUND_MAX_ROUTE_CANDIDATES {
            return Err(PlaygroundError::BadRequest(format!(
                "candidates must contain at most {PLAYGROUND_MAX_ROUTE_CANDIDATES} items"
            )));
        }
        for (idx, item) in candidates.iter().enumerate() {
            if item.chars().count() > PLAYGROUND_MAX_CANDIDATE_CHARS {
                return Err(PlaygroundError::BadRequest(format!(
                    "candidates[{idx}] exceeds {PLAYGROUND_MAX_CANDIDATE_CHARS} characters"
                )));
            }
        }
    }

    match req.mode {
        PlaygroundMode::Verbalize | PlaygroundMode::DilemmaTalk => {
            let has_thought = req
                .thought_text
                .as_deref()
                .map(str::trim)
                .is_some_and(|s| !s.is_empty());
            if !has_thought {
                return Err(PlaygroundError::BadRequest(
                    "verbalize and dilemma_talk modes require a non-empty thought_text".into(),
                ));
            }
        }
        PlaygroundMode::Route => {
            let candidates = req.candidates.as_deref().ok_or_else(|| {
                PlaygroundError::BadRequest(
                    "route mode requires 2..=8 non-empty candidates and a non-empty query".into(),
                )
            })?;
            if !(PLAYGROUND_MIN_ROUTE_CANDIDATES..=PLAYGROUND_MAX_ROUTE_CANDIDATES)
                .contains(&candidates.len())
            {
                return Err(PlaygroundError::BadRequest(format!(
                    "route mode requires {PLAYGROUND_MIN_ROUTE_CANDIDATES}..={PLAYGROUND_MAX_ROUTE_CANDIDATES} candidates (got {})",
                    candidates.len()
                )));
            }
            if candidates.iter().any(|c| c.trim().is_empty()) {
                return Err(PlaygroundError::BadRequest(
                    "route mode candidates must all be non-empty strings".into(),
                ));
            }
            let has_query = req
                .query
                .as_deref()
                .map(str::trim)
                .is_some_and(|s| !s.is_empty());
            if !has_query {
                return Err(PlaygroundError::BadRequest(
                    "route mode requires a non-empty query".into(),
                ));
            }
        }
    }

    Ok(())
}

pub fn validate_heartbeat_request(req: &PlaygroundHeartbeatRequest) -> Result<(), PlaygroundError> {
    let gpu = req.gpu_name.trim();
    if gpu.is_empty() || gpu.chars().count() > PLAYGROUND_MAX_GPU_NAME_CHARS {
        return Err(PlaygroundError::BadRequest(format!(
            "gpu_name must be 1..={PLAYGROUND_MAX_GPU_NAME_CHARS} characters"
        )));
    }
    let receiver = req.receiver_model.trim();
    if receiver.is_empty() || receiver.chars().count() > PLAYGROUND_MAX_MODEL_CHARS {
        return Err(PlaygroundError::BadRequest(format!(
            "receiver_model must be 1..={PLAYGROUND_MAX_MODEL_CHARS} characters"
        )));
    }
    if req.codecs.len() > PLAYGROUND_MAX_WORKER_CODECS {
        return Err(PlaygroundError::BadRequest(format!(
            "codecs must contain at most {PLAYGROUND_MAX_WORKER_CODECS} entries"
        )));
    }
    for (idx, codec) in req.codecs.iter().enumerate() {
        let trimmed = codec.trim();
        if trimmed.is_empty() || trimmed.chars().count() > PLAYGROUND_MAX_CODEC_CHARS {
            return Err(PlaygroundError::BadRequest(format!(
                "codecs[{idx}] must be 1..={PLAYGROUND_MAX_CODEC_CHARS} characters"
            )));
        }
    }
    if req.sender_models.len() > PLAYGROUND_MAX_WORKER_SENDER_MODELS {
        return Err(PlaygroundError::BadRequest(format!(
            "sender_models must contain at most {PLAYGROUND_MAX_WORKER_SENDER_MODELS} entries"
        )));
    }
    for (idx, model) in req.sender_models.iter().enumerate() {
        let trimmed = model.trim();
        if trimmed.is_empty() || trimmed.chars().count() > PLAYGROUND_MAX_MODEL_CHARS {
            return Err(PlaygroundError::BadRequest(format!(
                "sender_models[{idx}] must be 1..={PLAYGROUND_MAX_MODEL_CHARS} characters"
            )));
        }
    }
    Ok(())
}

fn validate_result_json_shape(
    value: &serde_json::Value,
    depth: usize,
    nodes: &mut usize,
) -> Result<(), PlaygroundError> {
    if depth > PLAYGROUND_MAX_RESULT_DEPTH {
        return Err(PlaygroundError::BadRequest(format!(
            "playground result nesting depth exceeds {PLAYGROUND_MAX_RESULT_DEPTH}"
        )));
    }
    *nodes = nodes.saturating_add(1);
    if *nodes > PLAYGROUND_MAX_RESULT_NODES {
        return Err(PlaygroundError::BadRequest(format!(
            "playground result exceeds {PLAYGROUND_MAX_RESULT_NODES} JSON nodes"
        )));
    }
    match value {
        serde_json::Value::Object(map) => {
            let next_depth = depth.saturating_add(1);
            for v in map.values() {
                validate_result_json_shape(v, next_depth, nodes)?;
            }
        }
        serde_json::Value::Array(items) => {
            let next_depth = depth.saturating_add(1);
            for item in items {
                validate_result_json_shape(item, next_depth, nodes)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn validate_and_encode_complete_request(
    req: &PlaygroundCompleteRequest,
) -> Result<(Option<String>, Option<String>), PlaygroundError> {
    let result_json = match &req.result {
        Some(value) => {
            if !value.is_object() {
                return Err(PlaygroundError::BadRequest(
                    "playground result must be a JSON object".into(),
                ));
            }
            let mut nodes = 0usize;
            validate_result_json_shape(value, 0, &mut nodes)?;
            let encoded = serde_json::to_string(value)
                .map_err(|e| PlaygroundError::BadRequest(format!("invalid result JSON: {e}")))?;
            if encoded.len() > PLAYGROUND_MAX_RESULT_BYTES {
                return Err(PlaygroundError::PayloadTooLarge(format!(
                    "playground result exceeds {PLAYGROUND_MAX_RESULT_BYTES} bytes (got {} bytes)",
                    encoded.len()
                )));
            }
            Some(encoded)
        }
        None => None,
    };
    let error = match &req.error {
        Some(err_text) => {
            if err_text.chars().count() > PLAYGROUND_MAX_ERROR_CHARS {
                return Err(PlaygroundError::BadRequest(format!(
                    "error message exceeds {PLAYGROUND_MAX_ERROR_CHARS} characters"
                )));
            }
            Some(err_text.clone())
        }
        None => None,
    };
    Ok((result_json, error))
}

pub struct PlaygroundService {
    db: Option<Arc<FirestoreDb>>,
    worker_allowlist: HashSet<String>,
    mem_store: Mutex<InMemoryPlaygroundStore>,
    job_queued_notify: Notify,
    job_updates_tx: broadcast::Sender<String>,
}

impl PlaygroundService {
    pub fn new(db: Option<Arc<FirestoreDb>>, _inbox: Arc<Inbox>) -> Self {
        let worker_allowlist = load_workers_from_env();
        let (job_updates_tx, _) = broadcast::channel(JOB_UPDATES_CHANNEL_CAPACITY);
        Self {
            db,
            worker_allowlist,
            mem_store: Mutex::new(InMemoryPlaygroundStore::default()),
            job_queued_notify: Notify::new(),
            job_updates_tx,
        }
    }

    #[cfg(test)]
    pub fn new_with_workers<I, S>(
        db: Option<Arc<FirestoreDb>>,
        _inbox: Arc<Inbox>,
        workers: I,
    ) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut worker_allowlist = HashSet::new();
        for raw in workers {
            if let Ok(caip10) = inbox::mailbox_address(raw.as_ref()) {
                worker_allowlist.insert(caip10);
            }
        }
        let (job_updates_tx, _) = broadcast::channel(JOB_UPDATES_CHANNEL_CAPACITY);
        Self {
            db,
            worker_allowlist,
            mem_store: Mutex::new(InMemoryPlaygroundStore::default()),
            job_queued_notify: Notify::new(),
            job_updates_tx,
        }
    }

    /// Returns `true` iff `wallet_caip10` is explicitly authorized to act as a
    /// Live GPU Peer for the Live Neuralese Playground (listed in
    /// `NEURALESE_PLAYGROUND_WORKERS` or the org fallback allowlist — `HIGH-10`).
    /// Never grants wildcard access to arbitrary `SenderTier::Reputable` wallets.
    pub async fn is_authorized_playground_worker(&self, wallet_caip10: &str) -> bool {
        if is_valid_guest_principal(wallet_caip10) {
            return false;
        }
        let canonical = inbox::canonical_identity_key(wallet_caip10);
        self.worker_allowlist.contains(&canonical)
    }

    pub async fn status(&self) -> Result<PlaygroundStatusResponse, PlaygroundError> {
        let now = Utc::now();
        let workers = self.list_live_workers(now).await?;
        let queued_jobs = self.list_queued_jobs(now).await?.len();
        let views: Vec<PlaygroundWorkerView> = workers
            .into_iter()
            .map(|w| PlaygroundWorkerView {
                wallet: w.wallet,
                gpu_name: w.gpu_name,
                codecs: w.codecs,
                sender_models: w.sender_models,
                receiver_model: w.receiver_model,
                last_seen_at: w.last_seen_at.0,
                expires_at: w.expires_at.0,
                queue_depth: queued_jobs,
            })
            .collect();
        Ok(PlaygroundStatusResponse {
            live_workers: views.len(),
            queued_jobs,
            workers: views,
            max_input_bytes: PLAYGROUND_MAX_INPUT_BYTES,
            supported_modes: PLAYGROUND_SUPPORTED_MODES
                .iter()
                .map(|m| (*m).to_string())
                .collect(),
        })
    }

    pub async fn heartbeat(
        &self,
        worker_caip10: &str,
        req: PlaygroundHeartbeatRequest,
    ) -> Result<PlaygroundHeartbeatResponse, PlaygroundError> {
        validate_heartbeat_request(&req)?;
        let now = Utc::now();
        let expires_at = now
            .checked_add_signed(Duration::seconds(PLAYGROUND_WORKER_TTL_SECS))
            .unwrap_or(now);
        let doc = PlaygroundWorkerDoc {
            wallet: worker_caip10.to_string(),
            gpu_name: req.gpu_name.trim().to_string(),
            codecs: req
                .codecs
                .into_iter()
                .map(|c| c.trim().to_string())
                .collect(),
            sender_models: req
                .sender_models
                .into_iter()
                .map(|m| m.trim().to_string())
                .collect(),
            receiver_model: req.receiver_model.trim().to_string(),
            last_seen_at: FirestoreTimestamp(now),
            expires_at: FirestoreTimestamp(expires_at),
        };
        self.save_worker(&doc).await?;
        Ok(PlaygroundHeartbeatResponse {
            ok: true,
            wallet: doc.wallet,
            expires_at,
        })
    }

    pub async fn submit_job(
        &self,
        req: PlaygroundSubmitRequest,
    ) -> Result<PlaygroundSubmitResponse, PlaygroundError> {
        validate_submit_request(&req)?;
        let now = Utc::now();

        let live_workers = self.list_live_workers(now).await?;
        if live_workers.is_empty() {
            return Err(PlaygroundError::WorkerOffline(
                "no Live GPU Peer is currently online for the Live Neuralese Playground".into(),
            ));
        }

        let queued_jobs = self.list_queued_jobs(now).await?;
        if queued_jobs.len() >= PLAYGROUND_MAX_QUEUED_JOBS {
            return Err(PlaygroundError::QueueFull(format!(
                "Live Neuralese Playground queue reached {PLAYGROUND_MAX_QUEUED_JOBS} queued jobs"
            )));
        }

        let job_id = format!("pg_{}", uuid::Uuid::new_v4().simple());
        let expires_at = now
            .checked_add_signed(Duration::seconds(PLAYGROUND_JOB_TTL_SECS))
            .unwrap_or(now);
        let doc = PlaygroundJobDoc {
            job_id: job_id.clone(),
            status: PlaygroundJobStatus::Queued,
            mode: req.mode,
            sender_model: req.sender_model,
            codec_id: req.codec_id,
            thought_text: req.thought_text,
            candidates: req.candidates,
            query: req.query,
            created_at: FirestoreTimestamp(now),
            claimed_at: None,
            completed_at: None,
            worker_wallet: None,
            result_json: None,
            error: None,
            expires_at: FirestoreTimestamp(expires_at),
        };
        self.save_job(&doc).await?;
        self.job_queued_notify.notify_waiters();

        Ok(PlaygroundSubmitResponse {
            poll_url: format!("/v1/comms/latent/playground/{job_id}"),
            job_id,
            status: PlaygroundJobStatus::Queued,
        })
    }

    pub async fn get_job(
        &self,
        job_id: &str,
        wait_ms: u64,
    ) -> Result<PlaygroundJobView, PlaygroundError> {
        validate_job_id(job_id)?;
        let clamped_wait_ms = wait_ms.min(PLAYGROUND_MAX_WAIT_MS);
        let deadline = Instant::now()
            .checked_add(StdDuration::from_millis(clamped_wait_ms))
            .unwrap_or_else(Instant::now);

        // Subscribe BEFORE initial read so same-instance completion events
        // emitted concurrently with the first Firestore read are never missed.
        let mut rx = if clamped_wait_ms > 0 {
            Some(self.job_updates_tx.subscribe())
        } else {
            None
        };

        let mut job = self.load_active_job(job_id).await?;
        if job.status.is_terminal() || clamped_wait_ms == 0 {
            return Ok(job.to_public_view());
        }

        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let step = remaining.min(StdDuration::from_millis(PLAYGROUND_POLL_INTERVAL_MS));
            if let Some(ref mut updates) = rx {
                let _ = tokio::time::timeout(step, wait_for_job_update(updates, job_id)).await;
            } else {
                tokio::time::sleep(step).await;
            }
            job = self.load_active_job(job_id).await?;
            if job.status.is_terminal() {
                return Ok(job.to_public_view());
            }
        }

        Ok(job.to_public_view())
    }

    pub async fn claim_job(
        &self,
        worker_caip10: &str,
        wait_ms: u64,
    ) -> Result<PlaygroundClaimResponse, PlaygroundError> {
        let clamped_wait_ms = wait_ms.min(PLAYGROUND_MAX_WAIT_MS);
        self.refresh_worker_heartbeat(worker_caip10).await?;

        let deadline = Instant::now()
            .checked_add(StdDuration::from_millis(clamped_wait_ms))
            .unwrap_or_else(Instant::now);

        loop {
            // Register Notify waiter BEFORE checking storage so a concurrent
            // submit_job on this instance wakes us immediately without waiting 300ms.
            let mut notified = if clamped_wait_ms > 0 {
                let mut fut = Box::pin(self.job_queued_notify.notified());
                fut.as_mut().enable();
                Some(fut)
            } else {
                None
            };

            if let Some(claimed) = self.try_claim_oldest_queued_job(worker_caip10).await? {
                return Ok(PlaygroundClaimResponse {
                    job: Some(claimed.to_worker_job()),
                });
            }

            if clamped_wait_ms == 0 || Instant::now() >= deadline {
                return Ok(PlaygroundClaimResponse { job: None });
            }

            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(PlaygroundClaimResponse { job: None });
            }
            let step = remaining.min(StdDuration::from_millis(PLAYGROUND_POLL_INTERVAL_MS));
            if let Some(fut) = notified.take() {
                let _ = tokio::time::timeout(step, fut).await;
            } else {
                tokio::time::sleep(step).await;
            }
        }
    }

    pub async fn complete_job(
        &self,
        worker_caip10: &str,
        job_id: &str,
        req: PlaygroundCompleteRequest,
    ) -> Result<PlaygroundCompleteResponse, PlaygroundError> {
        validate_job_id(job_id)?;
        let (result_json, error) = validate_and_encode_complete_request(&req)?;
        let final_status: PlaygroundJobStatus = req.status.into();
        let now = Utc::now();

        let completed = self
            .persist_job_completion(worker_caip10, job_id, final_status, result_json, error, now)
            .await?;

        let _ = self.job_updates_tx.send(completed.job_id.clone());

        Ok(PlaygroundCompleteResponse {
            ok: true,
            job_id: completed.job_id,
            status: completed.status,
            worker_wallet: worker_caip10.to_string(),
            completed_at: now,
        })
    }

    // -----------------------------------------------------------------------
    // Storage adapters (Firestore with in-memory fallback when `db` is `None`)
    // -----------------------------------------------------------------------

    async fn load_active_job(&self, job_id: &str) -> Result<PlaygroundJobDoc, PlaygroundError> {
        let now = Utc::now();
        let doc = self.load_job(job_id).await?;
        match doc {
            Some(job) if job.expires_at.0 > now => Ok(job),
            _ => Err(PlaygroundError::NotFound(format!(
                "playground job `{job_id}` not found or expired"
            ))),
        }
    }

    async fn save_worker(&self, doc: &PlaygroundWorkerDoc) -> Result<(), PlaygroundError> {
        let doc_id = sanitize_worker_doc_id(&doc.wallet);
        let Some(ref db) = self.db else {
            self.mem_store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .workers
                .insert(doc_id, doc.clone());
            return Ok(());
        };
        db.fluent()
            .update()
            .in_col(PLAYGROUND_WORKERS_COLLECTION)
            .document_id(&doc_id)
            .object(doc)
            .execute::<PlaygroundWorkerDoc>()
            .await
            .context("write neuralese_playground_workers")?;
        Ok(())
    }

    async fn refresh_worker_heartbeat(&self, worker_caip10: &str) -> Result<(), PlaygroundError> {
        let doc_id = sanitize_worker_doc_id(worker_caip10);
        let now = Utc::now();
        let expires_at = now
            .checked_add_signed(Duration::seconds(PLAYGROUND_WORKER_TTL_SECS))
            .unwrap_or(now);

        let Some(ref db) = self.db else {
            let mut store = self.mem_store.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(worker) = store.workers.get_mut(&doc_id) {
                worker.last_seen_at = FirestoreTimestamp(now);
                worker.expires_at = FirestoreTimestamp(expires_at);
            }
            return Ok(());
        };

        let existing: Option<PlaygroundWorkerDoc> = db
            .fluent()
            .select()
            .by_id_in(PLAYGROUND_WORKERS_COLLECTION)
            .obj()
            .one(&doc_id)
            .await
            .context("read neuralese_playground_workers for refresh")?;
        if let Some(mut worker) = existing {
            worker.last_seen_at = FirestoreTimestamp(now);
            worker.expires_at = FirestoreTimestamp(expires_at);
            db.fluent()
                .update()
                .in_col(PLAYGROUND_WORKERS_COLLECTION)
                .document_id(&doc_id)
                .object(&worker)
                .execute::<PlaygroundWorkerDoc>()
                .await
                .context("refresh neuralese_playground_workers heartbeat")?;
        }
        Ok(())
    }

    async fn list_live_workers(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<PlaygroundWorkerDoc>, PlaygroundError> {
        let mut workers: Vec<PlaygroundWorkerDoc> = match &self.db {
            None => self
                .mem_store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .workers
                .values()
                .filter(|w| is_worker_live(w, now))
                .cloned()
                .collect(),
            Some(db) => {
                let raw: Vec<PlaygroundWorkerDoc> = db
                    .fluent()
                    .select()
                    .from(PLAYGROUND_WORKERS_COLLECTION)
                    .filter(|q| q.field("expires_at").greater_than(FirestoreTimestamp(now)))
                    .limit(100)
                    .obj()
                    .query()
                    .await
                    .context("query live neuralese_playground_workers")?;
                raw.into_iter().filter(|w| is_worker_live(w, now)).collect()
            }
        };
        workers.sort_by(|a, b| {
            b.last_seen_at
                .0
                .cmp(&a.last_seen_at.0)
                .then_with(|| a.wallet.cmp(&b.wallet))
        });
        Ok(workers)
    }

    async fn save_job(&self, doc: &PlaygroundJobDoc) -> Result<(), PlaygroundError> {
        let Some(ref db) = self.db else {
            self.mem_store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .jobs
                .insert(doc.job_id.clone(), doc.clone());
            return Ok(());
        };
        db.fluent()
            .update()
            .in_col(PLAYGROUND_JOBS_COLLECTION)
            .document_id(&doc.job_id)
            .object(doc)
            .execute::<PlaygroundJobDoc>()
            .await
            .context("write neuralese_playground_jobs")?;
        Ok(())
    }

    async fn load_job(&self, job_id: &str) -> Result<Option<PlaygroundJobDoc>, PlaygroundError> {
        let Some(ref db) = self.db else {
            return Ok(self
                .mem_store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .jobs
                .get(job_id)
                .cloned());
        };
        let doc: Option<PlaygroundJobDoc> = db
            .fluent()
            .select()
            .by_id_in(PLAYGROUND_JOBS_COLLECTION)
            .obj()
            .one(job_id)
            .await
            .context("read neuralese_playground_jobs")?;
        Ok(doc)
    }

    async fn mark_expired_job_failed(
        db: &FirestoreDb,
        mut doc: PlaygroundJobDoc,
        now: DateTime<Utc>,
    ) {
        doc.status = PlaygroundJobStatus::Failed;
        doc.completed_at = Some(FirestoreTimestamp(now));
        doc.error = Some("expired".to_string());
        if let Err(e) = db
            .fluent()
            .update()
            .in_col(PLAYGROUND_JOBS_COLLECTION)
            .document_id(&doc.job_id)
            .object(&doc)
            .execute::<PlaygroundJobDoc>()
            .await
        {
            tracing::warn!(
                job_id = %doc.job_id,
                error = %e,
                "best-effort expiration cleanup failed for playground job"
            );
        }
    }

    async fn list_queued_jobs(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<PlaygroundJobDoc>, PlaygroundError> {
        let mut jobs: Vec<PlaygroundJobDoc> = match &self.db {
            None => {
                let mut store = self.mem_store.lock().unwrap_or_else(|p| p.into_inner());
                let mut active = Vec::new();
                for job in store.jobs.values_mut() {
                    if job.status == PlaygroundJobStatus::Queued {
                        if job.expires_at.0 <= now {
                            job.status = PlaygroundJobStatus::Failed;
                            job.completed_at = Some(FirestoreTimestamp(now));
                            job.error = Some("expired".to_string());
                        } else {
                            active.push(job.clone());
                        }
                    }
                }
                active
            }
            Some(db) => {
                // HIGH-21: Filter `expires_at > now` inside Firestore so expired
                // queued docs cannot saturate the limit(64) scan window and starve
                // fresh submissions. Falls back gracefully if the composite index
                // `(status, expires_at)` is still building, expiring stale docs as encountered.
                let indexed = db
                    .fluent()
                    .select()
                    .from(PLAYGROUND_JOBS_COLLECTION)
                    .filter(|q| {
                        q.for_all([
                            q.field("status").eq("queued"),
                            q.field("expires_at").greater_than(FirestoreTimestamp(now)),
                        ])
                    })
                    .limit(64)
                    .obj::<PlaygroundJobDoc>()
                    .query()
                    .await;
                match indexed {
                    Ok(raw) => raw.into_iter().filter(|j| j.expires_at.0 > now).collect(),
                    Err(err) => {
                        let msg = err.to_string();
                        if !is_missing_firestore_index_error(&msg) {
                            return Err(anyhow::Error::new(err)
                                .context("query queued neuralese_playground_jobs")
                                .into());
                        }
                        tracing::warn!(
                            error = %msg,
                            "composite index on neuralese_playground_jobs(status, expires_at) missing; falling back to single-field query with expiry sweep"
                        );
                        let raw: Vec<PlaygroundJobDoc> = db
                            .fluent()
                            .select()
                            .from(PLAYGROUND_JOBS_COLLECTION)
                            .filter(|q| q.field("status").eq("queued"))
                            .limit(64)
                            .obj()
                            .query()
                            .await
                            .context("fallback query queued neuralese_playground_jobs")?;
                        let mut active = Vec::new();
                        for job in raw {
                            if job.expires_at.0 <= now {
                                Self::mark_expired_job_failed(db, job, now).await;
                            } else {
                                active.push(job);
                            }
                        }
                        active
                    }
                }
            }
        };
        jobs.sort_by(|a, b| {
            a.created_at
                .0
                .cmp(&b.created_at.0)
                .then_with(|| a.job_id.cmp(&b.job_id))
        });
        Ok(jobs)
    }

    async fn try_claim_oldest_queued_job(
        &self,
        worker_caip10: &str,
    ) -> Result<Option<PlaygroundJobDoc>, PlaygroundError> {
        let now = Utc::now();
        let Some(ref db) = self.db else {
            let mut store = self.mem_store.lock().unwrap_or_else(|p| p.into_inner());
            for job in store.jobs.values_mut() {
                if job.status == PlaygroundJobStatus::Queued && job.expires_at.0 <= now {
                    job.status = PlaygroundJobStatus::Failed;
                    job.completed_at = Some(FirestoreTimestamp(now));
                    job.error = Some("expired".to_string());
                }
            }
            let oldest_id = store
                .jobs
                .values()
                .filter(|j| j.status == PlaygroundJobStatus::Queued && j.expires_at.0 > now)
                .min_by(|a, b| {
                    a.created_at
                        .0
                        .cmp(&b.created_at.0)
                        .then_with(|| a.job_id.cmp(&b.job_id))
                })
                .map(|j| j.job_id.clone());
            let Some(job_id) = oldest_id else {
                return Ok(None);
            };
            if let Some(job) = store.jobs.get_mut(&job_id) {
                job.status = PlaygroundJobStatus::Running;
                job.worker_wallet = Some(worker_caip10.to_string());
                job.claimed_at = Some(FirestoreTimestamp(now));
                return Ok(Some(job.clone()));
            }
            return Ok(None);
        };

        let candidates = self.list_queued_jobs(now).await?;
        for candidate in candidates {
            let jid = candidate.job_id.clone();
            let worker = worker_caip10.to_string();
            let claimed: Option<PlaygroundJobDoc> = db
                .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                    move |tx_db, tx| {
                        let jid = jid.clone();
                        let worker = worker.clone();
                        Box::pin(async move {
                            let existing: Option<PlaygroundJobDoc> = tx_db
                                .fluent()
                                .select()
                                .by_id_in(PLAYGROUND_JOBS_COLLECTION)
                                .obj()
                                .one(&jid)
                                .await
                                .map_err(backoff::Error::Permanent)?;
                            let Some(mut doc) = existing else {
                                return Ok(None);
                            };
                            if doc.status != PlaygroundJobStatus::Queued {
                                return Ok(None);
                            }
                            if doc.expires_at.0 <= now {
                                doc.status = PlaygroundJobStatus::Failed;
                                doc.completed_at = Some(FirestoreTimestamp(now));
                                doc.error = Some("expired".to_string());
                                tx_db
                                    .fluent()
                                    .update()
                                    .in_col(PLAYGROUND_JOBS_COLLECTION)
                                    .document_id(&jid)
                                    .object(&doc)
                                    .add_to_transaction(tx)
                                    .map_err(backoff::Error::Permanent)?;
                                return Ok(None);
                            }
                            doc.status = PlaygroundJobStatus::Running;
                            doc.worker_wallet = Some(worker);
                            doc.claimed_at = Some(FirestoreTimestamp(now));
                            tx_db
                                .fluent()
                                .update()
                                .in_col(PLAYGROUND_JOBS_COLLECTION)
                                .document_id(&jid)
                                .object(&doc)
                                .add_to_transaction(tx)
                                .map_err(backoff::Error::Permanent)?;
                            Ok(Some(doc))
                        })
                    },
                    firestore::FirestoreTransactionOptions::new()
                        .with_max_elapsed_time(Duration::seconds(10)),
                )
                .await
                .context("claim playground job transaction")?;
            if claimed.is_some() {
                return Ok(claimed);
            }
        }
        Ok(None)
    }

    async fn persist_job_completion(
        &self,
        worker_caip10: &str,
        job_id: &str,
        final_status: PlaygroundJobStatus,
        result_json: Option<String>,
        error: Option<String>,
        now: DateTime<Utc>,
    ) -> Result<PlaygroundJobDoc, PlaygroundError> {
        let Some(ref db) = self.db else {
            let mut store = self.mem_store.lock().unwrap_or_else(|p| p.into_inner());
            let Some(job) = store.jobs.get_mut(job_id) else {
                return Err(PlaygroundError::NotFound(format!(
                    "playground job `{job_id}` not found"
                )));
            };
            if job.expires_at.0 <= now {
                return Err(PlaygroundError::NotFound(format!(
                    "playground job `{job_id}` expired"
                )));
            }
            if job.worker_wallet.as_deref() != Some(worker_caip10) {
                return Err(PlaygroundError::Forbidden(
                    "only the claiming Live GPU Peer may complete this job".into(),
                ));
            }
            if job.status != PlaygroundJobStatus::Running {
                return Err(PlaygroundError::BadRequest(
                    "playground job is already finalized".into(),
                ));
            }
            job.status = final_status;
            job.completed_at = Some(FirestoreTimestamp(now));
            job.result_json = result_json;
            job.error = error;
            return Ok(job.clone());
        };

        let jid = job_id.to_string();
        let worker = worker_caip10.to_string();
        let outcome: Result<PlaygroundJobDoc, CompletionReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let jid = jid.clone();
                    let worker = worker.clone();
                    let result_json = result_json.clone();
                    let error = error.clone();
                    Box::pin(async move {
                        let existing: Option<PlaygroundJobDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(PLAYGROUND_JOBS_COLLECTION)
                            .obj()
                            .one(&jid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut doc) = existing else {
                            return Ok(Err(CompletionReject::NotFound(format!(
                                "playground job `{jid}` not found"
                            ))));
                        };
                        if doc.expires_at.0 <= now {
                            return Ok(Err(CompletionReject::NotFound(format!(
                                "playground job `{jid}` expired"
                            ))));
                        }
                        if doc.worker_wallet.as_deref() != Some(worker.as_str()) {
                            return Ok(Err(CompletionReject::Forbidden(
                                "only the claiming Live GPU Peer may complete this job".into(),
                            )));
                        }
                        if doc.status != PlaygroundJobStatus::Running {
                            return Ok(Err(CompletionReject::BadRequest(
                                "playground job is already finalized".into(),
                            )));
                        }
                        doc.status = final_status;
                        doc.completed_at = Some(FirestoreTimestamp(now));
                        doc.result_json = result_json;
                        doc.error = error;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(PLAYGROUND_JOBS_COLLECTION)
                            .document_id(&jid)
                            .object(&doc)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok(doc))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("complete playground job transaction")?;
        outcome.map_err(CompletionReject::into_error)
    }

    #[cfg(test)]
    pub fn expire_worker_for_test(&self, worker_caip10: &str, stale_secs: i64) {
        let doc_id = sanitize_worker_doc_id(worker_caip10);
        let stale_ts = Utc::now()
            .checked_sub_signed(Duration::seconds(stale_secs))
            .unwrap_or_else(Utc::now);
        let mut store = self.mem_store.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(worker) = store.workers.get_mut(&doc_id) {
            worker.last_seen_at = FirestoreTimestamp(stale_ts);
        }
    }

    #[cfg(test)]
    pub fn expire_job_for_test(&self, job_id: &str) {
        let stale_ts = Utc::now()
            .checked_sub_signed(Duration::seconds(10))
            .unwrap_or_else(Utc::now);
        let mut store = self.mem_store.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(job) = store.jobs.get_mut(job_id) {
            job.expires_at = FirestoreTimestamp(stale_ts);
        }
    }
}

fn is_missing_firestore_index_error(err_msg: &str) -> bool {
    let lower = err_msg.to_ascii_lowercase();
    lower.contains("failed_precondition")
        || lower.contains("requires an index")
        || lower.contains("create_composite")
}

enum CompletionReject {
    NotFound(String),
    Forbidden(String),
    BadRequest(String),
}

impl CompletionReject {
    fn into_error(self) -> PlaygroundError {
        match self {
            Self::NotFound(msg) => PlaygroundError::NotFound(msg),
            Self::Forbidden(msg) => PlaygroundError::Forbidden(msg),
            Self::BadRequest(msg) => PlaygroundError::BadRequest(msg),
        }
    }
}

async fn wait_for_job_update(rx: &mut broadcast::Receiver<String>, job_id: &str) {
    loop {
        match rx.recv().await {
            Ok(updated_id) if updated_id == job_id => return,
            Ok(_) => continue,
            Err(broadcast::error::RecvError::Lagged(_)) => return,
            Err(broadcast::error::RecvError::Closed) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sol_pk(seed: u8) -> String {
        solana_sdk::pubkey::Pubkey::new_from_array([seed; 32]).to_string()
    }

    #[test]
    fn parse_playground_workers_normalizes_solana_and_caip10_and_skips_invalid() {
        let pk1 = sol_pk(71);
        let pk2 = sol_pk(72);
        let caip2 = inbox::mailbox_address(&pk2).unwrap();
        let raw = format!(" {pk1} , not-a-wallet , {caip2} , ");
        let parsed = parse_playground_workers(&raw);
        assert_eq!(parsed.len(), 2);
        assert!(parsed.contains(&inbox::mailbox_address(&pk1).unwrap()));
        assert!(parsed.contains(&caip2));
    }

    #[test]
    fn sanitize_worker_doc_id_is_firestore_safe_and_distinct() {
        let caip1 = inbox::mailbox_address(&sol_pk(73)).unwrap();
        let caip2 = inbox::mailbox_address(&sol_pk(74)).unwrap();
        let id1 = sanitize_worker_doc_id(&caip1);
        let id2 = sanitize_worker_doc_id(&caip2);
        assert_ne!(id1, id2);
        assert!(id1
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'));
    }

    #[test]
    fn submit_validation_enforces_mode_requirements_and_4096b_limit() {
        let bad_verbalize = PlaygroundSubmitRequest {
            mode: PlaygroundMode::Verbalize,
            sender_model: None,
            codec_id: None,
            thought_text: Some("   ".into()),
            candidates: None,
            query: None,
        };
        assert!(matches!(
            validate_submit_request(&bad_verbalize),
            Err(PlaygroundError::BadRequest(_))
        ));

        let bad_route_one_candidate = PlaygroundSubmitRequest {
            mode: PlaygroundMode::Route,
            sender_model: None,
            codec_id: None,
            thought_text: None,
            candidates: Some(vec!["only one".into()]),
            query: Some("which one?".into()),
        };
        assert!(matches!(
            validate_submit_request(&bad_route_one_candidate),
            Err(PlaygroundError::BadRequest(_))
        ));

        // 8 candidates of 600 chars each pass per-item <= 800 chars, but total serialized > 4096 B.
        let oversized_route = PlaygroundSubmitRequest {
            mode: PlaygroundMode::Route,
            sender_model: None,
            codec_id: None,
            thought_text: None,
            candidates: Some(vec!["a".repeat(600); 8]),
            query: Some("pick best".into()),
        };
        assert!(matches!(
            validate_submit_request(&oversized_route),
            Err(PlaygroundError::PayloadTooLarge(_))
        ));
    }

    #[tokio::test]
    async fn stale_worker_past_90s_window_is_treated_as_offline() {
        let pk = sol_pk(75);
        let caip = inbox::mailbox_address(&pk).unwrap();
        let inbox = Arc::new(Inbox::new_for_test());
        let svc = PlaygroundService::new_with_workers(None, inbox, [&pk]);

        assert!(svc.is_authorized_playground_worker(&caip).await);
        svc.heartbeat(
            &caip,
            PlaygroundHeartbeatRequest {
                gpu_name: "NVIDIA RTX 4090".into(),
                codecs: vec!["platos-key/universal-qwen2.5-3b-kv64-v2".into()],
                sender_models: vec!["SmolLM2-1.7B-Instruct".into()],
                receiver_model: "Qwen2.5-3B-Instruct".into(),
            },
        )
        .await
        .unwrap();
        assert_eq!(svc.status().await.unwrap().live_workers, 1);

        svc.expire_worker_for_test(&caip, 95);
        assert_eq!(svc.status().await.unwrap().live_workers, 0);

        let err = svc
            .submit_job(PlaygroundSubmitRequest {
                mode: PlaygroundMode::Verbalize,
                sender_model: None,
                codec_id: None,
                thought_text: Some("cooperate in round 1".into()),
                candidates: None,
                query: None,
            })
            .await
            .unwrap_err();
        assert!(matches!(err, PlaygroundError::WorkerOffline(_)));
    }

    #[tokio::test]
    async fn claim_refreshes_worker_heartbeat_and_long_poll_wakes_immediately() {
        let pk = sol_pk(76);
        let caip = inbox::mailbox_address(&pk).unwrap();
        let inbox = Arc::new(Inbox::new_for_test());
        let svc = Arc::new(PlaygroundService::new_with_workers(None, inbox, [&pk]));

        svc.heartbeat(
            &caip,
            PlaygroundHeartbeatRequest {
                gpu_name: "NVIDIA RTX 4090".into(),
                codecs: vec!["platos-key/universal-qwen2.5-3b-kv64-v2".into()],
                sender_models: vec!["SmolLM2-1.7B-Instruct".into()],
                receiver_model: "Qwen2.5-3B-Instruct".into(),
            },
        )
        .await
        .unwrap();

        // Mark worker stale (>90s), then call claim -> heartbeat is refreshed and worker is live again.
        svc.expire_worker_for_test(&caip, 95);
        assert_eq!(svc.status().await.unwrap().live_workers, 0);
        let empty = svc.claim_job(&caip, 0).await.unwrap();
        assert!(empty.job.is_none());
        assert_eq!(svc.status().await.unwrap().live_workers, 1);

        // Spawn a worker long-polling claim(wait_ms = 5000), then submit a job -> instant wakeup.
        let svc_claim = Arc::clone(&svc);
        let worker_caip = caip.clone();
        let claim_task =
            tokio::spawn(async move { svc_claim.claim_job(&worker_caip, 5_000).await });
        tokio::time::sleep(StdDuration::from_millis(40)).await;

        let submitted = svc
            .submit_job(PlaygroundSubmitRequest {
                mode: PlaygroundMode::DilemmaTalk,
                sender_model: Some("SmolLM2-1.7B-Instruct".into()),
                codec_id: Some("platos-key/universal-qwen2.5-3b-kv64-v2".into()),
                thought_text: Some("Split the pool in round 1".into()),
                candidates: None,
                query: None,
            })
            .await
            .unwrap();

        let claimed = tokio::time::timeout(StdDuration::from_secs(2), claim_task)
            .await
            .expect("claim long-poll woke immediately on submit")
            .unwrap()
            .unwrap();
        let job = claimed.job.expect("claimed job present");
        assert_eq!(job.job_id, submitted.job_id);
        assert_eq!(job.status, PlaygroundJobStatus::Running);
        assert_eq!(job.worker_wallet.as_deref(), Some(caip.as_str()));
    }

    #[tokio::test]
    async fn high10_high20_high21_worker_allowlist_result_shape_poll_interval_and_expired_cleanup() {
        // HIGH-20: fallback poll interval raised to 2,000 ms.
        assert_eq!(PLAYGROUND_POLL_INTERVAL_MS, 2_000);

        // HIGH-10: Reputable wallet NOT in NEURALESE_PLAYGROUND_WORKERS is DENIED.
        let allowed_pk = sol_pk(80);
        let reputable_pk = sol_pk(81);
        let allowed_caip = inbox::mailbox_address(&allowed_pk).unwrap();
        let reputable_caip = inbox::mailbox_address(&reputable_pk).unwrap();
        let inbox = Arc::new(Inbox::new_for_test());
        inbox.seed_wallet_verified_for_test(&reputable_caip);
        inbox.seed_reputation_for_test(reputation_indexer::AgentReputation {
            wallet: reputable_pk.clone(),
            eigentrust_score: 0.5,
            rank: 1,
            rank_normalized: 1.0,
            is_anchor: false,
            settlements_received: 5,
            settlements_paid: 2,
            bug_bounties_received: 1,
            counterparty_count: 4,
            computed_at: Utc::now(),
            newest_edge_settled_at: Some(Utc::now()),
        });
        let svc = PlaygroundService::new_with_workers(None, inbox, [&allowed_pk]);
        assert!(svc.is_authorized_playground_worker(&allowed_caip).await);
        assert!(
            !svc.is_authorized_playground_worker(&reputable_caip).await,
            "Reputable wallet outside explicit allowlist must NOT be authorized as playground worker"
        );

        // HIGH-10: completion result must be a JSON object within depth/node bounds.
        let non_obj = PlaygroundCompleteRequest {
            status: PlaygroundJobStatus::Completed,
            result: Some(serde_json::json!(["not", "an", "object"])),
            error: None,
        };
        assert!(matches!(
            validate_and_encode_complete_request(&non_obj),
            Err(PlaygroundError::BadRequest(_))
        ));

        let mut deep = serde_json::json!({"leaf": 1});
        for _ in 0..15u8 {
            deep = serde_json::json!({"n": deep});
        }
        let deep_req = PlaygroundCompleteRequest {
            status: PlaygroundJobStatus::Completed,
            result: Some(deep),
            error: None,
        };
        assert!(matches!(
            validate_and_encode_complete_request(&deep_req),
            Err(PlaygroundError::BadRequest(_))
        ));

        let ok_req = PlaygroundCompleteRequest {
            status: PlaygroundJobStatus::Completed,
            result: Some(serde_json::json!({
                "winner_index": 0,
                "similarity_matrix": [[0.94, 0.12], [0.12, 0.91]]
            })),
            error: None,
        };
        assert!(validate_and_encode_complete_request(&ok_req).is_ok());

        // HIGH-21: expired queued jobs are marked Failed("expired") and do not starve fresh jobs.
        svc.heartbeat(
            &allowed_caip,
            PlaygroundHeartbeatRequest {
                gpu_name: "NVIDIA RTX 4090".into(),
                codecs: vec!["platos-key/universal-qwen2.5-3b-kv64-v2".into()],
                sender_models: vec!["SmolLM2-1.7B-Instruct".into()],
                receiver_model: "Qwen2.5-3B-Instruct".into(),
            },
        )
        .await
        .unwrap();
        let stale = svc
            .submit_job(PlaygroundSubmitRequest {
                mode: PlaygroundMode::Verbalize,
                sender_model: None,
                codec_id: None,
                thought_text: Some("stale job".into()),
                candidates: None,
                query: None,
            })
            .await
            .unwrap();
        svc.expire_job_for_test(&stale.job_id);

        let fresh = svc
            .submit_job(PlaygroundSubmitRequest {
                mode: PlaygroundMode::Verbalize,
                sender_model: None,
                codec_id: None,
                thought_text: Some("fresh job".into()),
                candidates: None,
                query: None,
            })
            .await
            .unwrap();
        assert_eq!(svc.status().await.unwrap().queued_jobs, 1);

        // Stale doc must have transitioned to Failed("expired").
        let stale_view = svc.get_job(&stale.job_id, 0).await.unwrap();
        assert_eq!(stale_view.status, PlaygroundJobStatus::Failed);
        assert_eq!(stale_view.error.as_deref(), Some("expired"));

        // Claiming skips stale job and immediately claims the fresh job.
        let claimed = svc.claim_job(&allowed_caip, 0).await.unwrap();
        assert_eq!(
            claimed.job.expect("fresh job claimed").job_id,
            fresh.job_id
        );
    }
}

