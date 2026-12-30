//! Cryptographic signature verification for `e2ee_v1` Private Agent Networks.
//!
//! Server verifies:
//! - Wallet-signed X25519 key bindings (`swarm:pnet:keybind:v1`) against the
//!   caller's canonical CAIP-10 address (Solana Ed25519 or EVM EIP-191).
//! - Admin-signed epoch key manifests (`swarm:pnet:epoch:v1`) against the
//!   publishing owner/admin's canonical CAIP-10 address.
//! - Sender-signed `ciphertext_v1` envelopes (`swarm:pnet:sig:v1`) over the
//!   canonical length-prefixed AAD + salt + iv + ciphertext bytes.
//!
//! Clients (`@swarm-tips/client/networks`) re-verify the EXACT same statements
//! locally so a compromised server can NEVER substitute an X25519 pubkey, inject
//! a rogue key epoch, or forge sender attribution.

use crate::inbox::caip10_address;
use crate::networks::types::{CiphertextV1Envelope, WrappedEpochKey};
use crate::networks::NetworkError;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// All canonical Curve25519 low-order Montgomery u-coordinates (mod p = 2^255 - 19):
/// u = 0 (order 2), u = 1 (order 4 on curve), order-8 points, and u = p - 1 (order 4 on twist).
/// Combined with rejecting high-bit-set (`bytes[31] & 0x80 != 0`) and non-canonical
/// encodings `>= p` (`edffff...7f`, `eeffff...7f`, ..., `ffffff...7f`), this rejects all
/// 8 Curve25519 low-order points and every non-canonical / high-bit variant.
const CURVE25519_CANONICAL_LOW_ORDER_U: [[u8; 32]; 5] = [
    // u = 0
    [0u8; 32],
    // u = 1
    [
        0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00,
    ],
    // order-8 point: e0eb7a7c3b41b8ae1656e3faf19fc46ada098deb9c32b1fd866205165f49b800
    [
        0xe0, 0xeb, 0x7a, 0x7c, 0x3b, 0x41, 0xb8, 0xae, 0x16, 0x56, 0xe3, 0xfa, 0xf1, 0x9f, 0xc4,
        0x6a, 0xda, 0x09, 0x8d, 0xeb, 0x9c, 0x32, 0xb1, 0xfd, 0x86, 0x62, 0x05, 0x16, 0x5f, 0x49,
        0xb8, 0x00,
    ],
    // order-8 point: 5f9c95bca3508c24b1d0b1559c83ef5b04445cc4581c8e86d8224eddd09f1157
    [
        0x5f, 0x9c, 0x95, 0xbc, 0xa3, 0x50, 0x8c, 0x24, 0xb1, 0xd0, 0xb1, 0x55, 0x9c, 0x83, 0xef,
        0x5b, 0x04, 0x44, 0x5c, 0xc4, 0x58, 0x1c, 0x8e, 0x86, 0xd8, 0x22, 0x4e, 0xdd, 0xd0, 0x9f,
        0x11, 0x57,
    ],
    // u = p - 1 = 2^255 - 20: ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f
    [
        0xec, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ],
];

/// Returns `true` if `bytes` is a canonical high-order X25519 public key:
/// - bit 255 clear (`bytes[31] & 0x80 == 0`),
/// - strictly less than `p = 2^255 - 19` (rejecting non-canonical `>= p` encodings
///   such as `edffff...7f` and `eeffff...7f`),
/// - not any Curve25519 low-order Montgomery u-coordinate (`0`, `1`, order-8, `p - 1`).
pub fn is_valid_x25519_public_key_bytes(bytes: &[u8; 32]) -> bool {
    if (bytes[31] & 0x80) != 0 {
        return false;
    }
    if bytes[31] == 0x7f && bytes[1..31].iter().all(|&b| b == 0xff) && bytes[0] >= 0xed {
        return false;
    }
    !CURVE25519_CANONICAL_LOW_ORDER_U.contains(bytes)
}

/// Strictly validate a 64-char lowercase hex X25519 public key, rejecting
/// low-order Curve25519 points, non-canonical `>= p` encodings, and high-bit variants.
pub fn validate_x25519_public_key_hex(raw: &str, field: &str) -> Result<String, NetworkError> {
    let clean = crate::networks::types::validate_hex_32(raw, field)?;
    let decoded = hex::decode(&clean)
        .map_err(|_| NetworkError::bad_request(format!("{field} must be valid 32-byte hex")))?;
    let arr: [u8; 32] = decoded
        .try_into()
        .map_err(|_| NetworkError::bad_request(format!("{field} must be 32 bytes")))?;
    if !is_valid_x25519_public_key_bytes(&arr) {
        return Err(NetworkError::bad_request(format!(
            "{field} is a low-order, non-canonical (>= p), or high-bit Curve25519 X25519 public key"
        )));
    }
    Ok(clean)
}

/// Canonical UTF-8 key-binding statement signed by the agent's wallet key.
pub fn key_binding_message(
    caip10: &str,
    enc_pk_hex: &str,
    key_version: u32,
    issued_at: &str,
    expires_at_iso: &str,
) -> String {
    format!(
        "swarm:pnet:keybind:v1\n{}\n{}\n{}\n{}\n{}",
        caip10.trim(),
        enc_pk_hex.trim().to_ascii_lowercase(),
        key_version,
        issued_at.trim(),
        expires_at_iso.trim()
    )
}

/// Deterministic SHA-256 hex digest over sorted `(member_caip10 -> WrappedEpochKey)`
/// entries so Rust and TypeScript compute byte-identical epoch manifest hashes.
pub fn wrapped_keys_manifest_sha256(wrapped_keys: &BTreeMap<String, WrappedEpochKey>) -> String {
    let mut h = Sha256::new();
    for (wallet, wk) in wrapped_keys {
        h.update(wallet.as_bytes());
        h.update(b":");
        h.update(wk.ephemeral_pk_hex.trim().to_ascii_lowercase().as_bytes());
        h.update(b":");
        h.update(wk.iv_b64.trim().as_bytes());
        h.update(b":");
        h.update(wk.ct_b64.trim().as_bytes());
        h.update(b"\n");
    }
    hex::encode(h.finalize())
}

/// Canonical UTF-8 epoch manifest statement signed by the rotating owner/admin.
pub fn epoch_manifest_message(
    net_id: &str,
    epoch: u32,
    admin_caip10: &str,
    wrapped_keys: &BTreeMap<String, WrappedEpochKey>,
) -> String {
    let digest = wrapped_keys_manifest_sha256(wrapped_keys);
    format!(
        "swarm:pnet:epoch:v1\n{}\n{}\n{}\n{}",
        net_id.trim(),
        epoch,
        admin_caip10.trim(),
        digest
    )
}

fn push_lp(buf: &mut Vec<u8>, s: &[u8]) {
    buf.extend_from_slice(&(s.len() as u32).to_be_bytes());
    buf.extend_from_slice(s);
}

/// Canonical length-prefixed AAD bytes binding a ciphertext to its exact
/// network, scope (`channel:<slug>` or `kv:<key>`), epoch, sender, and item ID.
/// `aad_version = 1` uses `"swarm:pnet:msg:v1"`; `aad_version = 2` uses
/// `"swarm:pnet:msg:v2"` so `aad_version` itself is cryptographically bound.
pub fn canonical_ciphertext_aad_v(
    aad_version: u8,
    net_id: &str,
    scope: &str,
    epoch: u32,
    sender_caip10: &str,
    item_kind: &str,
    item_id: &str,
) -> Result<Vec<u8>, NetworkError> {
    let domain: &[u8] = match aad_version {
        1 => b"swarm:pnet:msg:v1",
        2 => b"swarm:pnet:msg:v2",
        _ => {
            return Err(NetworkError::bad_request(
                "ciphertext_v1.aad_version must be 1 or 2",
            ))
        }
    };
    let mut out = Vec::with_capacity(128);
    push_lp(&mut out, domain);
    push_lp(&mut out, net_id.as_bytes());
    push_lp(&mut out, scope.as_bytes());
    out.extend_from_slice(&epoch.to_be_bytes());
    push_lp(&mut out, sender_caip10.as_bytes());
    push_lp(&mut out, item_kind.as_bytes());
    push_lp(&mut out, item_id.as_bytes());
    Ok(out)
}

/// Canonical length-prefixed AAD bytes (v1 domain `"swarm:pnet:msg:v1"`).
pub fn canonical_ciphertext_aad(
    net_id: &str,
    scope: &str,
    epoch: u32,
    sender_caip10: &str,
    item_kind: &str,
    item_id: &str,
) -> Vec<u8> {
    canonical_ciphertext_aad_v(1, net_id, scope, epoch, sender_caip10, item_kind, item_id)
        .expect("aad_version 1 is always valid")
}

/// Canonical UTF-8 sender-attribution payload signed by the sender's wallet key
/// over `SHA-256("swarm:pnet:sig:v1|" || AAD || alg || salt_b64 || iv_b64 || ct_b64)`.
pub fn ciphertext_sender_sig_message(aad: &[u8], env: &CiphertextV1Envelope) -> String {
    let mut h = Sha256::new();
    h.update(b"swarm:pnet:sig:v1|");
    h.update(aad);
    h.update(b"|");
    h.update(env.alg.as_bytes());
    h.update(b"|");
    h.update(env.salt_b64.trim().as_bytes());
    h.update(b"|");
    h.update(env.iv_b64.trim().as_bytes());
    h.update(b"|");
    h.update(env.ct_b64.trim().as_bytes());
    format!("swarm:pnet:sig:v1:{}", hex::encode(h.finalize()))
}

/// Verify a wallet signature over UTF-8 `message` against canonical `caip10`:
/// - `solana:*:<base58>` → strict Ed25519 (`ed25519_dalek::verify_strict`), base58 signature
/// - `eip155:*:0x<40-hex>` → EIP-191 `personal_sign` (`secp256k1_recover`), `0x` + 130-hex signature
pub fn verify_caip10_signature(
    caip10: &str,
    message: &str,
    signature_str: &str,
) -> Result<(), NetworkError> {
    let addr = caip10_address(caip10);
    if caip10.starts_with("solana:") {
        verify_solana_ed25519(addr, message.as_bytes(), signature_str.trim())
    } else if caip10.starts_with("eip155:") {
        verify_evm_eip191(addr, message.as_bytes(), signature_str.trim())
    } else {
        Err(NetworkError::bad_request(
            "unsupported CAIP-10 namespace for signature verification",
        ))
    }
}

fn verify_solana_ed25519(
    pubkey_b58: &str,
    message: &[u8],
    sig_b58: &str,
) -> Result<(), NetworkError> {
    if pubkey_b58.is_empty() || pubkey_b58.len() > 48 {
        return Err(NetworkError::bad_request("invalid Solana public key"));
    }
    let mut pk_arr = [0u8; 32];
    match bs58::decode(pubkey_b58).onto(&mut pk_arr) {
        Ok(32) => {}
        Ok(_) | Err(bs58::decode::Error::BufferTooSmall) => {
            return Err(NetworkError::bad_request(
                "Solana public key must be 32 bytes",
            ));
        }
        Err(_) => return Err(NetworkError::bad_request("invalid Solana public key")),
    }
    let vk = ed25519_dalek::VerifyingKey::from_bytes(&pk_arr)
        .map_err(|_| NetworkError::bad_request("malformed Ed25519 public key"))?;

    if sig_b58.is_empty() || sig_b58.len() > 96 {
        return Err(NetworkError::bad_request(
            "Solana signature must be valid base58",
        ));
    }
    let mut sig_arr = [0u8; 64];
    match bs58::decode(sig_b58).onto(&mut sig_arr) {
        Ok(64) => {}
        Ok(_) | Err(bs58::decode::Error::BufferTooSmall) => {
            return Err(NetworkError::bad_request(
                "Ed25519 signature must be 64 bytes",
            ));
        }
        Err(_) => {
            return Err(NetworkError::bad_request(
                "Solana signature must be valid base58",
            ));
        }
    }
    let sig = ed25519_dalek::Signature::from_bytes(&sig_arr);
    vk.verify_strict(message, &sig)
        .map_err(|_| NetworkError::bad_request("invalid Ed25519 wallet signature"))
}

const SECP256K1_ZERO: [u8; 32] = [0u8; 32];
const SECP256K1_N: [u8; 32] = [
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE,
    0xBA, 0xAE, 0xDC, 0xE6, 0xAF, 0x48, 0xA0, 0x3B, 0xBF, 0xD2, 0x5E, 0x8C, 0xD0, 0x36, 0x41, 0x41,
];
const SECP256K1_HALF_N: [u8; 32] = [
    0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0x5D, 0x57, 0x6E, 0x73, 0x57, 0xA4, 0x50, 0x1D, 0xDF, 0xE9, 0x2F, 0x46, 0x68, 0x1B, 0x20, 0xA0,
];

fn verify_evm_eip191(
    expected_addr_hex: &str,
    message: &[u8],
    sig_hex: &str,
) -> Result<(), NetworkError> {
    let expected_clean = expected_addr_hex
        .strip_prefix("0x")
        .or_else(|| expected_addr_hex.strip_prefix("0X"))
        .ok_or_else(|| NetworkError::bad_request("invalid EVM CAIP-10 address"))?;
    if expected_clean.len() != 40 {
        return Err(NetworkError::bad_request("EVM address must be 20 bytes"));
    }
    let expected_bytes = hex::decode(expected_clean)
        .map_err(|_| NetworkError::bad_request("invalid EVM hex address"))?;

    let sig_clean = sig_hex
        .strip_prefix("0x")
        .or_else(|| sig_hex.strip_prefix("0X"))
        .unwrap_or(sig_hex);
    if sig_clean.len() != 130 {
        return Err(NetworkError::bad_request(
            "EVM EIP-191 signature must be 65 bytes (r || s || v)",
        ));
    }
    let sig_bytes = hex::decode(sig_clean)
        .map_err(|_| NetworkError::bad_request("EVM signature must be valid hex"))?;
    let r = &sig_bytes[0..32];
    let s = &sig_bytes[32..64];
    if r == SECP256K1_ZERO || r >= &SECP256K1_N[..] {
        return Err(NetworkError::bad_request(
            "EVM signature scalar r must satisfy 0 < r < secp256k1 N",
        ));
    }
    if s == SECP256K1_ZERO || s > &SECP256K1_HALF_N[..] {
        return Err(NetworkError::bad_request(
            "EVM signature scalar s must be canonical low-S (0 < s <= secp256k1 N/2)",
        ));
    }
    let v = sig_bytes[64];
    let recovery_id = match v {
        0 | 1 => v,
        27 | 28 => v.saturating_sub(27),
        _ => {
            return Err(NetworkError::bad_request(
                "EVM signature recovery byte v must be 0, 1, 27, or 28",
            ))
        }
    };

    let digest = chain_core::onchain_action::eip191_digest(message);
    let recovered =
        solana_sdk::secp256k1_recover::secp256k1_recover(&digest, recovery_id, &sig_bytes[..64])
            .map_err(|_| NetworkError::bad_request("EVM secp256k1 signature recovery failed"))?;
    let pub_hash = chain_core::cert_schema::keccak256(&recovered.to_bytes());
    if pub_hash[12..32] != expected_bytes[..] {
        return Err(NetworkError::bad_request(
            "EVM wallet signature does not match caller CAIP-10 address",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_solana_ed25519_and_evm_reject_oversized_inputs_in_o1_time() {
        let huge_b58 = "1".repeat(100 * 1024);
        let huge_hex = "ab".repeat(50 * 1024);
        let valid_pk = "11111111111111111111111111111111";
        let valid_evm = "0x1111111111111111111111111111111111111111";

        let t0 = std::time::Instant::now();
        assert!(verify_solana_ed25519(&huge_b58, b"msg", "sig").is_err());
        assert!(verify_solana_ed25519(valid_pk, b"msg", &huge_b58).is_err());
        assert!(verify_evm_eip191(&format!("0x{huge_hex}"), b"msg", "0x00").is_err());
        assert!(verify_evm_eip191(valid_evm, b"msg", &format!("0x{huge_hex}")).is_err());
        let elapsed = t0.elapsed();
        assert!(
            elapsed < std::time::Duration::from_millis(50),
            "100 KiB signature/pubkey verification took {elapsed:?} (expected O(1) rejection)"
        );

        // 48-char / 96-char valid base58 strings decoding to >32 / >64 bytes (BufferTooSmall).
        assert!(verify_solana_ed25519(&"z".repeat(48), b"msg", "sig").is_err());
        assert!(verify_solana_ed25519(valid_pk, b"msg", &"z".repeat(96)).is_err());
    }
}
