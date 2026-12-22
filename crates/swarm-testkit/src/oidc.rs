//! Ephemeral RS256 OIDC Identity Provider & loopback JWKS server.
//!
//! Replaces opaque `"Bearer test"` / `"opaque-oidc-token-v1"` shortcuts across
//! IAM-gated services (`mcp-code-sandbox`, `mcp-external-egress`, `callback-forwarder`,
//! `shillbot-attester`, `shillbot-verifier`, `shorts-api`) with real RS256 signatures,
//! JWKS key rotation, and fail-closed negative token fixtures.

use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
use aws_lc_rs::rsa::{KeyPair, KeySize};
use base64::Engine as _;
use jsonwebtoken::jwk::{Jwk, KeyAlgorithm, PublicKeyUse};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub const GOOGLE_ISSUER: &str = "https://accounts.google.com";
pub const DEFAULT_KID: &str = "swarm-testkit-kid-1";

/// Ephemeral RS256 keypair + public JWK.
pub struct Rs256Key {
    pub kid: String,
    pub encoding_key: EncodingKey,
    pub jwk: Jwk,
}

impl Rs256Key {
    pub fn generate(kid: impl Into<String>) -> Self {
        let _ = jsonwebtoken::crypto::aws_lc::DEFAULT_PROVIDER.install_default();
        let kid = kid.into();
        let kp = KeyPair::generate(KeySize::Rsa2048).expect("generate ephemeral rsa-2048");
        let pkcs8 = AsDer::<Pkcs8V1Der<'static>>::as_der(&kp).expect("pkcs8 der");
        let b64 = base64::engine::general_purpose::STANDARD.encode(pkcs8.as_ref());
        let mut pem = String::from(concat!("-----BEGIN ", "PRIVATE KEY-----\n"));
        for chunk in b64.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(chunk).expect("ascii b64"));
            pem.push('\n');
        }
        pem.push_str(concat!("-----END ", "PRIVATE KEY-----\n"));
        let encoding_key = EncodingKey::from_rsa_pem(pem.as_bytes()).expect("rsa encoding key");
        let mut jwk =
            Jwk::from_encoding_key(&encoding_key, Algorithm::RS256).expect("extract rsa jwk");
        jwk.common.key_id = Some(kid.clone());
        jwk.common.public_key_use = Some(PublicKeyUse::Signature);
        jwk.common.key_algorithm = Some(KeyAlgorithm::RS256);
        Self {
            kid,
            encoding_key,
            jwk,
        }
    }

    pub fn sign_rs256(&self, claims: &Value) -> String {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some(self.kid.clone());
        jsonwebtoken::encode(&header, claims, &self.encoding_key).expect("sign rs256 jwt")
    }
}

/// Loopback RS256 OIDC IdP serving `/oauth2/v3/certs` (Google JWKS format) and
/// optionally a GCE metadata identity endpoint (`/computeMetadata/v1/instance/service-accounts/default/identity`).
pub struct TestOidcIdp {
    active: Rs256Key,
    secondary: Option<Rs256Key>,
    server: Option<MockServer>,
}

impl TestOidcIdp {
    /// Create a pure in-memory IdP (for services accepting static JWKS JSON without HTTP).
    pub fn new(kid: impl Into<String>) -> Self {
        Self {
            active: Rs256Key::generate(kid),
            secondary: None,
            server: None,
        }
    }

    /// Start a loopback `wiremock` JWKS server serving `GET /oauth2/v3/certs`.
    pub async fn start() -> Self {
        Self::start_with_kid(DEFAULT_KID).await
    }

    /// Start a loopback JWKS server with an explicit initial `kid`.
    pub async fn start_with_kid(kid: impl Into<String>) -> Self {
        let mut idp = Self::new(kid);
        let server = MockServer::start().await;
        idp.mount_jwks(&server).await;
        idp.server = Some(server);
        idp
    }

    /// Add a second valid key to the JWKS set (for `kid` rotation tests) and remount.
    pub async fn with_rotated_key(mut self, next_kid: impl Into<String>) -> Self {
        self.secondary = Some(Rs256Key::generate(next_kid));
        if let Some(server) = &self.server {
            server.reset().await;
            self.mount_jwks(server).await;
        }
        self
    }

    async fn mount_jwks(&self, server: &MockServer) {
        let body = self.jwks_json();
        Mock::given(method("GET"))
            .and(path("/oauth2/v3/certs"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "application/json")
                    .insert_header("cache-control", "public, max-age=300")
                    .set_body_string(body),
            )
            .mount(server)
            .await;
    }

    /// Mount a fake GCE metadata identity endpoint returning a valid RS256 token for `(aud, sa)`.
    pub async fn mount_metadata_identity(&self, aud: &str, sa_email: &str) -> String {
        let server = self
            .server
            .as_ref()
            .expect("TestOidcIdp::start must be called before mounting metadata endpoint");
        let token = self.mint_valid(aud, sa_email);
        Mock::given(method("GET"))
            .and(path(
                "/computeMetadata/v1/instance/service-accounts/default/identity",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_string(token))
            .mount(server)
            .await;
        format!(
            "{}/computeMetadata/v1/instance/service-accounts/default/identity",
            server.uri()
        )
    }

    pub fn jwks_url(&self) -> String {
        let server = self
            .server
            .as_ref()
            .expect("TestOidcIdp::start must be called to get jwks_url");
        format!("{}/oauth2/v3/certs", server.uri())
    }

    pub fn jwks_json(&self) -> String {
        let mut keys = vec![&self.active.jwk];
        if let Some(sec) = &self.secondary {
            keys.push(&sec.jwk);
        }
        json!({ "keys": keys }).to_string()
    }

    pub fn active_kid(&self) -> &str {
        &self.active.kid
    }

    /// Mint a valid RS256 Google OIDC ID token (`exp = now + 300s`).
    pub fn mint_valid(&self, aud: &str, sa_email: &str) -> String {
        self.active.sign_rs256(&json!({
            "iss": GOOGLE_ISSUER,
            "aud": aud,
            "exp": now_secs() + 300,
            "iat": now_secs(),
            "sub": format!("sub:{sa_email}"),
            "email": sa_email,
            "email_verified": true,
        }))
    }

    /// Mint a valid RS256 token signed by the rotated secondary key.
    pub fn mint_with_secondary_key(&self, aud: &str, sa_email: &str) -> String {
        let sec = self
            .secondary
            .as_ref()
            .expect("with_rotated_key must be called first");
        sec.sign_rs256(&json!({
            "iss": GOOGLE_ISSUER,
            "aud": aud,
            "exp": now_secs() + 300,
            "iat": now_secs(),
            "sub": format!("sub:{sa_email}"),
            "email": sa_email,
            "email_verified": true,
        }))
    }

    /// Mint a complete set of fail-closed negative token cases for security matrix tests.
    pub fn negative_cases(
        &self,
        expected_aud: &str,
        allowed_sa: &str,
    ) -> Vec<(&'static str, String)> {
        let valid = self.mint_valid(expected_aud, allowed_sa);
        let mut parts: Vec<&str> = valid.split('.').collect();
        parts[2] = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let tampered_sig = parts.join(".");

        let expired = self.active.sign_rs256(&json!({
            "iss": GOOGLE_ISSUER,
            "aud": expected_aud,
            "exp": now_secs() - 600,
            "email": allowed_sa,
            "email_verified": true,
        }));
        let wrong_aud = self.active.sign_rs256(&json!({
            "iss": GOOGLE_ISSUER,
            "aud": "https://wrong-audience.a.run.app",
            "exp": now_secs() + 300,
            "email": allowed_sa,
            "email_verified": true,
        }));
        let wrong_iss = self.active.sign_rs256(&json!({
            "iss": "https://evil.example.com",
            "aud": expected_aud,
            "exp": now_secs() + 300,
            "email": allowed_sa,
            "email_verified": true,
        }));
        let wrong_sa = self.active.sign_rs256(&json!({
            "iss": GOOGLE_ISSUER,
            "aud": expected_aud,
            "exp": now_secs() + 300,
            "email": "attacker@coordination-game-prod.iam.gserviceaccount.com",
            "email_verified": true,
        }));
        let unverified_email = self.active.sign_rs256(&json!({
            "iss": GOOGLE_ISSUER,
            "aud": expected_aud,
            "exp": now_secs() + 300,
            "email": allowed_sa,
            "email_verified": false,
        }));
        let unknown_kid_key = Rs256Key::generate("unknown-kid-999");
        let unknown_kid = unknown_kid_key.sign_rs256(&json!({
            "iss": GOOGLE_ISSUER,
            "aud": expected_aud,
            "exp": now_secs() + 300,
            "email": allowed_sa,
            "email_verified": true,
        }));
        let hs256_downgrade = jsonwebtoken::encode(
            &Header::new(Algorithm::HS256),
            &json!({
                "iss": GOOGLE_ISSUER,
                "aud": expected_aud,
                "exp": now_secs() + 300,
                "email": allowed_sa,
                "email_verified": true,
            }),
            &EncodingKey::from_secret(b"downgrade-secret"),
        )
        .expect("hs256 token");

        vec![
            ("opaque_bearer_test", "test".to_string()),
            ("tampered_signature", tampered_sig),
            ("expired", expired),
            ("wrong_audience", wrong_aud),
            ("wrong_issuer", wrong_iss),
            ("wrong_service_account", wrong_sa),
            ("unverified_email", unverified_email),
            ("unknown_kid", unknown_kid),
            ("hs256_downgrade", hs256_downgrade),
        ]
    }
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

    #[tokio::test]
    async fn test_oidc_idp_serves_jwks_and_rotates_keys() {
        let idp = TestOidcIdp::start()
            .await
            .with_rotated_key("swarm-testkit-kid-2")
            .await;
        let jwks: Value = serde_json::from_str(&idp.jwks_json()).unwrap();
        assert_eq!(jwks["keys"].as_array().unwrap().len(), 2);
        let tok1 = idp.mint_valid(
            "https://svc.a.run.app",
            "caller@proj.iam.gserviceaccount.com",
        );
        let tok2 = idp.mint_with_secondary_key(
            "https://svc.a.run.app",
            "caller@proj.iam.gserviceaccount.com",
        );
        assert_eq!(
            jsonwebtoken::decode_header(&tok1).unwrap().kid.as_deref(),
            Some(DEFAULT_KID)
        );
        assert_eq!(
            jsonwebtoken::decode_header(&tok2).unwrap().kid.as_deref(),
            Some("swarm-testkit-kid-2")
        );
        assert_eq!(
            idp.negative_cases(
                "https://svc.a.run.app",
                "caller@proj.iam.gserviceaccount.com"
            )
            .len(),
            9
        );
    }
}
