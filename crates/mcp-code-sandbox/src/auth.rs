//! Offline Ed25519 request-signature authentication for `mcp-code-sandbox` (`P1-01`).
//!
//! Security properties:
//! - **Zero internet egress** inside `mcp-code-sandbox` (no JWKS fetch, no DNS).
//! - **Zero private keys or secrets** inside `mcp-code-sandbox` (holds only the 32-byte
//!   caller Ed25519 verifying key from `SANDBOX_CALLER_ED25519_PUBKEY`).
//! - Canonical signed message:
//!   `swarm-sandbox-v1\n{METHOD}\n{PATH_AND_QUERY}\n{SHA256_HEX_BODY}\n{TIMESTAMP}`
//! - Strict `±60s` timestamp skew window and `verify_strict` (non-malleable Ed25519).

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context;
use base64::Engine as _;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use http::header::{HeaderName, HeaderValue};
use sha2::{Digest, Sha256};

/// Canonical domain-separation prefix for signed sandbox requests.
pub const SANDBOX_SIG_VERSION: &str = "swarm-sandbox-v1";

/// Request header carrying the Unix timestamp in seconds (ASCII decimal `u64`).
pub const HEADER_SANDBOX_TIMESTAMP: &str = "x-sandbox-timestamp";

/// Request header carrying the 64-byte Ed25519 signature (hex or base64).
pub const HEADER_SANDBOX_SIGNATURE: &str = "x-sandbox-signature";

/// Maximum permitted absolute clock skew (`|now - timestamp| <= 60s`).
pub const MAX_TIMESTAMP_SKEW_SECS: u64 = 60;

/// Lowercase SHA-256 hex digest of an empty request body (e.g. WebSocket upgrade `GET /v1/run`).
pub const EMPTY_BODY_SHA256_HEX: &str =
    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// Environment variable on `mcp-code-sandbox` containing the 32-byte hex/base64 public key.
pub const ENV_SANDBOX_CALLER_ED25519_PUBKEY: &str = "SANDBOX_CALLER_ED25519_PUBKEY";

/// Environment variable on callers (`mcp-server`) containing the 32-byte hex/base64 signing seed.
pub const ENV_SANDBOX_CALLER_ED25519_SEED: &str = "SANDBOX_CALLER_ED25519_SEED";

/// Decode a fixed-length byte array encoded as hex (`2 * N` hex chars) or base64
/// (standard or URL-safe, padded or unpadded).
fn decode_fixed_bytes<const N: usize>(raw: &str, label: &str) -> Result<[u8; N], String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("{label} must not be empty"));
    }

    if trimmed.len() == N * 2 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        let decoded = hex::decode(trimmed).map_err(|_| format!("invalid hex {label}"))?;
        if decoded.len() == N {
            let mut arr = [0u8; N];
            arr.copy_from_slice(&decoded);
            return Ok(arr);
        }
    }

    for engine in [
        base64::engine::general_purpose::STANDARD,
        base64::engine::general_purpose::STANDARD_NO_PAD,
        base64::engine::general_purpose::URL_SAFE,
        base64::engine::general_purpose::URL_SAFE_NO_PAD,
    ] {
        if let Ok(decoded) = engine.decode(trimmed) {
            if decoded.len() == N {
                let mut arr = [0u8; N];
                arr.copy_from_slice(&decoded);
                return Ok(arr);
            }
        }
    }

    Err(format!(
        "invalid {label}: expected {N}-byte hex or base64 encoding"
    ))
}

/// Parse a 32-byte hex or base64 Ed25519 public verifying key.
pub fn parse_ed25519_verifying_key(raw: &str) -> Result<VerifyingKey, String> {
    let bytes = decode_fixed_bytes::<32>(raw, "Ed25519 public key")?;
    VerifyingKey::from_bytes(&bytes)
        .map_err(|_| "invalid Ed25519 public key curve point".to_string())
}

/// Parse a 32-byte hex or base64 Ed25519 signing seed.
pub fn parse_ed25519_signing_key(raw: &str) -> Result<SigningKey, String> {
    let bytes = decode_fixed_bytes::<32>(raw, "Ed25519 signing seed")?;
    Ok(SigningKey::from_bytes(&bytes))
}

/// Parse a 64-byte hex or base64 Ed25519 signature.
pub fn parse_ed25519_signature(raw: &str) -> Result<Signature, String> {
    let bytes = decode_fixed_bytes::<64>(raw, "Ed25519 signature")?;
    Ok(Signature::from_bytes(&bytes))
}

/// Read optional `SANDBOX_CALLER_ED25519_SEED` from process environment.
/// Returns `Ok(None)` when unset/blank, and `Err(_)` if set to a malformed key.
pub fn signing_key_from_env() -> Result<Option<SigningKey>, String> {
    signing_key_from_lookup(|k| std::env::var(k).ok())
}

/// Pure deterministic lookup variant of [`signing_key_from_env`].
pub fn signing_key_from_lookup<F>(get: F) -> Result<Option<SigningKey>, String>
where
    F: Fn(&str) -> Option<String>,
{
    let Some(raw) = get(ENV_SANDBOX_CALLER_ED25519_SEED) else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    parse_ed25519_signing_key(trimmed).map(Some)
}

/// Return current wall-clock Unix timestamp in seconds.
pub fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Compute lowercase hex SHA-256 of `body`.
pub fn sha256_hex(body: &[u8]) -> String {
    if body.is_empty() {
        return EMPTY_BODY_SHA256_HEX.to_string();
    }
    let digest = Sha256::digest(body);
    hex::encode(digest)
}

/// Build the canonical Ed25519 request-signing payload:
/// `swarm-sandbox-v1\n{METHOD}\n{PATH_AND_QUERY}\n{SHA256_HEX_BODY}\n{TIMESTAMP}`
pub fn canonical_request_message(
    method: &str,
    path_and_query: &str,
    body: &[u8],
    timestamp_secs: u64,
) -> String {
    format!(
        "{SANDBOX_SIG_VERSION}\n{}\n{path_and_query}\n{}\n{timestamp_secs}",
        method.to_ascii_uppercase(),
        sha256_hex(body)
    )
}

/// Sign an outbound sandbox request, returning `(X-Sandbox-Timestamp, X-Sandbox-Signature)` values.
pub fn sign_request(
    signing_key: &SigningKey,
    method: &str,
    path_and_query: &str,
    body: &[u8],
    timestamp_secs: u64,
) -> (String, String) {
    let msg = canonical_request_message(method, path_and_query, body, timestamp_secs);
    let sig = signing_key.sign(msg.as_bytes());
    (timestamp_secs.to_string(), hex::encode(sig.to_bytes()))
}

/// Attach `X-Sandbox-Timestamp` and `X-Sandbox-Signature` headers to `headers`.
pub fn attach_signature_headers(
    headers: &mut http::HeaderMap,
    signing_key: &SigningKey,
    method: &str,
    path_and_query: &str,
    body: &[u8],
    timestamp_secs: u64,
) -> anyhow::Result<()> {
    let (ts, sig) = sign_request(signing_key, method, path_and_query, body, timestamp_secs);
    headers.insert(
        HeaderName::from_static(HEADER_SANDBOX_TIMESTAMP),
        HeaderValue::from_str(&ts).context("invalid X-Sandbox-Timestamp header value")?,
    );
    headers.insert(
        HeaderName::from_static(HEADER_SANDBOX_SIGNATURE),
        HeaderValue::from_str(&sig).context("invalid X-Sandbox-Signature header value")?,
    );
    Ok(())
}

fn single_header_str<'a>(headers: &'a http::HeaderMap, name: &str) -> Result<&'a str, String> {
    let mut vals = headers.get_all(name).iter();
    let Some(first) = vals.next() else {
        return Err(format!("missing required {name} header"));
    };
    if vals.next().is_some() {
        return Err(format!("duplicate {name} header is not permitted"));
    }
    first
        .to_str()
        .map_err(|_| format!("invalid non-ASCII {name} header"))
}

/// Verify `X-Sandbox-Timestamp` (`|now - ts| <= 60s`) and `X-Sandbox-Signature`
/// over the canonical request message using strict non-malleable Ed25519 verification.
pub fn verify_request_headers(
    verifying_key: &VerifyingKey,
    method: &str,
    path_and_query: &str,
    body: &[u8],
    headers: &http::HeaderMap,
    now_unix_secs: u64,
) -> Result<(), String> {
    let raw_ts = single_header_str(headers, HEADER_SANDBOX_TIMESTAMP)?;
    if raw_ts.is_empty() || !raw_ts.bytes().all(|b| b.is_ascii_digit()) {
        return Err("malformed X-Sandbox-Timestamp header".to_string());
    }
    let ts: u64 = raw_ts
        .parse()
        .map_err(|_| "malformed X-Sandbox-Timestamp header".to_string())?;
    if now_unix_secs.abs_diff(ts) > MAX_TIMESTAMP_SKEW_SECS {
        return Err(format!(
            "X-Sandbox-Timestamp skew exceeds {MAX_TIMESTAMP_SKEW_SECS}s window"
        ));
    }

    let raw_sig = single_header_str(headers, HEADER_SANDBOX_SIGNATURE)?;
    let sig = parse_ed25519_signature(raw_sig)?;
    let msg = canonical_request_message(method, path_and_query, body, ts);
    verifying_key
        .verify_strict(msg.as_bytes(), &sig)
        .map_err(|_| "Ed25519 request signature verification failed".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderMap;

    #[test]
    fn ed25519_hex_and_base64_roundtrip_and_canonical_verification() {
        let seed = [0x42u8; 32];
        let sk = SigningKey::from_bytes(&seed);
        let vk = sk.verifying_key();

        // Both hex and base64 encodings parse identically for seeds and pubkeys.
        let seed_hex = hex::encode(seed);
        let seed_b64 = base64::engine::general_purpose::STANDARD.encode(seed);
        assert_eq!(
            parse_ed25519_signing_key(&seed_hex).unwrap().to_bytes(),
            seed
        );
        assert_eq!(
            parse_ed25519_signing_key(&seed_b64).unwrap().to_bytes(),
            seed
        );

        let pub_hex = hex::encode(vk.to_bytes());
        let pub_b64 = base64::engine::general_purpose::STANDARD.encode(vk.to_bytes());
        let pub_b64_url = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(vk.to_bytes());
        assert_eq!(parse_ed25519_verifying_key(&pub_hex).unwrap(), vk);
        assert_eq!(parse_ed25519_verifying_key(&pub_b64).unwrap(), vk);
        assert_eq!(parse_ed25519_verifying_key(&pub_b64_url).unwrap(), vk);

        // Verify empty-body SHA-256 constant.
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(hex::encode(Sha256::digest(b"")), EMPTY_BODY_SHA256_HEX);

        // Valid POST request with body passes with hex AND base64 signature.
        let now = 1_766_533_000u64;
        let body = br#"{"script":"return 1;"}"#;
        let mut headers = HeaderMap::new();
        attach_signature_headers(
            &mut headers,
            &sk,
            "POST",
            "/v1/execute?mode=fast",
            body,
            now,
        )
        .expect("attach headers");
        assert!(
            verify_request_headers(&vk, "POST", "/v1/execute?mode=fast", body, &headers, now)
                .is_ok()
        );

        // Base64 signature encoding is also accepted.
        let sig_bytes = hex::decode(
            headers
                .get(HEADER_SANDBOX_SIGNATURE)
                .unwrap()
                .to_str()
                .unwrap(),
        )
        .unwrap();
        let mut b64_headers = headers.clone();
        b64_headers.insert(
            HeaderName::from_static(HEADER_SANDBOX_SIGNATURE),
            HeaderValue::from_str(&base64::engine::general_purpose::STANDARD.encode(&sig_bytes))
                .unwrap(),
        );
        assert!(verify_request_headers(
            &vk,
            "POST",
            "/v1/execute?mode=fast",
            body,
            &b64_headers,
            now
        )
        .is_ok());

        // Tampered body, path, query, method -> rejected.
        assert!(verify_request_headers(
            &vk,
            "POST",
            "/v1/execute?mode=fast",
            br#"{"script":"return 2;"}"#,
            &headers,
            now
        )
        .is_err());
        assert!(verify_request_headers(&vk, "POST", "/v1/run", body, &headers, now).is_err());
        assert!(
            verify_request_headers(&vk, "POST", "/v1/execute?mode=slow", body, &headers, now)
                .is_err()
        );
        assert!(
            verify_request_headers(&vk, "GET", "/v1/execute?mode=fast", body, &headers, now)
                .is_err()
        );

        // Timestamp boundary: ±60s OK, ±61s rejected.
        assert!(verify_request_headers(
            &vk,
            "POST",
            "/v1/execute?mode=fast",
            body,
            &headers,
            now + 60
        )
        .is_ok());
        assert!(verify_request_headers(
            &vk,
            "POST",
            "/v1/execute?mode=fast",
            body,
            &headers,
            now - 60
        )
        .is_ok());
        assert!(verify_request_headers(
            &vk,
            "POST",
            "/v1/execute?mode=fast",
            body,
            &headers,
            now + 61
        )
        .is_err());
        assert!(verify_request_headers(
            &vk,
            "POST",
            "/v1/execute?mode=fast",
            body,
            &headers,
            now - 61
        )
        .is_err());

        // Wrong pubkey -> rejected.
        let other_vk = SigningKey::from_bytes(&[0x99u8; 32]).verifying_key();
        assert!(verify_request_headers(
            &other_vk,
            "POST",
            "/v1/execute?mode=fast",
            body,
            &headers,
            now
        )
        .is_err());

        // Missing headers -> rejected.
        assert!(verify_request_headers(
            &vk,
            "POST",
            "/v1/execute?mode=fast",
            body,
            &HeaderMap::new(),
            now
        )
        .is_err());
        let mut only_ts = HeaderMap::new();
        only_ts.insert(
            HeaderName::from_static(HEADER_SANDBOX_TIMESTAMP),
            HeaderValue::from_str(&now.to_string()).unwrap(),
        );
        assert!(
            verify_request_headers(&vk, "POST", "/v1/execute?mode=fast", body, &only_ts, now)
                .is_err()
        );
    }
}
