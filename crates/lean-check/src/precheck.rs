use crate::lexer::{
    extract_imports, forbidden_open_directive_with_line, forbidden_set_option_with_line,
    forbidden_token, forbidden_token_with_line, has_unclosed_delimiters, import_allowed,
    is_allowed_open_directive_line, is_ident_continue_char, is_valid_lean_decl_ident,
    module_matches_root, reserved_namespace_violation, reserved_qualified_declaration_violation,
    scan_lean_comments_closed, strip_lean_comments, PROOF_FORBIDDEN, PROOF_FORBIDDEN_TWO_STAGE,
    STATEMENT_FORBIDDEN,
};
use crate::types::{
    check_proof_limits, compute_proof_metrics, parse_proof_limits, statement_allows_disproof,
    truncate_for_detail, CheckMode, CheckRequest, PreCheck, TargetStatementPlan, TwoStagePlan,
    TwoStagePreCheck, BIDIRECTIONAL_POLARITY_MARKER, GUARD_THEOREM, SUBMISSION_MODULE,
    TARGET_STATEMENT_MODULE, TARGET_STATEMENT_PROP,
};

struct ValidatedSources {
    statement_imports: Vec<String>,
    statement_body: String,
    proof_imports: Vec<String>,
    proof_body: String,
}

enum ValidationReject {
    Fail(String),
    StatementRejected(String),
}

impl From<ValidationReject> for PreCheck {
    fn from(reject: ValidationReject) -> Self {
        match reject {
            ValidationReject::Fail(detail) => PreCheck::Fail { detail },
            ValidationReject::StatementRejected(detail) => PreCheck::StatementRejected { detail },
        }
    }
}

impl From<ValidationReject> for TwoStagePreCheck {
    fn from(reject: ValidationReject) -> Self {
        match reject {
            ValidationReject::Fail(detail) => TwoStagePreCheck::Fail { detail },
            ValidationReject::StatementRejected(detail) => {
                TwoStagePreCheck::StatementRejected { detail }
            }
        }
    }
}

fn validate_request_sources(
    req: &CheckRequest,
    two_stage: bool,
) -> Result<ValidatedSources, ValidationReject> {
    let proof_forbidden = if two_stage {
        PROOF_FORBIDDEN_TWO_STAGE
    } else {
        PROOF_FORBIDDEN
    };

    if !is_valid_lean_decl_ident(&req.statement_def) {
        return Err(ValidationReject::StatementRejected(format!(
            "statement_def `{}` is not a valid Lean identifier — malformed LeanProof campaign",
            truncate_for_detail(&req.statement_def)
        )));
    }
    if !is_valid_lean_decl_ident(&req.entry_theorem) {
        return Err(ValidationReject::Fail(format!(
            "entry_theorem `{}` is not a valid Lean identifier",
            truncate_for_detail(&req.entry_theorem)
        )));
    }

    if req.statement.is_empty() {
        return Err(ValidationReject::StatementRejected(
            "statement is empty — malformed LeanProof campaign".to_string(),
        ));
    }
    if let Some(reason) = has_unclosed_delimiters(&req.statement) {
        return Err(ValidationReject::StatementRejected(format!(
            "statement has {reason} — malformed LeanProof campaign"
        )));
    }
    if let Some(reason) = has_unclosed_delimiters(&req.proof) {
        return Err(ValidationReject::Fail(format!("proof has {reason}")));
    }

    // Validate header/non-header imports BEFORE token scans so disallowed
    // import paths such as `import System.IO` report the specific import
    // allow-list error instead of tripping on dotted-token `IO`.
    let (pre_stmt_imports, pre_stmt_body, pre_proof_imports, pre_proof_body) = match req.mode {
        CheckMode::SelfContained => {
            if forbidden_token(&req.statement, &["import"]).is_some() {
                return Err(ValidationReject::StatementRejected(
                    "statement contains `import` in self-contained mode — malformed LeanProof campaign".to_string(),
                ));
            }
            let (proof_imports, proof_body) = extract_imports(&req.proof);
            for module in &proof_imports {
                if module != TARGET_STATEMENT_MODULE {
                    return Err(ValidationReject::Fail(
                        "proof contains `import` in self-contained mode".to_string(),
                    ));
                }
            }
            if forbidden_token(&proof_body, &["import"]).is_some() {
                return Err(ValidationReject::Fail(
                    "proof contains `import` in self-contained mode".to_string(),
                ));
            }
            (Vec::new(), req.statement.clone(), Vec::new(), proof_body)
        }
        CheckMode::Mathlib
        | CheckMode::Composable
        | CheckMode::LakeProject
        | CheckMode::ExportKernel => {
            let (statement_imports, statement_body) = extract_imports(&req.statement);
            for module in &statement_imports {
                if !import_allowed(module, &req.import_allowlist) {
                    return Err(ValidationReject::StatementRejected(format!(
                        "statement imports `{module}`, not in the policy import allow-list — \
                         malformed LeanProof campaign"
                    )));
                }
            }
            if forbidden_token(&statement_body, &["import"]).is_some() {
                return Err(ValidationReject::StatementRejected(
                    "statement contains non-header `import` — malformed LeanProof campaign"
                        .to_string(),
                ));
            }

            let (raw_proof_imports, proof_body) = extract_imports(&req.proof);
            let mut proof_imports = Vec::with_capacity(raw_proof_imports.len());
            for module in raw_proof_imports {
                if module == TARGET_STATEMENT_MODULE {
                    continue;
                }
                if !import_allowed(&module, &req.import_allowlist) {
                    return Err(ValidationReject::Fail(format!(
                        "proof imports `{module}`, not in the policy import allow-list"
                    )));
                }
                proof_imports.push(module);
            }
            if forbidden_token(&proof_body, &["import"]).is_some() {
                return Err(ValidationReject::Fail(
                    "proof contains non-header `import`".to_string(),
                ));
            }
            (statement_imports, statement_body, proof_imports, proof_body)
        }
    };

    if let Some(token) = forbidden_token(&req.statement, STATEMENT_FORBIDDEN) {
        return Err(ValidationReject::StatementRejected(format!(
            "statement contains forbidden token `{token}` — malformed LeanProof campaign"
        )));
    }
    if let Some((opt, line_no)) = forbidden_set_option_with_line(&req.statement) {
        return Err(ValidationReject::StatementRejected(format!(
            "statement contains disallowed option `{opt}` on line {line_no} — malformed LeanProof campaign"
        )));
    }
    if let Some((open_clause, line_no)) = forbidden_open_directive_with_line(&req.statement) {
        return Err(ValidationReject::StatementRejected(format!(
            "statement contains disallowed `{open_clause}` on line {line_no} — malformed LeanProof campaign"
        )));
    }
    if let Some((token, line_no)) = forbidden_token_with_line(&req.proof, proof_forbidden) {
        return Err(ValidationReject::Fail(format!(
            "proof contains forbidden token `{token}` on line {line_no} (policy rejects meta commands)"
        )));
    }
    if let Some((opt, line_no)) = forbidden_set_option_with_line(&req.proof) {
        return Err(ValidationReject::Fail(format!(
            "proof contains disallowed option `{opt}` on line {line_no}"
        )));
    }
    if !statement_allows_disproof(&req.statement)
        && matches!(
            resolve_guard_target(&req.proof, &req.statement_def, &req.entry_theorem),
            GuardTarget::Disproof { .. }
        )
    {
        return Err(ValidationReject::Fail(format!(
            "disproof submissions require `-- {BIDIRECTIONAL_POLARITY_MARKER}` in the campaign statement"
        )));
    }
    let proof_limits = match parse_proof_limits(&req.statement) {
        Ok(limits) => limits,
        Err(reason) => {
            return Err(ValidationReject::StatementRejected(format!(
                "{reason} — malformed LeanProof campaign"
            )));
        }
    };
    if !proof_limits.is_empty() {
        let metrics = compute_proof_metrics(&req.proof);
        if let Err(reason) = check_proof_limits(&proof_limits, &metrics) {
            return Err(ValidationReject::Fail(reason));
        }
    }

    let cleaned_full_stmt = strip_lean_comments(&req.statement);
    let cleaned_full_proof = strip_lean_comments(&req.proof);
    if let Some((bad_ns, line_no)) = reserved_namespace_violation(&cleaned_full_stmt) {
        return Err(ValidationReject::StatementRejected(format!(
            "statement contains reserved or invalid `namespace {bad_ns}` on line {line_no} — malformed LeanProof campaign"
        )));
    }
    if two_stage {
        if let Some((bad_ns, line_no)) = reserved_namespace_violation(&cleaned_full_proof) {
            return Err(ValidationReject::Fail(format!(
                "proof contains reserved or invalid `namespace {bad_ns}` on line {line_no}"
            )));
        }
    }
    if let Some((bad_decl, line_no)) = reserved_qualified_declaration_violation(&cleaned_full_stmt)
    {
        return Err(ValidationReject::StatementRejected(format!(
            "statement declares reserved symbol `{bad_decl}` on line {line_no} — malformed LeanProof campaign"
        )));
    }
    if let Some((bad_decl, line_no)) = reserved_qualified_declaration_violation(&cleaned_full_proof)
    {
        return Err(ValidationReject::Fail(format!(
            "proof declares reserved symbol `{bad_decl}` on line {line_no}"
        )));
    }
    if find_declaration_signature(&cleaned_full_proof, &req.statement_def).is_some()
        || find_declaration_signature(&cleaned_full_proof, GUARD_THEOREM).is_some()
    {
        return Err(ValidationReject::Fail(format!(
            "proof must not redeclare `{}` or `{GUARD_THEOREM}`",
            req.statement_def
        )));
    }

    if let Some(token) = forbidden_token(&pre_stmt_body, STATEMENT_FORBIDDEN) {
        return Err(ValidationReject::StatementRejected(format!(
            "statement contains forbidden token `{token}` — malformed LeanProof campaign"
        )));
    }
    let cleaned_stmt_body = strip_lean_comments(&pre_stmt_body);
    if find_declaration_signature(&cleaned_stmt_body, &req.statement_def).is_none() {
        return Err(ValidationReject::StatementRejected(format!(
            "statement does not define `{}` — malformed LeanProof campaign",
            req.statement_def
        )));
    }
    if let Some((token, line_no)) = forbidden_token_with_line(&pre_proof_body, proof_forbidden) {
        return Err(ValidationReject::Fail(format!(
            "proof contains forbidden token `{token}` on line {line_no} (policy rejects meta commands)"
        )));
    }

    Ok(ValidatedSources {
        statement_imports: pre_stmt_imports,
        statement_body: pre_stmt_body,
        proof_imports: pre_proof_imports,
        proof_body: pre_proof_body,
    })
}

/// Pure pre-spawn gate. Runs the token scans + `statement_def` presence check,
/// and (in Mathlib mode) hoists + allow-list-validates `import` lines. Returns
/// the composed Check.lean source, or short-circuits with a verdict. No I/O.
///
/// Severity split (unchanged from v1): a malformed STATEMENT is a campaign
/// error → `StatementRejected`; a bad PROOF is a normal failed attestation →
/// `Fail`. Imports follow the same split (statement import off the allow-list →
/// StatementRejected; proof import off the allow-list → Fail).
pub fn precheck(req: &CheckRequest) -> PreCheck {
    let validated = match validate_request_sources(req, false) {
        Ok(v) => v,
        Err(short_circuit) => return short_circuit.into(),
    };

    match req.mode {
        CheckMode::SelfContained => PreCheck::Proceed {
            source: compose_check_file(
                &validated.statement_body,
                &validated.proof_body,
                &req.statement_def,
                &req.entry_theorem,
            ),
        },
        CheckMode::Mathlib
        | CheckMode::Composable
        | CheckMode::LakeProject
        | CheckMode::ExportKernel => {
            let mut imports = validated.statement_imports;
            for module in validated.proof_imports {
                if !imports.contains(&module) {
                    imports.push(module);
                }
            }
            let mut source = String::new();
            for module in &imports {
                source.push_str("import ");
                source.push_str(module);
                source.push('\n');
            }
            source.push('\n');
            source.push_str(&compose_check_file(
                &validated.statement_body,
                &validated.proof_body,
                &req.statement_def,
                &req.entry_theorem,
            ));
            PreCheck::Proceed { source }
        }
    }
}

/// Two-stage pre-spawn gate producing isolated `TargetStatement.lean`,
/// `Submission.lean`, and `Check.lean` sources with NO `#print axioms` stdout
/// reliance.
pub fn precheck_two_stage(req: &CheckRequest) -> TwoStagePreCheck {
    let validated = match validate_request_sources(req, true) {
        Ok(v) => v,
        Err(short_circuit) => return short_circuit.into(),
    };

    let mut target_statement_source = String::new();
    if !validated.statement_imports.is_empty() {
        for module in &validated.statement_imports {
            target_statement_source.push_str("import ");
            target_statement_source.push_str(module);
            target_statement_source.push('\n');
        }
        target_statement_source.push('\n');
    }
    target_statement_source.push_str(&validated.statement_body);
    target_statement_source.push_str(&format!(
        "\n\ndef _root_.{TARGET_STATEMENT_PROP} : Prop := @_root_.{}\n",
        req.statement_def
    ));

    // Preserve whole-line `open [scoped] <Namespace>+` directives from the
    // statement at the top of `Submission.lean` so proofs that relied on the
    // campaign statement's open namespaces continue to elaborate across module
    // boundaries, while deduplicating identical opens in `proof_body`.
    let mut statement_open_lines = Vec::new();
    let mut statement_opens_set = std::collections::HashSet::new();
    for line in strip_lean_comments(&validated.statement_body).lines() {
        if is_allowed_open_directive_line(line) {
            let canonical = line.split_whitespace().collect::<Vec<_>>().join(" ");
            if statement_opens_set.insert(canonical.clone()) {
                statement_open_lines.push(canonical);
            }
        }
    }
    let deduped_proof = dedupe_proof_opens(&validated.proof_body, &statement_opens_set);
    if let Some(reason) = has_unclosed_delimiters(&deduped_proof) {
        return TwoStagePreCheck::Fail {
            detail: format!("proof has {reason}"),
        };
    }
    if let Some((token, line_no)) =
        forbidden_token_with_line(&deduped_proof, PROOF_FORBIDDEN_TWO_STAGE)
    {
        return TwoStagePreCheck::Fail {
            detail: format!(
                "proof contains forbidden token `{token}` on line {line_no} (policy rejects meta commands)"
            ),
        };
    }

    let mut submission_source = format!("import {TARGET_STATEMENT_MODULE}\n");
    for module in &validated.proof_imports {
        if !validated.statement_imports.contains(module) {
            submission_source.push_str("import ");
            submission_source.push_str(module);
            submission_source.push('\n');
        }
    }
    for open_line in &statement_open_lines {
        submission_source.push_str(open_line);
        submission_source.push('\n');
    }
    submission_source.push('\n');
    let header_lines = submission_source.bytes().filter(|&b| b == b'\n').count();
    let removed_import_lines = req
        .proof
        .lines()
        .count()
        .saturating_sub(validated.proof_body.lines().count());
    let submission_line_delta = i32::try_from(removed_import_lines)
        .unwrap_or(0)
        .saturating_sub(i32::try_from(header_lines).unwrap_or(0));
    submission_source.push_str(&deduped_proof);
    submission_source.push('\n');

    let (guard_type, resolved_entry, expected_disproof) =
        if statement_allows_disproof(&req.statement) {
            match resolve_guard_target(
                &validated.proof_body,
                &req.statement_def,
                &req.entry_theorem,
            ) {
                GuardTarget::Positive { entry } => {
                    (TARGET_STATEMENT_PROP.to_string(), entry, false)
                }
                GuardTarget::Disproof { entry } => {
                    (format!("Not {TARGET_STATEMENT_PROP}"), entry, true)
                }
            }
        } else {
            (
                TARGET_STATEMENT_PROP.to_string(),
                req.entry_theorem.to_string(),
                false,
            )
        };

    let check_source = format!(
        "import {TARGET_STATEMENT_MODULE}\n\
         import {SUBMISSION_MODULE}\n\n\
         theorem {GUARD_THEOREM} : {guard_type} := @_root_.{resolved_entry}\n"
    );

    TwoStagePreCheck::Proceed(TwoStagePlan {
        target_statement_source,
        submission_source,
        check_source,
        submission_line_delta,
        expected_disproof,
    })
}
/// Extract the full parent `statement_lean` preamble preceding `def statementProp`
/// (preserving all `import`, `open`, `namespace`, `def`, `structure`, `abbrev`,
/// `class`, and `instance` declarations — never just `import` lines).
pub fn extract_statement_preamble(statement_lean: &str) -> Result<String, String> {
    let cleaned = strip_lean_comments(statement_lean);
    let raw_lines: Vec<&str> = statement_lean.lines().collect();
    let cleaned_lines: Vec<&str> = cleaned.lines().collect();

    let mut cut_idx: Option<usize> = None;
    for (idx, line) in cleaned_lines.iter().enumerate() {
        let trimmed = line.trim_start();
        let after_kw = trimmed
            .strip_prefix("def ")
            .or_else(|| trimmed.strip_prefix("abbrev "))
            .or_else(|| trimmed.strip_prefix("noncomputable def "))
            .or_else(|| trimmed.strip_prefix("private def "));
        if let Some(rest) = after_kw {
            let ident: String = rest
                .trim_start()
                .chars()
                .take_while(|c| is_ident_continue_char(*c))
                .collect();
            if ident == "statementProp" {
                cut_idx = Some(idx);
                break;
            }
        }
    }

    let Some(idx) = cut_idx else {
        return Err("statement_lean does not define `statementProp`".to_string());
    };
    let preamble = raw_lines[..idx].join("\n");
    Ok(preamble.trim_end().to_string())
}
/// Resolve `(CheckMode, import_allowlist)` for a numeric `lean_policy` version (`1..=8`).
pub fn policy_mode_and_imports(lean_policy: u32) -> Result<(CheckMode, Vec<String>), String> {
    match lean_policy {
        1 => Ok((CheckMode::SelfContained, Vec::new())),
        2 | 3 => Ok((CheckMode::Mathlib, vec!["Mathlib".to_string()])),
        4 => Ok((
            CheckMode::Composable,
            vec![
                "Mathlib".to_string(),
                "Zeta23".to_string(),
                "SwarmProofs".to_string(),
            ],
        )),
        5 => Ok((
            CheckMode::ExportKernel,
            vec![
                "Mathlib".to_string(),
                "Zeta23".to_string(),
                "SwarmProofs".to_string(),
            ],
        )),
        6 => Ok((CheckMode::ExportKernel, vec!["Mathlib".to_string()])),
        7 => Ok((
            CheckMode::ExportKernel,
            vec!["Aeneas".to_string(), "Mathlib".to_string()],
        )),
        8 => Ok((
            CheckMode::ExportKernel,
            vec![
                "Verity".to_string(),
                "Compiler.CompilationModel".to_string(),
                "Compiler.SolidityImport.EntryPointInvariants".to_string(),
                "Compiler.SolidityImport.Transactions".to_string(),
                "Compiler.SolidityImport.Access".to_string(),
                "Compiler.SolidityImport.Coverage".to_string(),
                "Compiler.SolidityImport.Report".to_string(),
                "Mathlib".to_string(),
            ],
        )),
        other => Err(format!("unknown lean_policy version {other}")),
    }
}

/// Validate a campaign `statement_lean` source against `lean_policy` (`1..=8`).
/// Runs synchronously during `create_campaign` before any funds are locked on-chain.
pub fn check_statement_source(statement: &str, lean_policy: u32) -> Result<(), String> {
    let (mode, import_allowlist) = policy_mode_and_imports(lean_policy)?;
    if statement.trim().is_empty() {
        return Err("statement_lean must not be empty".to_string());
    }
    if let Some(reason) = has_unclosed_delimiters(statement) {
        return Err(format!(
            "statement has {reason} — malformed LeanProof campaign"
        ));
    }
    if lean_policy == 1 && forbidden_token(statement, &["import"]).is_some() {
        return Err(
            "Self-contained policy (lean_policy=1) does not allow imports; use lean_policy=2 for Mathlib statements"
                .to_string(),
        );
    }
    let req = CheckRequest {
        statement: statement.to_string(),
        proof: "theorem proof : statementProp := True.intro".to_string(),
        statement_def: "statementProp".to_string(),
        entry_theorem: "proof".to_string(),
        axiom_allowlist: vec![
            "propext".to_string(),
            "Classical.choice".to_string(),
            "Quot.sound".to_string(),
        ],
        max_build_secs: 120,
        max_build_mem_mb: 4096,
        mode,
        import_allowlist,
    };
    match precheck_two_stage(&req) {
        TwoStagePreCheck::Proceed(_) => Ok(()),
        TwoStagePreCheck::StatementRejected { detail } | TwoStagePreCheck::Fail { detail } => {
            Err(detail)
        }
    }
}

/// Validate a solver `proof_src` against `statement` and `lean_policy` (`1..=8`).
/// Pure, deterministic, zero-process check used by `preflight` and `submit`.
pub fn check_proof_source(
    statement: &str,
    lean_policy: u32,
    proof_src: &str,
) -> Result<(), String> {
    let (mode, import_allowlist) = policy_mode_and_imports(lean_policy)?;
    let req = CheckRequest {
        statement: statement.to_string(),
        proof: proof_src.to_string(),
        statement_def: "statementProp".to_string(),
        entry_theorem: "proof".to_string(),
        axiom_allowlist: vec![
            "propext".to_string(),
            "Classical.choice".to_string(),
            "Quot.sound".to_string(),
        ],
        max_build_secs: 120,
        max_build_mem_mb: 4096,
        mode,
        import_allowlist,
    };
    match precheck_two_stage(&req) {
        TwoStagePreCheck::Proceed(_) => {}
        TwoStagePreCheck::Fail { detail } | TwoStagePreCheck::StatementRejected { detail } => {
            return Err(detail);
        }
    }
    if !has_entry_declaration(proof_src, "proof") {
        let hint = match first_declaration_name(proof_src) {
            Some(found) => format!(" (found `{found}` — rename it to `proof` or `disproof`)"),
            None => String::new(),
        };
        return Err(format!(
            "proof must declare `theorem proof : statementProp` or `theorem disproof : ¬ statementProp`{hint}"
        ));
    }
    Ok(())
}

/// Validate a campaign statement standalone (without a proof body) and produce
/// the server-trusted `TargetStatement.lean` source + metadata for multi-file
/// Lake project builds and Policy v5/v6 export-only kernel checks.
pub fn validate_and_compose_target_statement(
    statement: &str,
    statement_def: &str,
    mode: CheckMode,
    import_allowlist: &[String],
) -> Result<TargetStatementPlan, String> {
    if !is_valid_lean_decl_ident(statement_def) {
        return Err(format!(
            "statement_def `{}` is not a valid Lean identifier — malformed LeanProof campaign",
            truncate_for_detail(statement_def)
        ));
    }
    if statement.trim().is_empty() {
        return Err("statement is empty — malformed LeanProof campaign".to_string());
    }
    if let Some(reason) = has_unclosed_delimiters(statement) {
        return Err(format!(
            "statement has {reason} — malformed LeanProof campaign"
        ));
    }
    if let Some(token) = forbidden_token(statement, STATEMENT_FORBIDDEN) {
        return Err(format!(
            "statement contains forbidden token `{token}` — malformed LeanProof campaign"
        ));
    }
    if let Some((opt, line_no)) = forbidden_set_option_with_line(statement) {
        return Err(format!(
            "statement contains disallowed option `{opt}` on line {line_no} — malformed LeanProof campaign"
        ));
    }
    if let Some((open_clause, line_no)) = forbidden_open_directive_with_line(statement) {
        return Err(format!(
            "statement contains disallowed `{open_clause}` on line {line_no} — malformed LeanProof campaign"
        ));
    }
    let proof_limits = parse_proof_limits(statement)
        .map_err(|reason| format!("{reason} — malformed LeanProof campaign"))?;

    let cleaned_full = strip_lean_comments(statement);
    if let Some((bad_ns, line_no)) = reserved_namespace_violation(&cleaned_full) {
        return Err(format!(
            "statement contains reserved or invalid `namespace {bad_ns}` on line {line_no} — malformed LeanProof campaign"
        ));
    }
    if let Some((bad_decl, line_no)) = reserved_qualified_declaration_violation(&cleaned_full) {
        return Err(format!(
            "statement declares reserved symbol `{bad_decl}` on line {line_no} — malformed LeanProof campaign"
        ));
    }

    let (statement_imports, statement_body) = match mode {
        CheckMode::SelfContained => {
            if forbidden_token(statement, &["import"]).is_some() {
                return Err(
                    "statement contains `import` in self-contained mode — malformed LeanProof campaign"
                        .to_string(),
                );
            }
            if find_declaration_signature(&cleaned_full, statement_def).is_none() {
                return Err(format!(
                    "statement does not define `{statement_def}` — malformed LeanProof campaign"
                ));
            }
            (Vec::new(), statement.to_string())
        }
        CheckMode::Mathlib
        | CheckMode::Composable
        | CheckMode::LakeProject
        | CheckMode::ExportKernel => {
            let (imports, body) = extract_imports(statement);
            for module in &imports {
                if !import_allowed(module, import_allowlist) {
                    return Err(format!(
                        "statement imports `{module}`, not in the policy import allow-list — malformed LeanProof campaign"
                    ));
                }
            }
            if forbidden_token(&body, &["import"]).is_some() {
                return Err(
                    "statement contains non-header `import` — malformed LeanProof campaign"
                        .to_string(),
                );
            }
            if let Some(token) = forbidden_token(&body, STATEMENT_FORBIDDEN) {
                return Err(format!(
                    "statement contains forbidden token `{token}` — malformed LeanProof campaign"
                ));
            }
            let cleaned_body = strip_lean_comments(&body);
            if find_declaration_signature(&cleaned_body, statement_def).is_none() {
                return Err(format!(
                    "statement does not define `{statement_def}` — malformed LeanProof campaign"
                ));
            }
            (imports, body)
        }
    };

    let mut target_statement_source = String::new();
    if !statement_imports.is_empty() {
        for module in &statement_imports {
            target_statement_source.push_str("import ");
            target_statement_source.push_str(module);
            target_statement_source.push('\n');
        }
        target_statement_source.push('\n');
    }
    target_statement_source.push_str(&statement_body);
    target_statement_source.push_str(&format!(
        "\n\ndef _root_.{TARGET_STATEMENT_PROP} : Prop := @_root_.{statement_def}\n"
    ));

    let mut statement_open_lines = Vec::new();
    let mut seen_opens = std::collections::HashSet::new();
    for line in strip_lean_comments(&statement_body).lines() {
        if is_allowed_open_directive_line(line) {
            let canonical = line.split_whitespace().collect::<Vec<_>>().join(" ");
            if seen_opens.insert(canonical.clone()) {
                statement_open_lines.push(canonical);
            }
        }
    }

    Ok(TargetStatementPlan {
        target_statement_source,
        statement_imports,
        statement_open_lines,
        allows_disproof: statement_allows_disproof(statement),
        proof_limits,
    })
}

/// Static safety precheck for an individual `.lean` file unpacked from a
/// solver's multi-file Lake project archive (`.tar.zst`).
pub fn validate_lake_project_lean_file(
    rel_path: &str,
    source: &str,
    import_allowlist: &[String],
    local_module_roots: &[String],
    statement_def: &str,
) -> Result<(), String> {
    if let Some(reason) = has_unclosed_delimiters(source) {
        return Err(format!("{rel_path}: proof file has {reason}"));
    }
    if let Some((token, line_no)) = forbidden_token_with_line(source, PROOF_FORBIDDEN_TWO_STAGE) {
        return Err(format!(
            "{rel_path}: proof contains forbidden token `{token}` on line {line_no} (policy rejects meta commands)"
        ));
    }
    if let Some((opt, line_no)) = forbidden_set_option_with_line(source) {
        return Err(format!(
            "{rel_path}: proof contains disallowed option `{opt}` on line {line_no}"
        ));
    }
    let cleaned = strip_lean_comments(source);
    if let Some((bad_ns, line_no)) = reserved_namespace_violation(&cleaned) {
        return Err(format!(
            "{rel_path}: proof contains reserved or invalid `namespace {bad_ns}` on line {line_no}"
        ));
    }
    if let Some((bad_decl, line_no)) = reserved_qualified_declaration_violation(&cleaned) {
        return Err(format!(
            "{rel_path}: proof declares reserved symbol `{bad_decl}` on line {line_no}"
        ));
    }
    if find_declaration_signature(&cleaned, statement_def).is_some()
        || find_declaration_signature(&cleaned, GUARD_THEOREM).is_some()
    {
        return Err(format!(
            "{rel_path}: proof must not redeclare `{statement_def}` or `{GUARD_THEOREM}`"
        ));
    }

    let (imports, body) = extract_imports(source);
    for module in &imports {
        let is_target = module == TARGET_STATEMENT_MODULE;
        let is_local = local_module_roots
            .iter()
            .any(|root| module_matches_root(module, root));
        if !is_target && !is_local && !import_allowed(module, import_allowlist) {
            return Err(format!(
                "{rel_path}: imports `{module}`, not in the policy import allow-list or local project modules"
            ));
        }
    }
    if forbidden_token(&body, &["import"]).is_some() {
        return Err(format!("{rel_path}: contains non-header `import`"));
    }
    if let Some((token, line_no)) = forbidden_token_with_line(&body, PROOF_FORBIDDEN_TWO_STAGE) {
        return Err(format!(
            "{rel_path}: proof contains forbidden token `{token}` on line {line_no} (policy rejects meta commands)"
        ));
    }
    Ok(())
}
/// Whether a proof submission establishes `statement_def` (`Positive`) or its
/// formal negation `¬ statement_def` (`Disproof`).
///
/// Resolved deterministically before invoking Lean so the kernel always checks
/// a single concrete target (`_root_.{statement_def}` OR `¬ _root_.{statement_def}`),
/// never a disjunction `P ∨ ¬ P` that could be discharged trivially via `Classical.em`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardTarget {
    Positive { entry: String },
    Disproof { entry: String },
}

fn strip_outer_parens(mut s: &str) -> &str {
    loop {
        let trimmed = s.trim();
        if trimmed.starts_with('(') && trimmed.ends_with(')') {
            let inner = &trimmed[1..trimmed.len() - 1];
            let mut depth = 0i32;
            let mut balanced = true;
            for ch in inner.chars() {
                if ch == '(' {
                    depth += 1;
                } else if ch == ')' {
                    depth -= 1;
                    if depth < 0 {
                        balanced = false;
                        break;
                    }
                }
            }
            if balanced && depth == 0 {
                s = inner;
                continue;
            }
        }
        return trimmed;
    }
}

fn find_declaration_signature<'a>(cleaned_source: &'a str, decl_name: &str) -> Option<&'a str> {
    const KEYWORDS: &[&str] = &["theorem", "lemma", "def", "abbrev"];
    let mut rest = cleaned_source;
    while !rest.is_empty() {
        let next_pos = KEYWORDS
            .iter()
            .filter_map(|kw| {
                let mut search = rest;
                let mut offset = 0usize;
                while let Some(p) = search.find(kw) {
                    let abs = offset + p;
                    let before_ok = rest[..abs]
                        .chars()
                        .next_back()
                        .is_none_or(|c| !c.is_alphanumeric() && c != '_');
                    let after_kw = &rest[abs + kw.len()..];
                    let after_ok = after_kw.chars().next().is_some_and(char::is_whitespace);
                    if before_ok && after_ok {
                        return Some((abs, kw.len()));
                    }
                    let step = p + kw.len();
                    offset += step;
                    search = &search[step..];
                }
                None
            })
            .min_by_key(|(pos, _)| *pos);

        let Some((pos, kw_len)) = next_pos else {
            break;
        };
        let after_kw = rest[pos + kw_len..].trim_start();
        let after_kw = after_kw.strip_prefix("_root_.").unwrap_or(after_kw);
        if let Some(after_name) = after_kw.strip_prefix(decl_name) {
            let boundary_ok = after_name
                .chars()
                .next()
                .is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '\'');
            if boundary_ok {
                if let Some(colon_idx) = after_name.find(':') {
                    let after_colon = &after_name[colon_idx + 1..];
                    if !after_colon.starts_with('=') {
                        let sig_end = after_colon
                            .find(":=")
                            .or_else(|| after_colon.find(" where "))
                            .or_else(|| after_colon.find("\n|"))
                            .unwrap_or(after_colon.len());
                        return Some(after_colon[..sig_end].trim());
                    }
                }
                return Some("");
            }
        }
        rest = &rest[pos + kw_len..];
    }
    None
}

fn is_negated_statement_sig(sig: &str, statement_def: &str) -> bool {
    let s = strip_outer_parens(sig);
    if !s.contains(statement_def) {
        return false;
    }
    if s.starts_with('¬') {
        return true;
    }
    if let Some(after_not) = s.strip_prefix("Not") {
        if after_not
            .chars()
            .next()
            .is_some_and(|c| c.is_whitespace() || c == '(')
        {
            return true;
        }
    }
    let normalized = s.trim_end();
    if let Some(prefix) = normalized.strip_suffix("False").map(str::trim_end) {
        if prefix.ends_with('→') || prefix.ends_with("->") {
            return true;
        }
    }
    false
}

/// Returns `true` if `proof` (after stripping Lean comments) declares
/// `theorem/lemma/def {entry_theorem}` or (when `entry_theorem == "proof"`)
/// `theorem/lemma/def disproof`. Used by synchronous API prechecks to catch
/// wrong theorem names (e.g. `theorem submitted`) before an on-chain submit.
pub fn has_entry_declaration(proof: &str, entry_theorem: &str) -> bool {
    let cleaned = strip_lean_comments(proof);
    find_declaration_signature(&cleaned, entry_theorem).is_some()
        || (entry_theorem == "proof" && find_declaration_signature(&cleaned, "disproof").is_some())
}

/// Extract the first `theorem/lemma/def <name>` identifier declared in `proof`
/// (after stripping Lean comments), used for actionable wrong-theorem-name diagnostics.
pub fn first_declaration_name(proof: &str) -> Option<String> {
    let cleaned = strip_lean_comments(proof);
    for line in cleaned.lines() {
        let trimmed = line.trim_start();
        for kw in ["theorem", "lemma", "def", "abbrev"] {
            if let Some(rest) = trimmed.strip_prefix(kw) {
                if rest.starts_with(char::is_whitespace) {
                    let ident: String = rest
                        .trim_start()
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '\'')
                        .collect();
                    if !ident.is_empty() {
                        return Some(ident);
                    }
                }
            }
        }
    }
    None
}

/// Inspect `proof` (after stripping Lean comments) to determine whether the
/// solver is proving `statement_def` (`GuardTarget::Positive`) or refuting it
/// (`GuardTarget::Disproof`).
///
/// A submission is treated as a disproof when:
/// 1. `entry_theorem == "proof"` and the proof declares `theorem/lemma/def disproof`, OR
/// 2. `entry_theorem` is declared with a negated signature (`: ¬ statementProp`,
///    `: Not statementProp`, or `: statementProp → False`).
pub fn resolve_guard_target(proof: &str, statement_def: &str, entry_theorem: &str) -> GuardTarget {
    let cleaned = strip_lean_comments(proof);
    if entry_theorem == "proof" && find_declaration_signature(&cleaned, "disproof").is_some() {
        return GuardTarget::Disproof {
            entry: "disproof".to_string(),
        };
    }
    if let Some(sig) = find_declaration_signature(&cleaned, entry_theorem) {
        if is_negated_statement_sig(sig, statement_def) {
            return GuardTarget::Disproof {
                entry: entry_theorem.to_string(),
            };
        }
    }
    GuardTarget::Positive {
        entry: entry_theorem.to_string(),
    }
}

fn line_contains_lexer_delimiter(line: &str) -> bool {
    line.contains('"')
        || line.contains('\'')
        || line.contains("/-")
        || line.contains("-/")
        || line.contains("--")
        || line.contains('«')
        || line.contains('»')
        || line.contains("r#")
}

fn dedupe_proof_opens(proof: &str, statement_opens: &std::collections::HashSet<String>) -> String {
    if statement_opens.is_empty() {
        return proof.to_string();
    }
    // S05-P0-01: Scan the entire proof with the full-file stateful comment/string
    // scanner so a line inside a multi-line string literal or ending with `-- "`
    // / `/-` can NEVER be misclassified as a standalone `open` directive and
    // deleted to invert string or comment polarity.
    let Some(cleaned_full) = scan_lean_comments_closed(proof) else {
        return proof.to_string();
    };
    let raw_lines: Vec<&str> = proof.split('\n').collect();
    let cleaned_lines: Vec<&str> = cleaned_full.split('\n').collect();
    if raw_lines.len() != cleaned_lines.len() {
        return proof.to_string();
    }
    raw_lines
        .into_iter()
        .zip(cleaned_lines)
        .map(|(raw_line, cleaned_line)| {
            if !line_contains_lexer_delimiter(raw_line)
                && raw_line == cleaned_line
                && is_allowed_open_directive_line(cleaned_line)
            {
                let canonical = cleaned_line
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if statement_opens.contains(&canonical) {
                    return "";
                }
            }
            raw_line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Concatenate statement + proof + the type-forcing guard + the axiom probe.
/// Uses `_root_.{statement_def}` (or `¬ _root_.{statement_def}` for a disproof)
/// and `@_root_.{entry_theorem}` so the guard theorem always resolves top-level
/// declarations and rejects any implicit or typeclass parameters smuggled onto
/// `entry_theorem`.
pub fn compose_check_file(
    statement: &str,
    proof: &str,
    statement_def: &str,
    entry_theorem: &str,
) -> String {
    let (guard_type, resolved_entry) = if statement_allows_disproof(statement) {
        match resolve_guard_target(proof, statement_def, entry_theorem) {
            GuardTarget::Positive { entry } => (format!("_root_.{statement_def}"), entry),
            GuardTarget::Disproof { entry } => (format!("¬ _root_.{statement_def}"), entry),
        }
    } else {
        (format!("_root_.{statement_def}"), entry_theorem.to_string())
    };
    let statement_opens: std::collections::HashSet<String> = strip_lean_comments(statement)
        .lines()
        .filter(|l| is_allowed_open_directive_line(l))
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    let deduped_proof = dedupe_proof_opens(proof, &statement_opens);
    format!(
        "{statement}\n\n{deduped_proof}\n\n\
         theorem {GUARD_THEOREM} : {guard_type} := @_root_.{resolved_entry}\n\
         #print axioms {GUARD_THEOREM}\n"
    )
}

/// Produce the trusted server-side `Challenge.lean` module (`:= sorry`) used by
/// `con-leche --compare` and `con-ron --compare` in Policy v5/v6 export-only kernel
/// verification. `TargetStatement.lean` binds `_root_.SwarmVerifyTarget.statementProp`
/// to `_root_.{statement_def}`, so `Challenge.lean` imports `TargetStatement` and
/// states `swarm_verify_guard` with exact positive or negated polarity.
pub fn compose_challenge_file(
    statement: &str,
    statement_def: &str,
    expected_disproof: bool,
) -> String {
    let _ = (statement, statement_def);
    let guard_type = if expected_disproof {
        format!("¬ {TARGET_STATEMENT_PROP}")
    } else {
        TARGET_STATEMENT_PROP.to_string()
    };
    format!(
        "import {TARGET_STATEMENT_MODULE}\n\n\
         theorem {GUARD_THEOREM} : {guard_type} := sorry\n"
    )
}
