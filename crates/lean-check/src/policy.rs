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

/// Canonical Lean 4 export mechanism for a given attester policy version.
///
/// Policy v6 (`Lean v4.35.0`) and v7 (`Lean v4.36.0`) use the toolchain's built-in
/// `leanexport` binary; policies v1–v5 and v8 (`Lean v4.31.0` / Verity) use the
/// external `lake exe lean4export` package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LeanExporter {
    /// Toolchain built-in `leanexport` (Policy v6, v7).
    BuiltinLeanExport,
    /// External Lake package `lake exe lean4export` (Policy v1..=v5, v8).
    LakeLean4Export,
}

impl LeanExporter {
    /// Canonical command prefix for invoking this exporter.
    pub const fn command(self) -> &'static str {
        match self {
            Self::BuiltinLeanExport => "leanexport",
            Self::LakeLean4Export => "lake exe lean4export",
        }
    }

    /// True when the toolchain ships built-in `leanexport`.
    pub const fn is_builtin(self) -> bool {
        matches!(self, Self::BuiltinLeanExport)
    }
}

/// Return the canonical [`LeanExporter`] for Lean attester policy `version` (`1..=8`),
/// or `None` for unknown policy versions.
pub const fn policy_exporter(version: u8) -> Option<LeanExporter> {
    match version {
        1..=5 | 8 => Some(LeanExporter::LakeLean4Export),
        6 | 7 => Some(LeanExporter::BuiltinLeanExport),
        _ => None,
    }
}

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

/// Derive the canonical Lean runner `environment_id` for policy version `1..=8`
/// directly from the embedded policy JSON in [`ALL_CANONICAL_POLICIES`].
pub fn canonical_environment_id_for_policy(version: u32) -> Option<String> {
    let bytes = canonical_policy_json(version)?;
    let parsed: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if let Some(lock_sha) = parsed
        .get("environment_lock_sha256")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Some(lock_sha.to_string());
    }
    let toolchain = parsed
        .get("toolchain")
        .and_then(serde_json::Value::as_str)?;
    let tc_ver = toolchain.rsplit(':').next().unwrap_or(toolchain);
    let prefix12 = |key: &str| -> Option<&str> {
        parsed
            .get(key)
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| &s[..s.len().min(12)])
    };
    if let Some(rev) = prefix12("aeneas_rev") {
        Some(format!("aeneas-{tc_ver}-{rev}"))
    } else if let Some(rev) = prefix12("verity_rev") {
        Some(format!("verity-{tc_ver}-{rev}"))
    } else if let Some(rev) = prefix12("mathlib_rev") {
        Some(format!("mathlib-{tc_ver}-{rev}"))
    } else {
        Some(format!("lean4-{tc_ver}-core"))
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

    #[test]
    fn policy_exporter_maps_v1_through_v8_canonically() {
        for v in [1u8, 2, 3, 4, 5, 8] {
            let exp = policy_exporter(v).expect("known policy version");
            assert_eq!(exp, LeanExporter::LakeLean4Export, "policy v{v}");
            assert_eq!(exp.command(), "lake exe lean4export");
            assert!(!exp.is_builtin());
        }
        for v in [6u8, 7] {
            let exp = policy_exporter(v).expect("known policy version");
            assert_eq!(exp, LeanExporter::BuiltinLeanExport, "policy v{v}");
            assert_eq!(exp.command(), "leanexport");
            assert!(exp.is_builtin());
        }
        assert_eq!(policy_exporter(0), None);
        assert_eq!(policy_exporter(9), None);
        assert_eq!(policy_exporter(u8::MAX), None);
    }

    #[test]
    fn canonical_environment_id_for_policy_covers_v1_through_v8() {
        let mut seen = std::collections::BTreeSet::new();
        for (v, expected_prefix) in [
            (1u32, "lean4-"),
            (2, "mathlib-"),
            (3, "mathlib-"),
            (4, "sha256:"),
            (5, "sha256:"),
            (6, "mathlib-"),
            (7, "aeneas-"),
            (8, "verity-"),
        ] {
            let env_id = canonical_environment_id_for_policy(v)
                .unwrap_or_else(|| panic!("expected canonical environment_id for policy v{v}"));
            assert!(
                env_id.starts_with(expected_prefix),
                "policy v{v} env_id should start with {expected_prefix}, got {env_id}"
            );
            seen.insert(env_id);
        }
        assert!(seen.len() >= 4, "expected distinct environment families");
        assert_eq!(canonical_environment_id_for_policy(0), None);
        assert_eq!(canonical_environment_id_for_policy(9), None);
    }
}
