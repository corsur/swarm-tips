//! Canonical verification-descriptor and attestation byte layout — the
//! cross-VM contract for the deterministic-verification engine.
//!
//! Product-neutral by design: the engine is the substrate and Shillbot is
//! vertical #1, so nothing here names a product. Scoping to a deployment
//! comes from `chain_tag` + `contract` + `subject_id` inside the signed
//! payload. Future verification categories (code-via-tests, NP-witness)
//! append new `VerificationKind` values — never reorder.
//!
//! Same rules as `cert_schema`: every field is one 32-byte big-endian
//! word, byte-identical to Solidity `abi.encode` for value types; the
//! Solidity mirror (`evm/src/VerifyLib.sol`) is held equal by the golden
//! vectors in `tests/fixtures/verify-vectors.json`.
//!
//! Signature conventions:
//! - EVM: the attester signs `AttestationCert::digest()` with
//!   `cosign::sign_digest_eth` (v = 27/28); the contract recovers via
//!   `ECDSA.recover` and compares against its allow-listed signer.
//! - Solana: the attester authorizes by signing the transaction as the
//!   on-chain `oracle_authority` `Signer`; the digest is stored in the
//!   task's `verification_hash` as the audit binding.

use crate::words::{push_u16, push_u64, push_u8, push_word};

/// keccak256("SWARM_VERIFY_V1") — asserted in tests.
pub const VERIFY_MAGIC: [u8; 32] = [
    0x7e, 0xff, 0x0b, 0xaa, 0x43, 0xb6, 0xe1, 0xec, 0x3b, 0x5a, 0xea, 0xb4, 0x22, 0xb0, 0xe6, 0x7a,
    0x20, 0x04, 0x0c, 0x06, 0x2b, 0x6c, 0x03, 0xb9, 0xf8, 0x7b, 0x17, 0x20, 0x9b, 0xa2, 0x5b, 0x7c,
];

/// keccak256("SWARM_ATTEST_V1") — asserted in tests.
pub const ATTEST_MAGIC: [u8; 32] = [
    0xbf, 0x58, 0xed, 0xde, 0xf1, 0x6c, 0x0f, 0x8d, 0x19, 0xb1, 0x09, 0x88, 0x73, 0xeb, 0x58, 0xca,
    0xbb, 0x7a, 0xa9, 0x8c, 0xa4, 0x0b, 0x6e, 0x0a, 0xa0, 0x3d, 0x9c, 0xd1, 0xd9, 0x96, 0x34, 0xec,
];

pub const VERIFY_SCHEMA_VERSION: u16 = 1;

/// Encoded sizes: every field is one 32-byte word.
pub const DESCRIPTOR_WORDS: usize = 6;
pub const ATTESTATION_WORDS: usize = 10;

/// keccak256 of the exact bytes of `policies/lean-attester-policy-v1.json`
/// — the v1 deterministic-Lean verification policy (pinned toolchain,
/// axiom allow-list, resource caps). Asserted against the file in tests;
/// changing the policy file means a NEW policy version + new id, never a
/// mutation of this one.
pub const LEAN_POLICY_V1_ID: [u8; 32] = [
    0xd5, 0x2a, 0x2a, 0xa6, 0x8b, 0xdb, 0xc5, 0xf3, 0x4d, 0x3a, 0xcb, 0x0b, 0xc4, 0xdc, 0xdf, 0xd4,
    0x93, 0x6e, 0xa8, 0xab, 0x93, 0x0e, 0x6d, 0x0c, 0xd3, 0x71, 0x74, 0xdf, 0x19, 0xdb, 0x1e, 0xab,
];

/// keccak256 of the exact bytes of `policies/lean-attester-policy-v2.json`
/// — the v2 `mathlib` verification policy (pinned mathlib rev + toolchain
/// `leanprover/lean4:v4.30.0`, `import_allowlist: ["Mathlib"]`, same axiom
/// allow-list as v1, raised resource caps). A NEW policy version = a NEW id;
/// v1 is never mutated. Still `verification_kind = DeterministicAttested` —
/// only the 32-byte policy id changes on the wire.
pub const LEAN_POLICY_V2_ID: [u8; 32] = [
    0x3f, 0xd3, 0x2d, 0x5b, 0xa4, 0x9a, 0xf6, 0x4e, 0x26, 0xec, 0xef, 0xc7, 0x26, 0x22, 0x34, 0xe1,
    0x47, 0x32, 0xfe, 0xed, 0xbe, 0xbc, 0xce, 0xaa, 0xac, 0x3c, 0x99, 0x8c, 0x1a, 0x4d, 0x4e, 0xa0,
];

/// keccak256 of the exact bytes of `policies/lean-attester-policy-v3.json`
/// — the v3 `mathlib-heavy` verification policy: identical to v2 (same
/// pinned mathlib rev + toolchain `leanprover/lean4:v4.30.0`, same axiom
/// allow-list) except `max_build_secs` is raised 240 → 600. It exists for
/// statements whose targeted Mathlib imports pull a heavy transitive stack
/// (e.g. `Mathlib.NumberTheory.LSeries.RiemannZeta` alone loads in ~411s,
/// over the v2 cap). A NEW policy version = a NEW id; v2 is never mutated.
/// Still `verification_kind = DeterministicAttested` — only the 32-byte
/// policy id changes on the wire.
pub const LEAN_POLICY_V3_ID: [u8; 32] = [
    0x98, 0x48, 0x53, 0xe2, 0xec, 0x3a, 0x1c, 0x9d, 0xcc, 0x98, 0x66, 0x12, 0x11, 0x20, 0x40, 0x0f,
    0x09, 0xdd, 0x93, 0x52, 0x86, 0x3d, 0xcd, 0x04, 0x72, 0x80, 0x72, 0x59, 0x87, 0x28, 0x09, 0xa3,
];

/// keccak256 of the exact bytes of `policies/lean-attester-policy-v4.json`.
/// V4 binds a canonical challenge manifest (statement, reusable dependency
/// closure, environment, and Apache-2.0 reuse terms) into the existing
/// on-chain 32-byte commitment without changing either program layout.
pub const LEAN_POLICY_V4_ID: [u8; 32] = [
    0xd6, 0xa0, 0x0c, 0xfb, 0x26, 0x1c, 0x71, 0x36, 0xc7, 0x4c, 0x6f, 0x29, 0xd5, 0x3a, 0x2c, 0xfc,
    0xdb, 0xbc, 0xa1, 0x2d, 0x52, 0x0c, 0x63, 0xc2, 0x5b, 0x09, 0xb9, 0x05, 0x69, 0xf2, 0x05, 0x33,
];

/// keccak256 of the exact bytes of `policies/lean-attester-policy-v5.json`.
/// V5 enables export-only independent kernel verification (`export-kernel`
/// mode checked by dual independent checkers `con-leche` + `con-ron` under
/// `json-compare`) for arbitrarily large proofs with a 7-day minimum
/// challenge window. Published policy bytes are immutable.
pub const LEAN_POLICY_V5_ID: [u8; 32] = [
    0x96, 0xd9, 0x39, 0xb8, 0xf9, 0xab, 0xc9, 0x3e, 0x62, 0x9c, 0x57, 0x64, 0x9e, 0x31, 0x3e, 0x65,
    0xa9, 0x92, 0xc3, 0xe8, 0xba, 0x8f, 0x8e, 0xf6, 0xa3, 0x49, 0xd1, 0xd9, 0xbe, 0xc1, 0xe4, 0xbd,
];

/// keccak256 of the exact bytes of `policies/lean-attester-policy-v6.json`.
/// V6 upgrades the `export-kernel` toolchain to `leanprover/lean4:v4.35.0`
/// with Mathlib `56a005855ea17e0b0958f73ec801ae140b0a1679` (`import_allowlist:
/// ["Mathlib"]`, 5h build cap, dual independent checkers `con-leche` +
/// `con-ron` under `json-compare`). Published policy bytes are immutable.
pub const LEAN_POLICY_V6_ID: [u8; 32] = [
    0x10, 0x15, 0x99, 0x9b, 0x9d, 0xbb, 0xd7, 0x99, 0xc9, 0x87, 0x15, 0xb6, 0x44, 0x93, 0x20, 0xf7,
    0xbf, 0x3c, 0xdb, 0xeb, 0x43, 0x73, 0xc4, 0x27, 0x17, 0x78, 0xb0, 0xcf, 0xc0, 0x2c, 0x6f, 0xfd,
];

/// keccak256 of the exact bytes of `policies/lean-attester-policy-v7.json`.
/// V7 enables Aeneas (Rust MIR → Lean 4) verification on `leanprover/lean4:v4.36.0`
/// with Mathlib `fc4f59e577feb1a4956671bc04ac18aaaf8cd842`, Aeneas
/// `7d2dc3990a5947c7769da8ef5e16c028fc49b592`, and Charon
/// `e24d723784bbaf54f33165d3b50ef1fe056de168` (`import_allowlist:
/// ["Aeneas", "Mathlib"]`, 5h build cap, dual independent checkers `con-leche` +
/// `con-ron` under `json-compare`). Published policy bytes are immutable.
pub const LEAN_POLICY_V7_ID: [u8; 32] = [
    0x2a, 0x7d, 0xc0, 0x80, 0xe6, 0x39, 0xd3, 0x21, 0x0f, 0x47, 0xa4, 0x06, 0x35, 0x19, 0x4e, 0x15,
    0xe6, 0x78, 0x07, 0x2b, 0xdb, 0xc5, 0x39, 0xa9, 0x29, 0xd1, 0x83, 0xb3, 0x4c, 0x98, 0x4c, 0x25,
];

/// keccak256 of the exact bytes of `policies/lean-attester-policy-v8.json`.
/// V8 enables Verity (Solidity -> Lean 4) verification on `leanprover/lean4:v4.31.0`
/// with Mathlib `fabf563a7c95a166b8d7b6efca11c8b4dc9d911f`, Verity
/// `7265baa246a33adfb69164ed9c57c5ada9b369e2`, and pinned offline `solc`
/// `0.8.30+commit.73712a01` (zero `solc` / `solidity_import` at verification time;
/// 5h build cap, dual independent checkers `con-leche` + `con-ron` under
/// `json-compare`). Published policy bytes are immutable.
pub const LEAN_POLICY_V8_ID: [u8; 32] = [
    0x87, 0x58, 0xcb, 0x2d, 0x03, 0x12, 0x4b, 0x32, 0x54, 0xc5, 0x2f, 0xe8, 0xc1, 0xbc, 0xb9, 0xe8,
    0x7c, 0x32, 0x1d, 0x17, 0x5d, 0x86, 0xc9, 0x96, 0x53, 0x85, 0x3a, 0xd2, 0xe8, 0x3e, 0xe3, 0x2c,
];

/// keccak256 of the exact bytes of `policies/onchain-action-policy-v1.json` —
/// the v1 deterministic RPC-quorum `PlatformType::OnChainAction (11)` VOW policy.
pub const ONCHAIN_ACTION_POLICY_V1_ID: [u8; 32] = [
    0x68, 0xeb, 0xd4, 0xb1, 0x8b, 0x74, 0x00, 0xc6, 0x7b, 0xca, 0x5d, 0x46, 0xdb, 0x6d, 0x16, 0x84,
    0x70, 0x70, 0xc4, 0xd8, 0x83, 0x51, 0x7a, 0x1f, 0xde, 0xb5, 0xc3, 0x99, 0xcc, 0xef, 0x3d, 0x9f,
];

/// How a task's verification is adjudicated. The numeric values are part
/// of the cross-chain wire format AND the on-chain `Task.verification_kind`
/// byte — append-only, never reorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum VerificationKind {
    /// Legacy path: an oracle feed (Switchboard on Solana) or an
    /// attester-signed continuum score (EVM) reports a composite metric.
    OracleMetrics = 0,
    /// A deterministic checker (e.g. pinned-Lean proof check) re-runnable
    /// by anyone; the attester's signature releases a binary score.
    DeterministicAttested = 1,
}

impl VerificationKind {
    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::OracleMetrics),
            1 => Some(Self::DeterministicAttested),
            _ => None,
        }
    }
}

/// What was verified, under which rules: the statement, the policy that
/// constrains acceptable proofs of it, and the artifact that discharged it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyDescriptor {
    /// `VerificationKind` discriminant.
    pub verification_kind: u8,
    /// SHA-256 of the canonical statement source (e.g. `Statement.lean`).
    pub statement_commitment: [u8; 32],
    /// keccak256 of the exact policy-manifest bytes (toolchain pin, axiom
    /// allow-list, resource caps) — e.g. `LEAN_POLICY_V1_ID`.
    pub policy_id: [u8; 32],
    /// SHA-256 of the submitted artifact bytes (zero until submission).
    pub artifact_hash: [u8; 32],
}

impl VerifyDescriptor {
    /// Canonical payload: 6 words, 192 bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(DESCRIPTOR_WORDS.saturating_mul(crate::words::WORD));
        push_word(&mut out, &VERIFY_MAGIC);
        push_u16(&mut out, VERIFY_SCHEMA_VERSION);
        push_u8(&mut out, self.verification_kind);
        push_word(&mut out, &self.statement_commitment);
        push_word(&mut out, &self.policy_id);
        push_word(&mut out, &self.artifact_hash);
        debug_assert_eq!(
            out.len(),
            DESCRIPTOR_WORDS.saturating_mul(crate::words::WORD)
        );
        out
    }
}

/// The attestation an allow-listed attester signs to release payment for
/// one subject (task) on one deployment of one chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttestationCert {
    /// keccak256 of the CAIP-2 chain string (chain-registry convention).
    pub chain_tag: [u8; 32],
    /// Program ID (Solana, 32 bytes) or contract address (EVM, 20 bytes
    /// left-padded to 32) — same convention as `CertLeg.contract`.
    pub contract: [u8; 32],
    /// The task/subject id within that deployment.
    pub subject_id: u64,
    pub descriptor: VerifyDescriptor,
    /// Verification score. `DeterministicAttested` admits only 0 or
    /// MAX_SCORE (1_000_000); `OracleMetrics` admits the continuum.
    pub score: u64,
}

impl AttestationCert {
    /// Canonical payload: 10 words, 320 bytes. The descriptor is embedded
    /// flattened (its own magic is not repeated — `ATTEST_MAGIC` domain-
    /// separates the whole payload).
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(ATTESTATION_WORDS.saturating_mul(crate::words::WORD));
        push_word(&mut out, &ATTEST_MAGIC);
        push_u16(&mut out, VERIFY_SCHEMA_VERSION);
        push_word(&mut out, &self.chain_tag);
        push_word(&mut out, &self.contract);
        push_u64(&mut out, self.subject_id);
        push_u8(&mut out, self.descriptor.verification_kind);
        push_word(&mut out, &self.descriptor.statement_commitment);
        push_word(&mut out, &self.descriptor.policy_id);
        push_word(&mut out, &self.descriptor.artifact_hash);
        push_u64(&mut out, self.score);
        debug_assert_eq!(
            out.len(),
            ATTESTATION_WORDS.saturating_mul(crate::words::WORD)
        );
        out
    }

    /// The signing digest (EVM: `sign_digest_eth`; Solana: stored as
    /// `verification_hash`).
    #[cfg(feature = "keccak")]
    pub fn digest(&self) -> [u8; 32] {
        crate::cert_schema::keccak256(&self.encode())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_descriptor() -> VerifyDescriptor {
        VerifyDescriptor {
            verification_kind: VerificationKind::DeterministicAttested as u8,
            statement_commitment: [0x51; 32],
            policy_id: LEAN_POLICY_V1_ID,
            artifact_hash: [0x53; 32],
        }
    }

    fn sample_attestation() -> AttestationCert {
        AttestationCert {
            chain_tag: [0x61; 32],
            contract: [0x62; 32],
            subject_id: 42,
            descriptor: sample_descriptor(),
            score: 1_000_000,
        }
    }

    #[test]
    fn encoded_sizes_are_fixed() {
        assert_eq!(sample_descriptor().encode().len(), 192);
        assert_eq!(sample_attestation().encode().len(), 320);
    }

    #[test]
    fn encoding_is_field_order_sensitive() {
        let base = sample_descriptor();
        let mut swapped = base.clone();
        core::mem::swap(&mut swapped.statement_commitment, &mut swapped.policy_id);
        assert_ne!(base.encode(), swapped.encode());

        let base = sample_attestation();
        let mut swapped = base.clone();
        core::mem::swap(&mut swapped.chain_tag, &mut swapped.contract);
        assert_ne!(base.encode(), swapped.encode());
    }

    #[test]
    fn small_ints_are_left_padded_be_words() {
        let bytes = sample_attestation().encode();
        // Word 1 is the schema version: 30 zero bytes then 0x00 0x01.
        let version_word = &bytes[32..64];
        assert!(version_word[..30].iter().all(|b| *b == 0));
        assert_eq!(&version_word[30..], &[0x00, 0x01]);
        // Last word is score = 1_000_000 = 0x0F4240.
        let last = &bytes[bytes.len() - 32..];
        assert!(last[..29].iter().all(|b| *b == 0));
        assert_eq!(&last[29..], &[0x0F, 0x42, 0x40]);
    }

    #[test]
    fn verification_kind_round_trips_and_rejects_unknown() {
        for value in 0..=1u8 {
            let kind = VerificationKind::from_u8(value).expect("known kind");
            assert_eq!(kind as u8, value);
        }
        assert_eq!(VerificationKind::from_u8(2), None);
        assert_eq!(VerificationKind::from_u8(255), None);
    }

    #[cfg(feature = "keccak")]
    #[test]
    fn magic_constants_match_their_preimages() {
        use crate::cert_schema::keccak256;
        assert_eq!(keccak256(b"SWARM_VERIFY_V1"), VERIFY_MAGIC);
        assert_eq!(keccak256(b"SWARM_ATTEST_V1"), ATTEST_MAGIC);
    }

    #[cfg(feature = "keccak")]
    #[test]
    fn lean_policy_id_pins_the_manifest_bytes() {
        use crate::cert_schema::keccak256;
        let manifest = include_bytes!("../../../policies/lean-attester-policy-v1.json");
        assert_eq!(
            keccak256(manifest),
            LEAN_POLICY_V1_ID,
            "policy manifest bytes changed — a policy change is a NEW policy \
             version with a new id, never a mutation of v1"
        );
    }

    #[cfg(feature = "keccak")]
    #[test]
    fn lean_policy_v2_id_pins_the_manifest_bytes() {
        use crate::cert_schema::keccak256;
        let manifest = include_bytes!("../../../policies/lean-attester-policy-v2.json");
        assert_eq!(
            keccak256(manifest),
            LEAN_POLICY_V2_ID,
            "v2 policy manifest bytes changed — a policy change is a NEW policy \
             version with a new id, never a mutation of an existing one"
        );
    }

    #[cfg(feature = "keccak")]
    #[test]
    fn lean_policy_v3_id_pins_the_manifest_bytes() {
        use crate::cert_schema::keccak256;
        let manifest = include_bytes!("../../../policies/lean-attester-policy-v3.json");
        assert_eq!(
            keccak256(manifest),
            LEAN_POLICY_V3_ID,
            "v3 policy manifest bytes changed — a policy change is a NEW policy \
             version with a new id, never a mutation of an existing one"
        );
    }

    #[cfg(feature = "keccak")]
    #[test]
    fn lean_policy_v4_id_pins_the_manifest_bytes() {
        use crate::cert_schema::keccak256;
        let manifest = include_bytes!("../../../policies/lean-attester-policy-v4.json");
        assert_eq!(
            keccak256(manifest),
            LEAN_POLICY_V4_ID,
            "v4 policy manifest bytes changed — published policy bytes are immutable"
        );
    }

    #[cfg(feature = "keccak")]
    #[test]
    fn lean_policy_v5_id_pins_the_manifest_bytes() {
        use crate::cert_schema::keccak256;
        let manifest = include_bytes!("../../../policies/lean-attester-policy-v5.json");
        assert_eq!(
            keccak256(manifest),
            LEAN_POLICY_V5_ID,
            "v5 policy manifest bytes changed — published policy bytes are immutable"
        );
        assert_ne!(LEAN_POLICY_V5_ID, LEAN_POLICY_V4_ID);
        let mut cert_v4 = sample_attestation();
        cert_v4.descriptor.policy_id = LEAN_POLICY_V4_ID;
        let mut cert_v5 = cert_v4.clone();
        cert_v5.descriptor.policy_id = LEAN_POLICY_V5_ID;
        assert_ne!(cert_v4.digest(), cert_v5.digest());
    }

    #[cfg(feature = "keccak")]
    #[test]
    fn lean_policy_v6_id_pins_the_manifest_bytes() {
        use crate::cert_schema::keccak256;
        let manifest = include_bytes!("../../../policies/lean-attester-policy-v6.json");
        assert_eq!(
            keccak256(manifest),
            LEAN_POLICY_V6_ID,
            "v6 policy manifest bytes changed — published policy bytes are immutable"
        );
        let all_ids = [
            LEAN_POLICY_V1_ID,
            LEAN_POLICY_V2_ID,
            LEAN_POLICY_V3_ID,
            LEAN_POLICY_V4_ID,
            LEAN_POLICY_V5_ID,
            LEAN_POLICY_V6_ID,
            LEAN_POLICY_V7_ID,
            LEAN_POLICY_V8_ID,
        ];
        for (i, a) in all_ids.iter().enumerate() {
            for (j, b) in all_ids.iter().enumerate() {
                if i != j {
                    assert_ne!(a, b, "policy IDs at indices {i} and {j} must be distinct");
                }
            }
        }
        let mut cert_v5 = sample_attestation();
        cert_v5.descriptor.policy_id = LEAN_POLICY_V5_ID;
        let mut cert_v6 = cert_v5.clone();
        cert_v6.descriptor.policy_id = LEAN_POLICY_V6_ID;
        assert_ne!(cert_v5.digest(), cert_v6.digest());
    }

    #[cfg(feature = "keccak")]
    #[test]
    fn lean_policy_v7_id_pins_the_manifest_bytes() {
        use crate::cert_schema::keccak256;
        let manifest = include_bytes!("../../../policies/lean-attester-policy-v7.json");
        assert_eq!(
            keccak256(manifest),
            LEAN_POLICY_V7_ID,
            "v7 policy manifest bytes changed — published policy bytes are immutable"
        );
        assert_ne!(LEAN_POLICY_V7_ID, LEAN_POLICY_V6_ID);
        let mut cert_v6 = sample_attestation();
        cert_v6.descriptor.policy_id = LEAN_POLICY_V6_ID;
        let mut cert_v7 = cert_v6.clone();
        cert_v7.descriptor.policy_id = LEAN_POLICY_V7_ID;
        assert_ne!(cert_v6.digest(), cert_v7.digest());
    }

    #[cfg(feature = "keccak")]
    #[test]
    fn lean_policy_v8_id_pins_the_manifest_bytes() {
        use crate::cert_schema::keccak256;
        let manifest = include_bytes!("../../../policies/lean-attester-policy-v8.json");
        assert_eq!(
            keccak256(manifest),
            LEAN_POLICY_V8_ID,
            "v8 policy manifest bytes changed — published policy bytes are immutable"
        );
        assert_ne!(LEAN_POLICY_V8_ID, LEAN_POLICY_V7_ID);
        let mut cert_v7 = sample_attestation();
        cert_v7.descriptor.policy_id = LEAN_POLICY_V7_ID;
        let mut cert_v8 = cert_v7.clone();
        cert_v8.descriptor.policy_id = LEAN_POLICY_V8_ID;
        assert_ne!(cert_v7.digest(), cert_v8.digest());
    }

    #[cfg(feature = "keccak")]
    #[test]
    fn onchain_action_policy_v1_id_pins_the_manifest_bytes() {
        use crate::cert_schema::keccak256;
        let manifest = include_bytes!("../../../policies/onchain-action-policy-v1.json");
        assert_eq!(
            keccak256(manifest),
            ONCHAIN_ACTION_POLICY_V1_ID,
            "onchain-action v1 policy manifest bytes changed — published policy bytes are immutable"
        );
    }

    #[cfg(feature = "keccak")]
    #[test]
    fn v2_policy_id_is_bound_into_the_attestation_digest() {
        // The descriptor/attestation encoding is policy-id-agnostic (the v1
        // golden vectors pin the byte layout), so the v2 id flows through the
        // same Rust↔Solidity encode + on-chain verification_hash / EVM
        // createTask(policyId) path unchanged. This confirms the id is actually
        // in the SIGNED digest preimage: swapping v1→v2 changes the digest, and
        // it stays deterministic.
        let cart = |pid: [u8; 32]| AttestationCert {
            chain_tag: [0x61; 32],
            contract: [0x62; 32],
            subject_id: 42,
            descriptor: VerifyDescriptor {
                verification_kind: VerificationKind::DeterministicAttested as u8,
                statement_commitment: [0x51; 32],
                policy_id: pid,
                artifact_hash: [0x53; 32],
            },
            score: 1_000_000,
        };
        let v1_digest = cart(LEAN_POLICY_V1_ID).digest();
        let v2_digest = cart(LEAN_POLICY_V2_ID).digest();
        assert_ne!(
            v1_digest, v2_digest,
            "policy id must be bound into the attestation digest"
        );
        assert_eq!(
            v2_digest,
            cart(LEAN_POLICY_V2_ID).digest(),
            "digest must be deterministic"
        );
    }

    #[cfg(feature = "keccak")]
    #[test]
    fn digest_binds_every_field() {
        let base = sample_attestation();
        let base_digest = base.digest();

        let mut other = base.clone();
        other.subject_id = 43;
        assert_ne!(other.digest(), base_digest);

        let mut other = base.clone();
        other.score = 0;
        assert_ne!(other.digest(), base_digest);

        let mut other = base.clone();
        other.descriptor.artifact_hash = [0x54; 32];
        assert_ne!(other.digest(), base_digest);

        let mut other = base.clone();
        other.descriptor.verification_kind = VerificationKind::OracleMetrics as u8;
        assert_ne!(other.digest(), base_digest);
    }

    #[cfg(feature = "keccak")]
    #[test]
    fn solana_mainnet_v8_vow_v2_attestation_cert_vector() {
        use crate::cert_schema::keccak256;
        // Cross-language Rust↔TypeScript VOW v2 golden vector pinned in
        // `sdk/client/src/vow/verify.test.ts` (Solana Mainnet + Shillbot
        // `2tR37nqMpwdV4DVUHjzUmL1rH2DtkA8zrRA4EAhT7KMi` + Lean Policy v8).
        let chain_tag = keccak256(b"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp");
        let shillbot_program_id_bytes: [u8; 32] = [
            28, 7, 124, 129, 74, 19, 228, 168, 126, 66, 193, 171, 116, 11, 13, 253, 81, 236, 166,
            143, 80, 16, 121, 65, 252, 114, 27, 112, 122, 127, 168, 137,
        ];
        let cert = AttestationCert {
            chain_tag,
            contract: shillbot_program_id_bytes,
            subject_id: 42,
            descriptor: VerifyDescriptor {
                verification_kind: VerificationKind::DeterministicAttested as u8,
                statement_commitment: [0x11; 32],
                policy_id: LEAN_POLICY_V8_ID,
                artifact_hash: [0x22; 32],
            },
            score: 1_000_000,
        };
        let expected_digest: [u8; 32] = [
            0x00, 0x81, 0x12, 0x13, 0x00, 0xc6, 0x5a, 0xad, 0x19, 0x00, 0xb7, 0xa7, 0x34, 0x01,
            0x10, 0x5d, 0xa3, 0x9f, 0x6e, 0xe9, 0x2a, 0xe9, 0xb9, 0xce, 0xa2, 0xc1, 0xab, 0xeb,
            0xc7, 0x52, 0x75, 0xe3,
        ];
        assert_eq!(cert.digest(), expected_digest);
    }
}
