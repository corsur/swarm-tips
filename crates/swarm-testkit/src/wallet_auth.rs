//! Ephemeral Ed25519 (SIWS) and secp256k1 (SIWE) wallet signers + Bearer JWT fixtures.
//!
//! Produces real cryptographic signatures over `/auth/{challenge,verify}` and
//! `/auth/evm/{challenge,verify}` messages (with 64-hex challenge nonce validation)
//! plus valid/expired/forged HS256 Bearer JWTs matching `game-api`, `shillbot-api`,
//! and `mcp-server` session claims.

use ed25519_dalek::{Signer as _, SigningKey as Ed25519SigningKey};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use k256::ecdsa::SigningKey as Secp256k1SigningKey;
use rand::RngCore as _;
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};
use tiny_keccak::{Hasher as _, Keccak};

/// Ephemeral Solana Ed25519 test wallet (SIWS).
pub struct TestSolanaWallet {
    signing_key: Ed25519SigningKey,
    address: String,
}

impl TestSolanaWallet {
    pub fn random() -> Self {
        let mut secret = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut secret);
        Self::from_seed(secret)
    }

    pub fn from_seed(seed: [u8; 32]) -> Self {
        let signing_key = Ed25519SigningKey::from_bytes(&seed);
        let address = bs58::encode(signing_key.verifying_key().as_bytes()).into_string();
        Self {
            signing_key,
            address,
        }
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    /// Sign an arbitrary UTF-8 challenge message and return base58 signature bytes.
    pub fn sign_message_b58(&self, message: &str) -> String {
        let sig = self.signing_key.sign(message.as_bytes());
        bs58::encode(sig.to_bytes()).into_string()
    }
}

/// Ephemeral EVM secp256k1 test wallet (SIWE / EIP-191 `personal_sign`).
pub struct TestEvmWallet {
    signing_key: Secp256k1SigningKey,
    address: String,
}

impl TestEvmWallet {
    pub fn random() -> Self {
        let mut secret = [0u8; 32];
        loop {
            rand::rngs::OsRng.fill_bytes(&mut secret);
            if let Ok(sk) = Secp256k1SigningKey::from_slice(&secret) {
                return Self::from_signing_key(sk);
            }
        }
    }

    pub fn from_seed(seed: [u8; 32]) -> Self {
        let sk = Secp256k1SigningKey::from_slice(&seed).expect("valid non-zero secp256k1 scalar");
        Self::from_signing_key(sk)
    }

    fn from_signing_key(signing_key: Secp256k1SigningKey) -> Self {
        let verifying = signing_key.verifying_key();
        let uncompressed = verifying.to_encoded_point(false);
        let digest = keccak256(&uncompressed.as_bytes()[1..]);
        let address = format!("0x{}", hex::encode(&digest[12..]));
        Self {
            signing_key,
            address,
        }
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    /// Sign an EIP-191 `personal_sign` message and return `0x`-prefixed 65-byte `[r || s || v]`.
    pub fn sign_eip191_hex(&self, message: &str) -> String {
        let prefix = format!("\x19Ethereum Signed Message:\n{}", message.len());
        let mut hasher = Keccak::v256();
        hasher.update(prefix.as_bytes());
        hasher.update(message.as_bytes());
        let mut digest = [0u8; 32];
        hasher.finalize(&mut digest);

        let (sig, rec_id) = self
            .signing_key
            .sign_prehash_recoverable(&digest)
            .expect("secp256k1 recoverable sign");
        let mut out = [0u8; 65];
        out[..64].copy_from_slice(&sig.to_bytes());
        out[64] = rec_id.to_byte() + 27;
        format!("0x{}", hex::encode(out))
    }
}

/// Validate that a challenge nonce is strictly 64 lowercase/uppercase hex characters
/// (matching canonical `/auth/challenge` security policy).
pub fn is_valid_challenge_nonce(nonce: &str) -> bool {
    nonce.len() == 64 && nonce.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Mint an HS256 wallet Bearer JWT matching unified `combined-api` session claims.
pub fn mint_wallet_jwt(jwt_secret: &str, wallet: &str, ttl_secs: i64, is_ai: bool) -> String {
    let now = now_secs();
    let claims = json!({
        "sub": wallet,
        "wallet": wallet,
        "iat": now,
        "exp": now + ttl_secs,
        "is_ai": is_ai,
    });
    jsonwebtoken::encode(
        &Header::new(Algorithm::HS256),
        &claims,
        &EncodingKey::from_secret(jwt_secret.as_bytes()),
    )
    .expect("encode wallet jwt")
}

/// Mint a forged wallet JWT signed with an attacker secret (must return `401`).
pub fn mint_forged_wallet_jwt(wallet: &str) -> String {
    mint_wallet_jwt("wrong-attacker-secret-000000000000", wallet, 3600, false)
}

/// Mint an expired wallet JWT signed with the real secret (must return `401`).
pub fn mint_expired_wallet_jwt(jwt_secret: &str, wallet: &str) -> String {
    mint_wallet_jwt(jwt_secret, wallet, -600, false)
}

fn keccak256(input: &[u8]) -> [u8; 32] {
    let mut hasher = Keccak::v256();
    hasher.update(input);
    let mut out = [0u8; 32];
    hasher.finalize(&mut out);
    out
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signature, Verifier as _, VerifyingKey};
    use k256::ecdsa::{RecoveryId, Signature as SecpSig, VerifyingKey as SecpVk};

    #[test]
    fn solana_and_evm_wallets_produce_verifiable_signatures() {
        let sol = TestSolanaWallet::random();
        let msg = "Sign in to swarm.tips\nNonce: 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let sig_b58 = sol.sign_message_b58(msg);
        let pk_bytes: [u8; 32] = bs58::decode(sol.address())
            .into_vec()
            .unwrap()
            .try_into()
            .unwrap();
        let sig_bytes: [u8; 64] = bs58::decode(&sig_b58)
            .into_vec()
            .unwrap()
            .try_into()
            .unwrap();
        let vk = VerifyingKey::from_bytes(&pk_bytes).unwrap();
        vk.verify(msg.as_bytes(), &Signature::from_bytes(&sig_bytes))
            .unwrap();

        let evm = TestEvmWallet::random();
        assert!(evm.address().starts_with("0x") && evm.address().len() == 42);
        let sig_hex = evm.sign_eip191_hex(msg);
        let raw = hex::decode(sig_hex.trim_start_matches("0x")).unwrap();
        assert_eq!(raw.len(), 65);
        let secp_sig = SecpSig::from_slice(&raw[..64]).unwrap();
        let rec_id = RecoveryId::from_byte(raw[64] - 27).unwrap();
        let prefix = format!("\x19Ethereum Signed Message:\n{}", msg.len());
        let mut h = Keccak::v256();
        h.update(prefix.as_bytes());
        h.update(msg.as_bytes());
        let mut digest = [0u8; 32];
        h.finalize(&mut digest);
        let recovered = SecpVk::recover_from_prehash(&digest, &secp_sig, rec_id).unwrap();
        let recovered_addr = format!(
            "0x{}",
            hex::encode(&keccak256(&recovered.to_encoded_point(false).as_bytes()[1..])[12..])
        );
        assert_eq!(recovered_addr, evm.address());
        assert!(is_valid_challenge_nonce(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        ));
        assert!(!is_valid_challenge_nonce("short"));
    }
}
