//! Dev-only boundary test helpers shared across `swarm-tips-repo` and `coordination-app`.
//!
//! Strictly capped at **3** security & chain boundary modules:
//! 1. [`oidc`] — Ephemeral RS256 keypair(s) + loopback `/oauth2/v3/certs` JWKS IdP.
//! 2. [`solana_rpc`] — Mutable in-memory Solana JSON-RPC ledger supporting PDA closure (`close_account`).
//! 3. [`wallet_auth`] — Real Ed25519 (SIWS) & secp256k1 (SIWE) signers + Bearer JWT fixtures.
//!
//! Never add business-logic fakes or fake Firestore stores here.

pub mod oidc;
pub mod solana_rpc;
pub mod wallet_auth;
