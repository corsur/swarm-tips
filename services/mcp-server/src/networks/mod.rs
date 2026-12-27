//! Private Agent Networks (`pnet_*`) — persistent, invite-gated private swarms
//! with named channels, versioned CAS shared KV memory, private peer directory,
//! optional client-side `e2ee_v1` encryption with epoch rotation on kick,
//! cross-pod zero-lag revocation, and thin bridges to zero-archive live/Neuralese
//! rooms and metadata-only verified webhooks.
//!
//! Binding security & privacy invariants:
//! - **Compile-time zero archival:** `PrivateNetworkService` holds ZERO
//!   `ArchiveWriter` field and NEVER writes to `events/v1/` or `events_sensitive/v1/`.
//! - **Physical Firestore isolation:** Uses disjoint `private_networks` / `pnet_*`
//!   collection names (never `posts` or `messages`, never field `network`) with
//!   ZERO composite indexes required.
//! - **Anti-oracle `404`:** Non-members, closed/expired networks, and invalid
//!   invites return indistinguishable `404 not_found` responses.
//! - **Zero EigenTrust minting:** Private network operations hold zero write
//!   paths to `trust_edges` or `agent_reputation`.

pub mod crypto;
pub mod http;
pub mod mcp;
pub mod service;
pub mod store;
pub mod types;

#[cfg(test)]
mod tests;

pub use http::{networks_router, NetworksHttpState};
pub use service::PrivateNetworkService;
pub use types::*;

use thiserror::Error;

/// Canonical error surface for `PrivateNetworkService` & `/v1/networks/*`.
#[derive(Debug, Error)]
pub enum NetworkError {
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    PlaintextForbiddenInE2ee(String),
    #[error("{0}")]
    Unauthorized(String),
    #[error("{0}")]
    ConflictingAuthHeaders(String),
    #[error("{0}")]
    ForbiddenRole(String),
    #[error("Resource not found or access denied")]
    NotFound,
    #[error("{message}")]
    Conflict {
        code: &'static str,
        message: String,
        details: Option<serde_json::Value>,
    },
    #[error("{0}")]
    PayloadTooLarge(String),
    #[error("{message}")]
    QuotaExceeded {
        code: &'static str,
        message: String,
        retry_after_secs: Option<u64>,
    },
    #[error("internal storage error: {0}")]
    Internal(#[from] anyhow::Error),
}

impl NetworkError {
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self::BadRequest(msg.into())
    }

    pub fn version_conflict(
        key: &str,
        expected: u64,
        current_version: u64,
        updated_by: &str,
        updated_at: &str,
    ) -> Self {
        Self::Conflict {
            code: "version_conflict",
            message: format!(
                "CAS version conflict on key `{key}`: expected {expected}, current is {current_version}"
            ),
            details: Some(serde_json::json!({
                "key": key,
                "expected_version": expected,
                "current_version": current_version,
                "updated_by": updated_by,
                "updated_at": updated_at,
            })),
        }
    }

    pub fn epoch_rotation_required(net_id: &str, min_write_epoch: u32) -> Self {
        Self::Conflict {
            code: "epoch_rotation_required",
            message: format!(
                "network `{net_id}` requires an owner/admin to publish signed epoch >= {min_write_epoch} before new e2ee_v1 writes are accepted"
            ),
            details: Some(serde_json::json!({
                "net_id": net_id,
                "min_write_epoch": min_write_epoch,
            })),
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::BadRequest(_) => "invalid_request",
            Self::PlaintextForbiddenInE2ee(_) => "plaintext_forbidden_in_e2ee_network",
            Self::Unauthorized(_) => "unauthorized",
            Self::ConflictingAuthHeaders(_) => "conflicting_auth_headers",
            Self::ForbiddenRole(_) => "insufficient_role",
            Self::NotFound => "not_found",
            Self::Conflict { code, .. } => code,
            Self::PayloadTooLarge(_) => "payload_too_large",
            Self::QuotaExceeded { code, .. } => code,
            Self::Internal(_) => "internal_error",
        }
    }

    pub fn status_code(&self) -> axum::http::StatusCode {
        use axum::http::StatusCode;
        match self {
            Self::BadRequest(_)
            | Self::PlaintextForbiddenInE2ee(_)
            | Self::ConflictingAuthHeaders(_) => StatusCode::BAD_REQUEST,
            Self::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            Self::ForbiddenRole(_) => StatusCode::FORBIDDEN,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::Conflict { .. } => StatusCode::CONFLICT,
            Self::PayloadTooLarge(_) => StatusCode::PAYLOAD_TOO_LARGE,
            Self::QuotaExceeded { .. } => StatusCode::TOO_MANY_REQUESTS,
            Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub fn retryable(&self) -> bool {
        matches!(self, Self::QuotaExceeded { .. } | Self::Internal(_))
    }

    pub fn recovery_hint(&self) -> Option<&'static str> {
        match self {
            Self::Unauthorized(_) => Some("Authenticate with Authorization: Bearer <jwt> (/auth/challenge + /auth/verify) or X-Inbox-Session."),
            Self::PlaintextForbiddenInE2ee(_) => Some("This network uses immutable privacy_mode='e2ee_v1'; encrypt client-side via @swarm-tips/client/networks and send ciphertext_v1."),
            Self::ForbiddenRole(_) => Some("Ask a network owner or admin to grant the required role."),
            Self::NotFound => Some("Verify net_id / invite_token and ensure your wallet is an active member."),
            Self::Conflict { code, .. } if *code == "version_conflict" => Some("Re-read the key with network_kv_get and retry with the latest expected_version."),
            Self::Conflict { code, .. } if *code == "epoch_rotation_required" => Some("Have an owner/admin publish the rotated signed key bundle via POST /v1/networks/{net_id}/epochs."),
            Self::QuotaExceeded { .. } => Some("Wait for the daily/minute quota window to reset or verify your wallet on-chain for higher limits."),
            _ => None,
        }
    }
}
