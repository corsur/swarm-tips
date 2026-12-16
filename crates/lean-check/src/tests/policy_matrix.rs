//! Tier-1 ($0 deterministic) combinatorial matrix across ALL canonical Lean 4
//! policies (`v1..=v8`) loaded directly from `policies/lean-attester-policy-v*.json`:
//!
//!   Policy (1..=8)
//!     × Polarity (Proof, DisproofOptedIn, DisproofUnopted)
//!     × Defect (Clean, Sorry, NativeDecide, DisallowedImport, ReservedNamespace, RedeclareStatement)
//!
//! Plus cross-consistency assertions verifying `policy_exporter`, `policy_mode_and_imports`,
//! `ALL_CANONICAL_POLICIES`, and export-kernel vs two-stage policy metadata stay aligned.

use crate::{
    canonical_policy_json, policy_exporter, policy_mode_and_imports, precheck, precheck_two_stage,
    CheckMode, CheckRequest, LeanExporter, PreCheck, TwoStagePreCheck, ALL_CANONICAL_POLICIES,
    BIDIRECTIONAL_POLARITY_MARKER,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PolarityCase {
    Proof,
    DisproofOptedIn,
    DisproofUnopted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProofDefect {
    Clean,
    Sorry,
    NativeDecide,
    DisallowedImport,
    ReservedNamespace,
    RedeclareStatement,
}

const POLARITIES: &[PolarityCase] = &[
    PolarityCase::Proof,
    PolarityCase::DisproofOptedIn,
    PolarityCase::DisproofUnopted,
];

const DEFECTS: &[ProofDefect] = &[
    ProofDefect::Clean,
    ProofDefect::Sorry,
    ProofDefect::NativeDecide,
    ProofDefect::DisallowedImport,
    ProofDefect::ReservedNamespace,
    ProofDefect::RedeclareStatement,
];

fn build_statement(mode: CheckMode, imports: &[String], polarity: PolarityCase) -> String {
    let mut lines = Vec::new();
    if polarity == PolarityCase::DisproofOptedIn {
        lines.push(format!("-- {BIDIRECTIONAL_POLARITY_MARKER}"));
    }
    if mode != CheckMode::SelfContained {
        if let Some(first) = imports.first() {
            lines.push(format!("import {first}"));
        }
    }
    lines.push("def statementProp : Prop := True".to_string());
    lines.join("\n")
}

fn build_proof(
    mode: CheckMode,
    imports: &[String],
    polarity: PolarityCase,
    defect: ProofDefect,
) -> String {
    let mut lines = Vec::new();
    match defect {
        ProofDefect::DisallowedImport => {
            lines.push("import DefinitelyNotAllowedPkg.Evil".to_string());
        }
        _ if mode != CheckMode::SelfContained => {
            if let Some(first) = imports.first() {
                lines.push(format!("import {first}"));
            }
        }
        _ => {}
    }

    if defect == ProofDefect::ReservedNamespace {
        lines.push("namespace SwarmVerifyTarget".to_string());
    }
    if defect == ProofDefect::RedeclareStatement {
        lines.push("def statementProp : Prop := True".to_string());
    }

    let body = match defect {
        ProofDefect::Sorry => "by sorry",
        ProofDefect::NativeDecide => "by native_decide",
        _ => match polarity {
            PolarityCase::Proof => "trivial",
            PolarityCase::DisproofOptedIn | PolarityCase::DisproofUnopted => "by exact id",
        },
    };

    match polarity {
        PolarityCase::Proof => {
            lines.push(format!("theorem proof : statementProp := {body}"));
        }
        PolarityCase::DisproofOptedIn | PolarityCase::DisproofUnopted => {
            lines.push(format!("theorem disproof : ¬ statementProp := {body}"));
        }
    }

    if defect == ProofDefect::ReservedNamespace {
        lines.push("end SwarmVerifyTarget".to_string());
    }
    lines.join("\n")
}

#[test]
fn exhaustive_policy_v1_through_v8_metadata_and_precheck_matrix() {
    assert_eq!(ALL_CANONICAL_POLICIES.len(), 8);
    let mut cells_verified: usize = 0;

    for &(version, filename, bytes) in ALL_CANONICAL_POLICIES {
        let parsed: serde_json::Value =
            serde_json::from_slice(bytes).unwrap_or_else(|e| panic!("{filename}: {e}"));
        let policy_id = parsed["version"].as_u64().expect("version integer");
        assert_eq!(policy_id, u64::from(version));
        assert_eq!(canonical_policy_json(version), Some(bytes));

        // Exporter classification must match canonical v1..=v8 table.
        let v_u8 = u8::try_from(version).expect("policy fits in u8");
        let exporter = policy_exporter(v_u8).expect("exporter defined for v1..=v8");
        match version {
            6 | 7 => assert_eq!(exporter, LeanExporter::BuiltinLeanExport),
            1..=5 | 8 => assert_eq!(exporter, LeanExporter::LakeLean4Export),
            _ => unreachable!("unexpected policy version {version}"),
        }

        let (mode, import_allowlist) =
            policy_mode_and_imports(version).expect("policy_mode_and_imports defined");
        let expected_mode = match version {
            1 => CheckMode::SelfContained,
            2 | 3 => CheckMode::Mathlib,
            4 => CheckMode::Composable,
            5..=8 => CheckMode::ExportKernel,
            _ => unreachable!("unexpected policy version {version}"),
        };
        assert_eq!(mode, expected_mode, "policy v{version} CheckMode");
        if version == 1 {
            assert!(import_allowlist.is_empty());
        } else {
            assert!(
                !import_allowlist.is_empty(),
                "policy v{version} must declare non-empty import_allowlist"
            );
        }
        if version == 7 {
            assert!(
                import_allowlist.iter().any(|m| m == "Aeneas"),
                "policy v7 must allow Aeneas"
            );
        }
        if version == 8 {
            assert!(
                import_allowlist.iter().any(|m| m == "Verity"),
                "policy v8 must allow Verity"
            );
        }

        // Combinatorial precheck sweep across polarity × defect for both single-stage & two-stage.
        for &polarity in POLARITIES {
            for &defect in DEFECTS {
                let stmt = build_statement(mode, &import_allowlist, polarity);
                let proof = build_proof(mode, &import_allowlist, polarity, defect);
                let req = CheckRequest {
                    statement: stmt,
                    proof,
                    statement_def: "statementProp".to_string(),
                    entry_theorem: "proof".to_string(),
                    axiom_allowlist: super::allowlist(),
                    max_build_secs: 240,
                    max_build_mem_mb: 4096,
                    mode,
                    import_allowlist: import_allowlist.clone(),
                };

                let should_pass_two_stage =
                    defect == ProofDefect::Clean && polarity != PolarityCase::DisproofUnopted;

                match precheck_two_stage(&req) {
                    TwoStagePreCheck::Proceed(_) => {
                        assert!(
                            should_pass_two_stage,
                            "policy v{version} ({polarity:?}, {defect:?}) unexpectedly PASSED two-stage precheck"
                        );
                    }
                    TwoStagePreCheck::Fail { detail } => {
                        assert!(
                            !should_pass_two_stage,
                            "policy v{version} ({polarity:?}, {defect:?}) unexpectedly FAILED two-stage precheck: {detail}"
                        );
                    }
                    TwoStagePreCheck::StatementRejected { detail } => {
                        panic!(
                            "policy v{version} ({polarity:?}, {defect:?}) rejected valid campaign statement: {detail}"
                        );
                    }
                }

                // Single-stage precheck also forbids `namespace` globally (two-stage allows non-reserved namespaces).
                let should_pass_single = should_pass_two_stage;
                match precheck(&req) {
                    PreCheck::Proceed { .. } => {
                        assert!(
                            should_pass_single,
                            "policy v{version} ({polarity:?}, {defect:?}) unexpectedly PASSED single-stage precheck"
                        );
                    }
                    PreCheck::Fail { detail } => {
                        assert!(
                            !should_pass_single,
                            "policy v{version} ({polarity:?}, {defect:?}) unexpectedly FAILED single-stage precheck: {detail}"
                        );
                    }
                    PreCheck::StatementRejected { detail } => {
                        panic!(
                            "policy v{version} ({polarity:?}, {defect:?}) rejected statement in single-stage: {detail}"
                        );
                    }
                }
                cells_verified += 1;
            }
        }
    }

    assert_eq!(cells_verified, 8 * POLARITIES.len() * DEFECTS.len());
}
