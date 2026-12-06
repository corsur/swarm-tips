//! Canonical Lean attester policy manifests embedded directly from
//! `policies/lean-attester-policy-v{1..8}.json`.
//!
//! Having `lean-check` own the single source of truth ensures the runner,
//! attester, and standalone `lean-verify-local` CLI evaluate the exact same
//! policy bytes with zero drift.

/// Canonical Lean attester policy v1 (`self-contained`).
pub const LEAN_POLICY_V1_JSON: &[u8] =
    include_bytes!("../../../policies/lean-attester-policy-v1.json");

/// Canonical Lean attester policy v2 (`mathlib`, 240s budget).
pub const LEAN_POLICY_V2_JSON: &[u8] =
    include_bytes!("../../../policies/lean-attester-policy-v2.json");

/// Canonical Lean attester policy v3 (`mathlib`, 600s budget).
pub const LEAN_POLICY_V3_JSON: &[u8] =
    include_bytes!("../../../policies/lean-attester-policy-v3.json");

/// Canonical Lean attester policy v4 (`composable`: Mathlib + Zeta23 + SwarmProofs).
pub const LEAN_POLICY_V4_JSON: &[u8] =
    include_bytes!("../../../policies/lean-attester-policy-v4.json");

/// Canonical Lean attester policy v5 (`export-kernel`: zero untrusted Lean execution).
pub const LEAN_POLICY_V5_JSON: &[u8] =
    include_bytes!("../../../policies/lean-attester-policy-v5.json");

/// Canonical Lean attester policy v6 (`export-kernel`: Lean v4.35.0 + Mathlib, 5h budget).
pub const LEAN_POLICY_V6_JSON: &[u8] =
    include_bytes!("../../../policies/lean-attester-policy-v6.json");

/// Canonical Lean attester policy v7 (`export-kernel`: Lean v4.36.0 + Aeneas + Mathlib, 5h budget).
pub const LEAN_POLICY_V7_JSON: &[u8] =
    include_bytes!("../../../policies/lean-attester-policy-v7.json");

/// Canonical Lean attester policy v8 (`export-kernel`: Lean v4.31.0 + Verity + Mathlib, 5h budget).
pub const LEAN_POLICY_V8_JSON: &[u8] =
    include_bytes!("../../../policies/lean-attester-policy-v8.json");

/// All canonical Lean attester policies as `(version, filename, raw_json_bytes)`.
pub const ALL_CANONICAL_POLICIES: &[(u32, &str, &[u8])] = &[
    (1, "lean-attester-policy-v1.json", LEAN_POLICY_V1_JSON),
    (2, "lean-attester-policy-v2.json", LEAN_POLICY_V2_JSON),
    (3, "lean-attester-policy-v3.json", LEAN_POLICY_V3_JSON),
    (4, "lean-attester-policy-v4.json", LEAN_POLICY_V4_JSON),
    (5, "lean-attester-policy-v5.json", LEAN_POLICY_V5_JSON),
    (6, "lean-attester-policy-v6.json", LEAN_POLICY_V6_JSON),
    (7, "lean-attester-policy-v7.json", LEAN_POLICY_V7_JSON),
    (8, "lean-attester-policy-v8.json", LEAN_POLICY_V8_JSON),
];

/// Return the exact canonical policy JSON bytes for policy version `1..=8`.
pub fn canonical_policy_json(version: u32) -> Option<&'static [u8]> {
    match version {
        1 => Some(LEAN_POLICY_V1_JSON),
        2 => Some(LEAN_POLICY_V2_JSON),
        3 => Some(LEAN_POLICY_V3_JSON),
        4 => Some(LEAN_POLICY_V4_JSON),
        5 => Some(LEAN_POLICY_V5_JSON),
        6 => Some(LEAN_POLICY_V6_JSON),
        7 => Some(LEAN_POLICY_V7_JSON),
        8 => Some(LEAN_POLICY_V8_JSON),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy_mode_and_imports;

    #[test]
    fn all_canonical_policies_are_valid_json_with_matching_versions() {
        assert_eq!(ALL_CANONICAL_POLICIES.len(), 8);
        for (idx, &(version, filename, bytes)) in ALL_CANONICAL_POLICIES.iter().enumerate() {
            let expected_version = u32::try_from(idx + 1).expect("8 policies fit in u32");
            assert_eq!(version, expected_version);
            assert_eq!(filename, format!("lean-attester-policy-v{version}.json"));
            assert!(!bytes.is_empty(), "{filename} must not be empty");
            assert_eq!(canonical_policy_json(version), Some(bytes));

            let parsed: serde_json::Value =
                serde_json::from_slice(bytes).unwrap_or_else(|e| panic!("{filename}: {e}"));
            let obj = parsed
                .as_object()
                .unwrap_or_else(|| panic!("{filename} must parse as a JSON object"));
            assert_eq!(
                obj.get("version").and_then(serde_json::Value::as_u64),
                Some(u64::from(version)),
                "{filename} version field mismatch"
            );
            assert_eq!(
                obj.get("name").and_then(serde_json::Value::as_str),
                Some("lean-attester-policy"),
                "{filename} name field mismatch"
            );
            let axioms = obj
                .get("axiom_allowlist")
                .and_then(serde_json::Value::as_array)
                .unwrap_or_else(|| panic!("{filename} missing axiom_allowlist"));
            assert!(
                !axioms.is_empty(),
                "{filename} axiom_allowlist must not be empty"
            );

            // Verify import_allowlist stays in sync with `policy_mode_and_imports`.
            let (_, expected_imports) = policy_mode_and_imports(version)
                .unwrap_or_else(|e| panic!("policy_mode_and_imports({version}): {e}"));
            let manifest_imports: Vec<String> = obj
                .get("import_allowlist")
                .and_then(serde_json::Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default();
            assert_eq!(
                manifest_imports, expected_imports,
                "{filename} import_allowlist drifted from policy_mode_and_imports"
            );
        }
    }

    #[test]
    fn canonical_policy_json_rejects_unknown_versions() {
        assert!(canonical_policy_json(0).is_none());
        assert!(canonical_policy_json(9).is_none());
        assert!(canonical_policy_json(u32::MAX).is_none());
    }
}
