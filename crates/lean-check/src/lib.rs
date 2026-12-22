//! Pure LeanProof check logic + the runner ⇄ attester wire contract.
//!
//! This crate holds everything that decides pass/fail for a deterministic
//! Lean proof check EXCEPT the actual process spawn (that lives in the
//! zero-credential `shillbot-lean-runner`, which is the only place untrusted
//! agent proof code executes). Splitting it out means:
//!   * the untrusted-code executor (runner) and the key-holder (attester)
//!     share ONE definition of the wire types — no drift;
//!   * every string-level decision (token scans, compose, axiom evaluation)
//!     is unit-tested here once, with no I/O.
//!
//! ```text
//!   attester (holds oracle key)          runner (holds NOTHING)
//!   ─────────────────────────            ──────────────────────
//!   build CheckRequest  ───── HTTP ────►  precheck(statement,proof)
//!   (statement, proof,                      ├─ statement bad    → StatementRejected
//!    policy fields,                         ├─ proof token      → Fail
//!    import_allowlist,                      ├─ statement import → StatementRejected
//!    lean_mode)                             ├─ proof import     → Fail
//!                                           └─ Proceed → compose (SelfContained
//!                                              verbatim | Mathlib: hoist+dedupe
//!                                              imports) → spawn lean → evaluate
//!   decide(response)    ◄──── HTTP ─────  CheckResponse{verdict,axioms,detail}
//!     ├─ Pass ⇒ re-check axioms ⊆ allow-list  (cheap guard vs runner bugs)
//!     ├─ Fail ⇒ score 0
//!     └─ StatementRejected ⇒ Conflict  (single deterministic run — see lean.rs)
//! ```
#![deny(warnings)]
#![deny(clippy::all)]

mod kernel;
mod lexer;
pub mod policy;
mod precheck;
pub mod spec_wall;
mod types;

#[cfg(test)]
mod tests;

pub use kernel::{
    evaluate_con_checker_output, evaluate_lean_output, evaluate_nanoda_output, evaluate_stage_b,
    evaluate_stage_b_reader, evaluate_stage_b_reader_with_polarity, evaluate_stage_b_with_polarity,
    inspect_lean4export, inspect_lean4export_auto_polarity, inspect_lean4export_reader,
    inspect_lean4export_reader_auto_polarity, inspect_lean4export_reader_with_polarity,
    inspect_lean4export_reader_with_trusted_swarm_proofs, inspect_lean4export_with_polarity,
    inspect_lean4export_with_trusted_swarm_proofs, is_valid_swarm_proof_symbol, parse_axioms,
    parse_lean_diagnostics, validate_used_swarm_proofs, ExportInspection, LeanEvaluation, LeanRun,
    NanodaConfig,
};
pub use lexer::{
    first_disallowed_import, forbidden_token, forbidden_token_with_line,
    sanitize_cold_rfq_statement, strip_lean_comments_preserving_syntax, PROOF_FORBIDDEN,
    PROOF_FORBIDDEN_TWO_STAGE, STATEMENT_FORBIDDEN, TWO_STAGE_COMMAND_ONLY_FORBIDDEN,
};
pub use policy::{
    canonical_environment_id_for_policy, canonical_policy_json, policy_exporter, LeanExporter,
    ALL_CANONICAL_POLICIES, LEAN_POLICY_V1_JSON, LEAN_POLICY_V2_JSON, LEAN_POLICY_V3_JSON,
    LEAN_POLICY_V4_JSON, LEAN_POLICY_V5_JSON, LEAN_POLICY_V6_JSON, LEAN_POLICY_V7_JSON,
    LEAN_POLICY_V8_JSON,
};
pub use precheck::{
    check_proof_source, check_statement_source, compose_challenge_file, compose_check_file,
    extract_statement_preamble, first_declaration_name, has_entry_declaration,
    policy_mode_and_imports, precheck, precheck_two_stage, resolve_guard_target,
    validate_and_compose_target_statement, validate_lake_project_lean_file, GuardTarget,
};
pub use spec_wall::{
    audit_spec_wall, generate_spec_mutations, validate_comparator_json, ComparatorAudit, Severity,
    SpecFinding, SpecMutant, SpecWallError, SpecWallReport, MAX_COMPARATOR_ENTRIES,
    MAX_COMPARATOR_JSON_BYTES, MAX_SPEC_MUTANTS, MAX_SPEC_SOURCE_BYTES, STANDARD_PERMITTED_AXIOMS,
};
pub use types::{
    check_proof_limits, compute_proof_metrics, parse_proof_limits, statement_allows_disproof,
    CheckMode, CheckRequest, CheckRequestEnvelope, CheckResponse, CheckVerdict, ConCheckerVerdict,
    JobMode, JobResult, JobSpec, KernelVerdictRecord, LeanDiagnostic, PreCheck, ProofLimits,
    ProofMetrics, TargetStatementPlan, TwoStagePlan, TwoStagePreCheck, ALWAYS_FORBIDDEN_AXIOMS,
    BIDIRECTIONAL_POLARITY_MARKER, CHALLENGE_MODULE, CHECK_MODULE,
    DEFAULT_COMPRESSION_MAX_LINE_WIDTH, GUARD_THEOREM, MAX_COLD_RFQ_IDENT_CHARS,
    MAX_COLD_RFQ_STATEMENT_BYTES, MAX_LINE_WIDTH_DIRECTIVE, MAX_PROOF_BYTES_DIRECTIVE,
    MAX_PROOF_LINES_DIRECTIVE, SUBMISSION_MODULE, TARGET_STATEMENT_MODULE, TARGET_STATEMENT_PROP,
};
