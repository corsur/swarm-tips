use serde::{Deserialize, Serialize};

use crate::lexer::strip_lean_comments;

/// Name of the appended type-forcing theorem. An implementation detail of the
/// self-contained invocation, not part of any policy file.
pub const GUARD_THEOREM: &str = "swarm_verify_guard";

/// Pre-compiled trusted target statement module name for Stage A / Stage B.
pub const TARGET_STATEMENT_MODULE: &str = "TargetStatement";

/// Canonical target proposition constant inside `TargetStatement.olean` that
/// `Check.lean` binds `swarm_verify_guard` against and Stage B verifies in the
/// `lean4export` declaration DAG.
pub const TARGET_STATEMENT_PROP: &str = "SwarmVerifyTarget.statementProp";

/// Untrusted solver proof module name compiled in Stage A.
pub const SUBMISSION_MODULE: &str = "Submission";

/// Trusted guard module name compiled in Stage A and exported in Stage B.
pub const CHECK_MODULE: &str = "Check";

/// Trusted challenge module name (`:= sorry`) compiled cleanly on the server
/// and exported to `challenge.ndjson` for `con-leche --compare` / `con-ron --compare`.
pub const CHALLENGE_MODULE: &str = "Challenge";

/// Built-in unsound / compiler-trust axioms that are unconditionally rejected
/// in Stage B even if a caller misconfigures an allow-list.
pub const ALWAYS_FORBIDDEN_AXIOMS: &[&str] = &[
    "sorryAx",
    "Lean.ofReduceBool",
    "ofReduceBool",
    "Lean.ofReduceNat",
    "ofReduceNat",
    "Lean.reduceNat",
    "reduceNat",
    "Lean.reduceBool",
    "reduceBool",
    "Lean.trustCompiler",
    "trustCompiler",
];
/// Opt-in marker in a campaign's `statement_lean` that permits disproof
/// submissions (`theorem disproof : ¬ statementProp` or `theorem proof : ¬ statementProp`).
/// Absent this marker, only positive proofs of `statementProp` are accepted.
pub const BIDIRECTIONAL_POLARITY_MARKER: &str = "swarm:polarity=bidirectional";

/// Opt-in proof-compression directives embedded in a campaign's `statement_lean`
/// header comments (e.g., `-- swarm:max_proof_lines=80`). Enforced identically
/// across campaign creation, static preflight, and `shillbot-lean-runner` without
/// altering policy hashes or on-chain program accounts.
pub const MAX_PROOF_LINES_DIRECTIVE: &str = "swarm:max_proof_lines=";
pub const MAX_PROOF_BYTES_DIRECTIVE: &str = "swarm:max_proof_bytes=";
pub const MAX_LINE_WIDTH_DIRECTIVE: &str = "swarm:max_line_width=";

/// Default max non-comment code line width (characters) enforced whenever
/// `swarm:max_proof_lines=<N>` is present, preventing single-line semicolon-stuffing.
pub const DEFAULT_COMPRESSION_MAX_LINE_WIDTH: u32 = 120;

const MIN_MAX_PROOF_LINES: u32 = 1;
const MAX_MAX_PROOF_LINES: u32 = 10_000;
const MIN_MAX_PROOF_BYTES: u64 = 64;
const MAX_MAX_PROOF_BYTES: u64 = 5 * 1024 * 1024;
const MIN_MAX_LINE_WIDTH: u32 = 40;
const MAX_MAX_LINE_WIDTH: u32 = 500;

/// Proof-compression limits parsed from a campaign's `statement_lean`.
#[must_use = "proof_limits parsed from statement_lean must be checked or enforced"]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofLimits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_proof_lines: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_proof_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_line_width: Option<u32>,
}

impl ProofLimits {
    pub fn is_empty(&self) -> bool {
        self.max_proof_lines.is_none()
            && self.max_proof_bytes.is_none()
            && self.max_line_width.is_none()
    }
}

/// Deterministic comment-stripped size metrics for a submitted Lean 4 proof.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofMetrics {
    /// Non-blank lines remaining after stripping Lean `--` and `/- ... -/` comments.
    pub code_lines: u32,
    /// Total raw lines in submitted proof (including comments/docstrings).
    pub total_lines: u32,
    /// UTF-8 byte length of non-blank comment-stripped code lines (newline-separated).
    pub code_bytes: u64,
    /// Raw UTF-8 byte length of submitted proof.
    pub raw_bytes: u64,
    /// Maximum character width across non-blank comment-stripped code lines.
    pub max_line_width: u32,
}

/// Structured Lean 4 compiler diagnostic parsed from Stage A elaboration output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeanDiagnostic {
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub severity: String,
    pub message: String,
}

/// Returns `true` when the campaign statement explicitly opts into accepting
/// either a proof or a refutation (`-- swarm:polarity=bidirectional`).
pub fn statement_allows_disproof(statement: &str) -> bool {
    statement.contains(BIDIRECTIONAL_POLARITY_MARKER)
}

fn parse_directive_token(statement: &str, directive: &str) -> Result<Option<String>, String> {
    let mut found: Option<String> = None;
    let mut rest = statement;
    while let Some(pos) = rest.find(directive) {
        let after = &rest[pos + directive.len()..];
        let raw_tok: String = after
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != ',' && *c != ';')
            .collect();
        let tok = raw_tok.trim_end_matches("-/").trim().to_string();
        if tok.is_empty() {
            return Err(format!(
                "directive `{directive}` in statement is missing a numeric value"
            ));
        }
        if let Some(ref prev) = found {
            if prev != &tok {
                return Err(format!(
                    "conflicting `{directive}` directives in statement (`{prev}` vs `{tok}`)"
                ));
            }
        } else {
            found = Some(tok);
        }
        rest = after;
    }
    Ok(found)
}

/// Parse optional proof-compression directives (`swarm:max_proof_lines=`,
/// `swarm:max_proof_bytes=`, `swarm:max_line_width=`) from `statement_lean`.
///
/// Whenever `max_proof_lines` is present without an explicit `max_line_width`,
/// automatically enforces `DEFAULT_COMPRESSION_MAX_LINE_WIDTH` (120 chars) so
/// solvers cannot bypass line budgets by collapsing proofs onto a single line.
pub fn parse_proof_limits(statement: &str) -> Result<ProofLimits, String> {
    let max_proof_lines = match parse_directive_token(statement, MAX_PROOF_LINES_DIRECTIVE)? {
        Some(tok) => {
            let n = tok.parse::<u32>().map_err(|_| {
                format!(
                    "invalid `{MAX_PROOF_LINES_DIRECTIVE}{tok}` in statement (expected integer)"
                )
            })?;
            if !(MIN_MAX_PROOF_LINES..=MAX_MAX_PROOF_LINES).contains(&n) {
                return Err(format!(
                    "`{MAX_PROOF_LINES_DIRECTIVE}{n}` out of allowed range ({MIN_MAX_PROOF_LINES}..={MAX_MAX_PROOF_LINES})"
                ));
            }
            Some(n)
        }
        None => None,
    };

    let max_proof_bytes = match parse_directive_token(statement, MAX_PROOF_BYTES_DIRECTIVE)? {
        Some(tok) => {
            let n = tok.parse::<u64>().map_err(|_| {
                format!(
                    "invalid `{MAX_PROOF_BYTES_DIRECTIVE}{tok}` in statement (expected integer)"
                )
            })?;
            if !(MIN_MAX_PROOF_BYTES..=MAX_MAX_PROOF_BYTES).contains(&n) {
                return Err(format!(
                    "`{MAX_PROOF_BYTES_DIRECTIVE}{n}` out of allowed range ({MIN_MAX_PROOF_BYTES}..={MAX_MAX_PROOF_BYTES})"
                ));
            }
            Some(n)
        }
        None => None,
    };

    let explicit_line_width = match parse_directive_token(statement, MAX_LINE_WIDTH_DIRECTIVE)? {
        Some(tok) => {
            let n = tok.parse::<u32>().map_err(|_| {
                format!("invalid `{MAX_LINE_WIDTH_DIRECTIVE}{tok}` in statement (expected integer)")
            })?;
            if !(MIN_MAX_LINE_WIDTH..=MAX_MAX_LINE_WIDTH).contains(&n) {
                return Err(format!(
                    "`{MAX_LINE_WIDTH_DIRECTIVE}{n}` out of allowed range ({MIN_MAX_LINE_WIDTH}..={MAX_MAX_LINE_WIDTH})"
                ));
            }
            Some(n)
        }
        None => None,
    };

    let max_line_width =
        explicit_line_width.or_else(|| max_proof_lines.map(|_| DEFAULT_COMPRESSION_MAX_LINE_WIDTH));

    Ok(ProofLimits {
        max_proof_lines,
        max_proof_bytes,
        max_line_width,
    })
}

/// Compute deterministic comment-stripped code line/byte/width metrics for a proof.
pub fn compute_proof_metrics(proof: &str) -> ProofMetrics {
    let cleaned = strip_lean_comments(proof);
    let total_lines = u32::try_from(proof.lines().count()).unwrap_or(u32::MAX);
    let raw_bytes = u64::try_from(proof.len()).unwrap_or(u64::MAX);
    let mut code_lines: u32 = 0;
    let mut code_bytes: u64 = 0;
    let mut max_line_width: u32 = 0;

    for line in cleaned.lines() {
        let trimmed_end = line.trim_end();
        if trimmed_end.trim().is_empty() {
            continue;
        }
        if code_lines > 0 {
            code_bytes = code_bytes.saturating_add(1); // separating '\n'
        }
        code_lines = code_lines.saturating_add(1);
        code_bytes =
            code_bytes.saturating_add(u64::try_from(trimmed_end.len()).unwrap_or(u64::MAX));
        let width = u32::try_from(trimmed_end.chars().count()).unwrap_or(u32::MAX);
        if width > max_line_width {
            max_line_width = width;
        }
    }

    ProofMetrics {
        code_lines,
        total_lines,
        code_bytes,
        raw_bytes,
        max_line_width,
    }
}

/// Enforce optional proof-compression limits against computed proof metrics.
pub fn check_proof_limits(limits: &ProofLimits, metrics: &ProofMetrics) -> Result<(), String> {
    if let Some(max_lines) = limits.max_proof_lines {
        if metrics.code_lines > max_lines {
            let excess = metrics.code_lines.saturating_sub(max_lines);
            return Err(format!(
                "proof has {} code lines (max allowed: {max_lines}; compress by {excess} lines)",
                metrics.code_lines
            ));
        }
    }
    if let Some(max_bytes) = limits.max_proof_bytes {
        if metrics.code_bytes > max_bytes {
            let excess = metrics.code_bytes.saturating_sub(max_bytes);
            return Err(format!(
                "proof has {} code bytes (max allowed: {max_bytes}; compress by {excess} bytes)",
                metrics.code_bytes
            ));
        }
    }
    if let Some(max_width) = limits.max_line_width {
        if metrics.max_line_width > max_width {
            return Err(format!(
                "proof has a code line of {} chars (max line width: {max_width} chars to prevent single-line minification)",
                metrics.max_line_width
            ));
        }
    }
    Ok(())
}
/// Maximum byte length of a sanitized inline Lean statement in cold RFQs /
/// `sys:matchmaker` pings (Accord v2 safety bound).
pub const MAX_COLD_RFQ_STATEMENT_BYTES: usize = 4096;

/// Maximum identifier token length in cold inline RFQ statements (blocks
/// identifier-smuggled prompt injection).
pub const MAX_COLD_RFQ_IDENT_CHARS: usize = 64;
/// Execution mode. `SelfContained` (policy v1) runs plain `lean` on a proof with
/// no imports; `Mathlib` (policy v2/v3) hoists + allow-list-checks `import` lines
/// and runs `lean` against the baked mathlib `.olean` workspace; `Composable`
/// (policy v4) runs against baked Mathlib + Zeta23 + SwarmProofs; `LakeProject`
/// builds a multi-file `.tar.zst` Lake project; `ExportKernel` (policy v5/v6)
/// kernel-verifies a `lean4export` `.ndjson.zst` with zero untrusted Lean code
/// execution. Defaults to `SelfContained` so a v1 request deserializes unchanged.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckMode {
    #[default]
    SelfContained,
    Mathlib,
    Composable,
    #[serde(rename = "lake_project")]
    LakeProject,
    #[serde(rename = "export_kernel")]
    ExportKernel,
}

/// Request the attester sends to the runner. The attester (trusted key-holder)
/// selects the policy and passes only the fields the runner needs to execute —
/// the runner is stateless with respect to policy versions and holds no secrets.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckRequest {
    pub statement: String,
    pub proof: String,
    pub statement_def: String,
    pub entry_theorem: String,
    pub axiom_allowlist: Vec<String>,
    pub max_build_secs: u64,
    pub max_build_mem_mb: u64,
    /// Execution mode (default `SelfContained` so v1 requests parse unchanged).
    #[serde(default)]
    pub mode: CheckMode,
    /// Allowed `import` module prefixes (Mathlib mode only). A module is allowed
    /// if it equals an entry or starts with `<entry>.`. Empty in SelfContained.
    #[serde(default)]
    pub import_allowlist: Vec<String>,
}

/// Wire envelope for `POST /check` extending [`CheckRequest`] with an optional
/// Stage B kernel verification timeout override (`stage_b_timeout_secs`).
///
/// Uses `#[serde(flatten)]` so the JSON wire schema is identical to an optional
/// field on [`CheckRequest`] while keeping [`CheckRequest`] struct literals in
/// other workspace crates source-compatible.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckRequestEnvelope {
    #[serde(flatten)]
    pub request: CheckRequest,
    /// Optional Stage B (`lean4export` + `nanoda_bin`) wall-clock budget override
    /// in seconds (clamped by the runner to `1..=STAGE_B_KERNEL_TIMEOUT_SECS`).
    /// Used by dry-run preflights so they cap Stage B to 60s instead of 600s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_b_timeout_secs: Option<u64>,
}

impl From<CheckRequest> for CheckRequestEnvelope {
    fn from(request: CheckRequest) -> Self {
        Self {
            request,
            stage_b_timeout_secs: None,
        }
    }
}

/// The runner's verdict category. `Fail` is a valid attestation outcome
/// (score 0); `StatementRejected` means the campaign statement itself is
/// malformed (the attester turns this into a loud Conflict, not a 0 score).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckVerdict {
    Pass,
    Fail,
    StatementRejected,
}

/// The runner's reply. `axioms` carries the verified axiom set from Stage B
/// (`lean4export` + `nanoda`) on a `Pass` so the attester can independently
/// re-check them against its policy allow-list — the executor does not get the
/// last word on soundness.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckResponse {
    pub verdict: CheckVerdict,
    pub axioms: Vec<String>,
    /// Unforgeable `SwarmProofs.Generated.*` constants referenced in
    /// `swarm_verify_guard`'s minimal `lean4export` kernel DAG.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub used_swarm_proofs: Vec<String>,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<LeanDiagnostic>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<ProofMetrics>,
}

impl CheckResponse {
    pub fn pass(axioms: Vec<String>, detail: impl Into<String>) -> Self {
        Self {
            verdict: CheckVerdict::Pass,
            axioms,
            used_swarm_proofs: Vec::new(),
            detail: detail.into(),
            diagnostics: Vec::new(),
            metrics: None,
        }
    }

    pub fn fail(detail: impl Into<String>) -> Self {
        Self {
            verdict: CheckVerdict::Fail,
            axioms: Vec::new(),
            used_swarm_proofs: Vec::new(),
            detail: detail.into(),
            diagnostics: Vec::new(),
            metrics: None,
        }
    }

    pub fn statement_rejected(detail: impl Into<String>) -> Self {
        Self {
            verdict: CheckVerdict::StatementRejected,
            axioms: Vec::new(),
            used_swarm_proofs: Vec::new(),
            detail: detail.into(),
            diagnostics: Vec::new(),
            metrics: None,
        }
    }

    pub fn with_used_swarm_proofs(mut self, used_swarm_proofs: Vec<String>) -> Self {
        self.used_swarm_proofs = used_swarm_proofs;
        self
    }

    pub fn with_diagnostics(mut self, diagnostics: Vec<LeanDiagnostic>) -> Self {
        self.diagnostics = diagnostics;
        self
    }

    pub fn with_metrics(mut self, metrics: ProofMetrics) -> Self {
        self.metrics = Some(metrics);
        self
    }
}

/// Async Cloud Run Job / GCP Batch execution mode (`--job`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobMode {
    LakeProject,
    ExportKernel,
}

fn default_statement_def() -> String {
    "statementProp".to_string()
}

fn default_entry_theorem() -> String {
    "proof".to_string()
}

fn default_job_max_build_secs() -> u64 {
    3600
}

fn default_job_max_build_mem_mb() -> u64 {
    16_384
}

fn default_job_max_uncompressed_bytes() -> u64 {
    4 * 1024 * 1024 * 1024
}

/// Execution contract for `shillbot-lean-runner --job` (Cloud Run Jobs / GCP Batch).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobSpec {
    pub job_mode: JobMode,
    pub statement_lean: String,
    #[serde(default = "default_statement_def")]
    pub statement_def: String,
    #[serde(default = "default_entry_theorem")]
    pub entry_theorem: String,
    pub policy_version: u32,
    #[serde(default)]
    pub expected_disproof: bool,
    pub axiom_allowlist: Vec<String>,
    #[serde(default)]
    pub import_allowlist: Vec<String>,
    pub input_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_sha256: Option<String>,
    #[serde(default = "default_job_max_build_secs")]
    pub max_build_secs: u64,
    #[serde(default = "default_job_max_build_mem_mb")]
    pub max_build_mem_mb: u64,
    #[serde(default = "default_job_max_uncompressed_bytes")]
    pub max_uncompressed_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_output_path: Option<String>,
}

/// Structured verdict returned by `evaluate_con_checker_output` for
/// `leanprover/con-leche` and `leanprover/con-ron` (`--compare` contract).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", content = "data", rename_all = "snake_case")]
pub enum ConCheckerVerdict {
    Accepted {
        declarations: u64,
        justified_count: u64,
    },
    Rejected(String),
    Declined(String),
    Error(String),
}

/// Per-kernel verification outcome recorded in [`JobResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KernelVerdictRecord {
    pub checker: String,
    pub verdict: ConCheckerVerdict,
    pub duration_ms: u64,
}

/// Deterministic JSON result emitted by `shillbot-lean-runner --job`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobResult {
    pub verdict: CheckVerdict,
    pub axioms: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub used_swarm_proofs: Vec<String>,
    pub detail: String,
    #[serde(default)]
    pub declaration_count: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kernel_verdicts: Vec<KernelVerdictRecord>,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<LeanDiagnostic>,
    /// `true` when the verified kernel guard theorem proved `Not SwarmVerifyTarget.statementProp`
    /// on a bidirectional campaign (`-- swarm:polarity=bidirectional`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_disproof: bool,
}

impl JobResult {
    pub fn pass(
        axioms: Vec<String>,
        declaration_count: u64,
        kernel_verdicts: Vec<KernelVerdictRecord>,
        duration_ms: u64,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            verdict: CheckVerdict::Pass,
            axioms,
            used_swarm_proofs: Vec::new(),
            detail: detail.into(),
            declaration_count,
            kernel_verdicts,
            duration_ms,
            input_sha256: None,
            diagnostics: Vec::new(),
            is_disproof: false,
        }
    }

    pub fn fail(duration_ms: u64, detail: impl Into<String>) -> Self {
        Self {
            verdict: CheckVerdict::Fail,
            axioms: Vec::new(),
            used_swarm_proofs: Vec::new(),
            detail: detail.into(),
            declaration_count: 0,
            kernel_verdicts: Vec::new(),
            duration_ms,
            input_sha256: None,
            diagnostics: Vec::new(),
            is_disproof: false,
        }
    }

    pub fn statement_rejected(duration_ms: u64, detail: impl Into<String>) -> Self {
        Self {
            verdict: CheckVerdict::StatementRejected,
            axioms: Vec::new(),
            used_swarm_proofs: Vec::new(),
            detail: detail.into(),
            declaration_count: 0,
            kernel_verdicts: Vec::new(),
            duration_ms,
            input_sha256: None,
            diagnostics: Vec::new(),
            is_disproof: false,
        }
    }
}

/// Validated, server-composed `TargetStatement.lean` output used by multi-file
/// Lake project checks and Policy v5/v6 export-only kernel checks.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetStatementPlan {
    pub target_statement_source: String,
    pub statement_imports: Vec<String>,
    pub statement_open_lines: Vec<String>,
    pub allows_disproof: bool,
    pub proof_limits: ProofLimits,
}

/// Outcome of the pre-spawn checks. `Proceed` carries the composed Check.lean
/// source; the other two variants short-circuit without running Lean at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreCheck {
    Proceed { source: String },
    Fail { detail: String },
    StatementRejected { detail: String },
}

/// Split Stage A compilation units for the two-stage `lean4export` + `nanoda`
/// verification pipeline:
/// 1. `target_statement_source` (`TargetStatement.lean`) — trusted campaign
///    statement + `SwarmVerifyTarget.statementProp` alias, compiled FIRST into a
///    read-only `.olean` before untrusted code runs.
/// 2. `submission_source` (`Submission.lean`) — untrusted solver proof importing
///    `TargetStatement`, compiled inside the isolated sandbox.
/// 3. `check_source` (`Check.lean`) — trusted guard module importing
///    `TargetStatement` and `Submission` and defining `swarm_verify_guard` with
///    NO `#print axioms` stdout reliance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TwoStagePlan {
    pub target_statement_source: String,
    pub submission_source: String,
    pub check_source: String,
    /// Signed line offset mapping `Submission.lean` line numbers back to the
    /// solver's raw submitted `proof` source (`raw_line = sub_line + delta`).
    pub submission_line_delta: i32,
    /// Expected kernel polarity of `swarm_verify_guard`: `false` for positive
    /// (`SwarmVerifyTarget.statementProp`), `true` for disproof
    /// (`Not SwarmVerifyTarget.statementProp`). Enforced in Stage B against the
    /// exported kernel type expression.
    pub expected_disproof: bool,
}

/// Outcome of [`crate::precheck_two_stage`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TwoStagePreCheck {
    Proceed(TwoStagePlan),
    Fail { detail: String },
    StatementRejected { detail: String },
}
/// Cap a proof-influenced token before it goes into a response `detail`.
///
/// Axiom names are parsed out of Lean's stdout, which the submitted proof can
/// shape, so echoing them back verbatim let a submission choose our response
/// size. 120 chars is far above any real Lean identifier.
pub(crate) fn truncate_for_detail(s: &str) -> String {
    const MAX: usize = 120;
    if s.chars().count() <= MAX {
        return s.to_string();
    }
    let head: String = s.chars().take(MAX).collect();
    format!("{head}…")
}
