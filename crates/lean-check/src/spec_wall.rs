//! SpecGuard static specification wall, `comparator.json` validator, and
//! deterministic spec-mutation test generator.
//!
//! All source scanning delegates comment/string masking to [`crate::lexer`]
//! so prose inside `-- ...` line comments, nested `/- ... -/` block/doc
//! comments, and string literals never causes false positives or unsafe edits.

use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::lexer::{
    extract_imports, forbidden_token_with_line, has_unclosed_delimiters, is_lean_ident_continue,
    mask_comments_and_strings_preserving_offsets, strip_lean_comments, FORBIDDEN_HOST_IO_TOKENS,
    FORBIDDEN_META_ESCAPE_TOKENS,
};
use crate::types::ALWAYS_FORBIDDEN_AXIOMS;

/// Maximum byte size accepted for `comparator.json` (256 KiB).
pub const MAX_COMPARATOR_JSON_BYTES: usize = 256 * 1024;
/// Maximum number of entries in `theorem_names`, `definition_names`, or `permitted_axioms`.
pub const MAX_COMPARATOR_ENTRIES: usize = 1_024;
/// Maximum byte length of a single identifier entry in `comparator.json`.
const MAX_COMPARATOR_IDENT_BYTES: usize = 512;
/// Maximum source size accepted by [`audit_spec_wall`] and [`generate_spec_mutations`] (2 MiB).
pub const MAX_SPEC_SOURCE_BYTES: usize = 2 * 1024 * 1024;
/// Maximum number of mutants emitted by [`generate_spec_mutations`].
pub const MAX_SPEC_MUTANTS: usize = 16;
/// Maximum mutants emitted per mutation class so no single class starves others.
const MAX_MUTANTS_PER_CLASS: usize = 2;
/// Maximum findings retained in [`SpecWallReport`].
const MAX_SPEC_FINDINGS: usize = 128;
/// Maximum tautological helper predicates tracked in a witness file.
const MAX_TAUT_PREDS: usize = 256;
/// Maximum top-level arguments scanned after a `ContDiff*` head token.
const MAX_CONTDIFF_SCAN_ARGS: usize = 16;
/// Maximum paren/ascription unwrapping iterations for `ContDiff*` order args.
const MAX_ANALYTIC_UNWRAP_STEPS: usize = 32;
/// Maximum iterative evaluation steps for tautological predicate detection.
const MAX_PROP_EVAL_STEPS: usize = 64;
/// Maximum concurrent DNF clauses tracked while checking tautological predicates.
const MAX_PROP_CLAUSES: usize = 16;
/// Maximum top-level declared identifiers extracted from statement source.
const MAX_STMT_IDENTS: usize = 256;
/// Maximum tokens scanned inside a single witness declaration.
const MAX_DECL_SCAN_TOKENS: usize = 8_192;
/// Standard Lean 4 axioms allowed in `comparator.json` `permitted_axioms`.
pub const STANDARD_PERMITTED_AXIOMS: &[&str] = &["propext", "Classical.choice", "Quot.sound"];

/// Severity level for a SpecGuard finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
}

/// Individual finding reported by [`audit_spec_wall`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecFinding {
    pub severity: Severity,
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
}

/// Structured audit report produced by [`audit_spec_wall`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecWallReport {
    pub passed: bool,
    pub error_count: usize,
    pub warning_count: usize,
    pub has_check4_probe: bool,
    pub has_boundary_cert: bool,
    pub findings: Vec<SpecFinding>,
}

/// Validated `comparator.json` summary returned by [`validate_comparator_json`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComparatorAudit {
    pub theorem_names: Vec<String>,
    pub definition_names: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permitted_axioms: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub challenge_module: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solution_module: Option<String>,
}

/// Typed validation errors for `comparator.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "error", content = "detail", rename_all = "snake_case")]
pub enum SpecWallError {
    InputTooLarge {
        bytes: usize,
        max_bytes: usize,
    },
    InvalidJson(String),
    EmptyTheoremNames,
    TooManyEntries {
        field: String,
        count: usize,
        max: usize,
    },
    InvalidEntry {
        field: String,
        detail: String,
    },
    NonEmptyDefinitionNames {
        names: Vec<String>,
    },
    ForbiddenAxiom {
        axiom: String,
    },
    UnpermittedAxiom {
        axiom: String,
    },
}

impl fmt::Display for SpecWallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputTooLarge { bytes, max_bytes } => {
                write!(f, "comparator.json exceeds {max_bytes} byte cap ({bytes} bytes)")
            }
            Self::InvalidJson(msg) => write!(f, "invalid comparator.json: {msg}"),
            Self::EmptyTheoremNames => {
                write!(f, "comparator.json `theorem_names` must not be empty")
            }
            Self::TooManyEntries { field, count, max } => {
                write!(f, "comparator.json `{field}` exceeds {max} entries ({count})")
            }
            Self::InvalidEntry { field, detail } => {
                write!(f, "invalid comparator.json `{field}`: {detail}")
            }
            Self::NonEmptyDefinitionNames { names } => write!(
                f,
                "comparator.json `definition_names` must be empty to block vacuous-definition swaps (found: {})",
                names.join(", ")
            ),
            Self::ForbiddenAxiom { axiom } => {
                write!(f, "comparator.json permits forbidden axiom `{axiom}`")
            }
            Self::UnpermittedAxiom { axiom } => write!(
                f,
                "comparator.json axiom `{axiom}` is outside standard Lean axioms [propext, Classical.choice, Quot.sound]"
            ),
        }
    }
}

impl std::error::Error for SpecWallError {}

/// Single deterministic spec mutant returned by [`generate_spec_mutations`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecMutant {
    pub id: String,
    pub mutation_kind: String,
    pub description: String,
    pub mutated_source: String,
}

#[derive(Debug, Deserialize)]
struct RawComparatorConfig {
    #[serde(default)]
    challenge_module: Option<String>,
    #[serde(default)]
    solution_module: Option<String>,
    theorem_names: Vec<String>,
    #[serde(default)]
    definition_names: Vec<String>,
    #[serde(default)]
    permitted_axioms: Option<Vec<String>>,
}

fn validate_comparator_ident_list(field: &str, items: &[String]) -> Result<(), SpecWallError> {
    if items.len() > MAX_COMPARATOR_ENTRIES {
        return Err(SpecWallError::TooManyEntries {
            field: field.to_string(),
            count: items.len(),
            max: MAX_COMPARATOR_ENTRIES,
        });
    }
    for item in items {
        if item.is_empty()
            || item.len() > MAX_COMPARATOR_IDENT_BYTES
            || item.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(SpecWallError::InvalidEntry {
                field: field.to_string(),
                detail: format!("malformed identifier `{item}`"),
            });
        }
    }
    Ok(())
}

fn check_comparator_critical_aux_fields(
    obj: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), SpecWallError> {
    if let Some(arr) = obj
        .get("definition_names")
        .and_then(serde_json::Value::as_array)
    {
        if !arr.is_empty()
            && arr
                .iter()
                .take(MAX_COMPARATOR_ENTRIES.saturating_add(1))
                .all(serde_json::Value::is_string)
        {
            let names = arr
                .iter()
                .take(MAX_COMPARATOR_ENTRIES)
                .filter_map(serde_json::Value::as_str)
                .map(String::from)
                .collect();
            return Err(SpecWallError::NonEmptyDefinitionNames { names });
        }
    }
    if let Some(def_val) = obj.get("definitionNames") {
        if let Some(arr) = def_val.as_array() {
            if !arr.is_empty() {
                let names = arr
                    .iter()
                    .take(MAX_COMPARATOR_ENTRIES)
                    .filter_map(serde_json::Value::as_str)
                    .map(String::from)
                    .collect();
                return Err(SpecWallError::NonEmptyDefinitionNames { names });
            }
        }
        return Err(SpecWallError::InvalidEntry {
            field: "definitionNames".to_string(),
            detail: "camelCase `definitionNames` is disallowed; use canonical `definition_names`"
                .to_string(),
        });
    }
    for key in [
        "permittedAxioms",
        "theoremNames",
        "allowSorry",
        "enableSorry",
    ] {
        if obj.contains_key(key) {
            return Err(SpecWallError::InvalidEntry {
                field: key.to_string(),
                detail: format!("camelCase bypass key `{key}` is disallowed in comparator.json"),
            });
        }
    }
    for key in ["allow_sorry", "enable_sorry", "sorry"] {
        if obj
            .get(key)
            .is_some_and(|v| v != &serde_json::Value::Bool(false))
        {
            return Err(SpecWallError::InvalidEntry {
                field: key.to_string(),
                detail: "sorry escape hatch must not be enabled".to_string(),
            });
        }
    }
    Ok(())
}

fn check_comparator_nanoda_fields(
    obj: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), SpecWallError> {
    for key in ["enable_nanoda", "enableNanoda"] {
        if obj
            .get(key)
            .is_some_and(|v| v != &serde_json::Value::Bool(true))
        {
            return Err(SpecWallError::InvalidEntry {
                field: key.to_string(),
                detail: "independent nanoda kernel check must not be disabled".to_string(),
            });
        }
    }
    Ok(())
}

fn validate_permitted_axioms(axioms: &[String]) -> Result<(), SpecWallError> {
    validate_comparator_ident_list("permitted_axioms", axioms)?;
    for ax in axioms {
        if ALWAYS_FORBIDDEN_AXIOMS.contains(&ax.as_str())
            || matches!(ax.as_str(), "ofReduceBool" | "trustCompiler")
        {
            return Err(SpecWallError::ForbiddenAxiom { axiom: ax.clone() });
        }
        if !STANDARD_PERMITTED_AXIOMS.contains(&ax.as_str()) {
            return Err(SpecWallError::UnpermittedAxiom { axiom: ax.clone() });
        }
    }
    Ok(())
}

/// Validate a Palomar / `lake comparator` `comparator.json` payload.
///
/// Enforces a strict `<= 256 KiB` byte cap, non-empty `theorem_names`,
/// strictly empty `definition_names` (preventing vacuous-definition swaps),
/// fail-closed presence of `permitted_axioms` as a strict subset of
/// `["propext", "Classical.choice", "Quot.sound"]`, and blocks `enable_nanoda: false`
/// and sorry/camelCase bypass fields. Critical soundness checks always run before
/// `enable_nanoda` so critical violations are never masked.
pub fn validate_comparator_json(raw: &str) -> Result<ComparatorAudit, SpecWallError> {
    if raw.len() > MAX_COMPARATOR_JSON_BYTES {
        return Err(SpecWallError::InputTooLarge {
            bytes: raw.len(),
            max_bytes: MAX_COMPARATOR_JSON_BYTES,
        });
    }
    if raw.trim().is_empty() {
        return Err(SpecWallError::InvalidJson("input is empty".to_string()));
    }
    let val: serde_json::Value = serde_json::from_str::<crate::kernel::StrictJsonValue>(raw)
        .map_err(|e| SpecWallError::InvalidJson(e.to_string()))?
        .0;
    let Some(obj) = val.as_object() else {
        return Err(SpecWallError::InvalidJson(
            "expected top-level JSON object".to_string(),
        ));
    };
    let nanoda_check = check_comparator_nanoda_fields(obj);
    check_comparator_critical_aux_fields(obj)?;
    let cfg: RawComparatorConfig =
        serde_json::from_value(val).map_err(|e| SpecWallError::InvalidJson(e.to_string()))?;

    if !cfg.definition_names.is_empty() {
        return Err(SpecWallError::NonEmptyDefinitionNames {
            names: cfg.definition_names,
        });
    }
    if cfg.theorem_names.is_empty() {
        return Err(SpecWallError::EmptyTheoremNames);
    }
    validate_comparator_ident_list("theorem_names", &cfg.theorem_names)?;
    let Some(ref axioms) = cfg.permitted_axioms else {
        return Err(SpecWallError::InvalidEntry {
            field: "permitted_axioms".to_string(),
            detail:
                "must be explicitly present as an array subset of [propext, Classical.choice, Quot.sound]"
                    .to_string(),
        });
    };
    validate_permitted_axioms(axioms)?;
    nanoda_check?;

    Ok(ComparatorAudit {
        theorem_names: cfg.theorem_names,
        definition_names: cfg.definition_names,
        permitted_axioms: cfg.permitted_axioms,
        challenge_module: cfg.challenge_module,
        solution_module: cfg.solution_module,
    })
}

fn push_comparator_finding(findings: &mut Vec<SpecFinding>, code: &str, message: String) {
    push_finding(
        findings,
        SpecFinding {
            severity: Severity::Error,
            code: code.to_string(),
            message,
            line: None,
        },
    );
}

fn check_json_string_array<'a>(
    val: &'a serde_json::Value,
    field: &str,
    findings: &mut Vec<SpecFinding>,
) -> Option<&'a [serde_json::Value]> {
    let Some(arr) = val.as_array() else {
        push_comparator_finding(
            findings,
            "comparator_invalid_json",
            format!("comparator.json `{field}` must be a JSON array"),
        );
        return None;
    };
    if arr
        .iter()
        .take(MAX_COMPARATOR_ENTRIES.saturating_add(1))
        .any(|v| !v.is_string())
    {
        push_comparator_finding(
            findings,
            "comparator_invalid_json",
            format!("comparator.json `{field}` entries must be strings"),
        );
        return None;
    }
    Some(arr.as_slice())
}

fn audit_comparator_definition_names_findings(
    obj: &serde_json::Map<String, serde_json::Value>,
    findings: &mut Vec<SpecFinding>,
) {
    if let Some(def_val) = obj.get("definition_names") {
        if let Some(arr) = check_json_string_array(def_val, "definition_names", findings) {
            if !arr.is_empty() {
                let names: Vec<String> = arr
                    .iter()
                    .take(MAX_COMPARATOR_ENTRIES)
                    .filter_map(serde_json::Value::as_str)
                    .map(String::from)
                    .collect();
                push_comparator_finding(
                    findings,
                    "comparator_non_empty_definition_names",
                    SpecWallError::NonEmptyDefinitionNames { names }.to_string(),
                );
            }
        }
    }
    if let Some(def_val) = obj.get("definitionNames") {
        if let Some(arr) = def_val.as_array() {
            if !arr.is_empty() {
                let names: Vec<String> = arr
                    .iter()
                    .take(MAX_COMPARATOR_ENTRIES)
                    .filter_map(serde_json::Value::as_str)
                    .map(String::from)
                    .collect();
                push_comparator_finding(
                    findings,
                    "comparator_non_empty_definition_names",
                    SpecWallError::NonEmptyDefinitionNames { names }.to_string(),
                );
            }
        }
        push_comparator_finding(
            findings,
            "comparator_camelcase_bypass",
            "camelCase `definitionNames` is disallowed; use canonical `definition_names`"
                .to_string(),
        );
    }
}

fn audit_comparator_aux_findings(
    obj: &serde_json::Map<String, serde_json::Value>,
    findings: &mut Vec<SpecFinding>,
) {
    audit_comparator_definition_names_findings(obj, findings);
    for key in [
        "permittedAxioms",
        "theoremNames",
        "allowSorry",
        "enableSorry",
    ] {
        if obj.contains_key(key) {
            push_comparator_finding(
                findings,
                "comparator_camelcase_bypass",
                format!("camelCase bypass key `{key}` is disallowed in comparator.json"),
            );
        }
    }
    for key in ["allow_sorry", "enable_sorry", "sorry"] {
        if obj
            .get(key)
            .is_some_and(|v| v != &serde_json::Value::Bool(false))
        {
            push_comparator_finding(
                findings,
                "comparator_sorry_enabled",
                format!("comparator.json `{key}` sorry escape hatch must not be enabled"),
            );
        }
    }
    for key in ["challenge_module", "solution_module"] {
        if obj.get(key).is_some_and(|v| !v.is_null() && !v.is_string()) {
            push_comparator_finding(
                findings,
                "comparator_invalid_json",
                format!("comparator.json `{key}` must be a string or null"),
            );
        }
    }
}

fn audit_comparator_theorem_names_finding(
    obj: &serde_json::Map<String, serde_json::Value>,
    findings: &mut Vec<SpecFinding>,
) {
    let Some(thm_val) = obj.get("theorem_names") else {
        push_comparator_finding(
            findings,
            "comparator_invalid_json",
            "comparator.json missing required field `theorem_names`".to_string(),
        );
        return;
    };
    let Some(arr) = check_json_string_array(thm_val, "theorem_names", findings) else {
        return;
    };
    if arr.is_empty() {
        push_comparator_finding(
            findings,
            "comparator_empty_theorem_names",
            SpecWallError::EmptyTheoremNames.to_string(),
        );
        return;
    }
    let names: Vec<String> = arr
        .iter()
        .take(MAX_COMPARATOR_ENTRIES.saturating_add(1))
        .filter_map(serde_json::Value::as_str)
        .map(String::from)
        .collect();
    if let Err(err) = validate_comparator_ident_list("theorem_names", &names) {
        let code = match err {
            SpecWallError::TooManyEntries { .. } => "comparator_too_many_entries",
            _ => "comparator_invalid_entry",
        };
        push_comparator_finding(findings, code, err.to_string());
    }
}

fn audit_single_comparator_axiom(ax: &str, findings: &mut Vec<SpecFinding>) {
    if ax.is_empty()
        || ax.len() > MAX_COMPARATOR_IDENT_BYTES
        || ax.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        push_comparator_finding(
            findings,
            "comparator_invalid_entry",
            SpecWallError::InvalidEntry {
                field: "permitted_axioms".to_string(),
                detail: format!("malformed identifier `{ax}`"),
            }
            .to_string(),
        );
    } else if ALWAYS_FORBIDDEN_AXIOMS.contains(&ax)
        || matches!(ax, "ofReduceBool" | "trustCompiler")
    {
        push_comparator_finding(
            findings,
            "comparator_forbidden_axiom",
            SpecWallError::ForbiddenAxiom {
                axiom: ax.to_string(),
            }
            .to_string(),
        );
    } else if !STANDARD_PERMITTED_AXIOMS.contains(&ax) {
        push_comparator_finding(
            findings,
            "comparator_unpermitted_axiom",
            SpecWallError::UnpermittedAxiom {
                axiom: ax.to_string(),
            }
            .to_string(),
        );
    }
}

fn audit_comparator_permitted_axioms_findings(
    obj: &serde_json::Map<String, serde_json::Value>,
    findings: &mut Vec<SpecFinding>,
) {
    let Some(ax_val) = obj.get("permitted_axioms").filter(|v| !v.is_null()) else {
        push_comparator_finding(
            findings,
            "comparator_missing_permitted_axioms",
            "comparator.json `permitted_axioms` must be explicitly present as an array subset of [propext, Classical.choice, Quot.sound]".to_string(),
        );
        return;
    };
    let Some(arr) = check_json_string_array(ax_val, "permitted_axioms", findings) else {
        return;
    };
    if arr.len() > MAX_COMPARATOR_ENTRIES {
        push_comparator_finding(
            findings,
            "comparator_too_many_entries",
            SpecWallError::TooManyEntries {
                field: "permitted_axioms".to_string(),
                count: arr.len(),
                max: MAX_COMPARATOR_ENTRIES,
            }
            .to_string(),
        );
    }
    for ax in arr
        .iter()
        .take(MAX_COMPARATOR_ENTRIES)
        .filter_map(serde_json::Value::as_str)
    {
        audit_single_comparator_axiom(ax, findings);
    }
}

fn parse_comparator_json_object(
    raw: &str,
    findings: &mut Vec<SpecFinding>,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    if raw.len() > MAX_COMPARATOR_JSON_BYTES {
        push_comparator_finding(
            findings,
            "comparator_input_too_large",
            SpecWallError::InputTooLarge {
                bytes: raw.len(),
                max_bytes: MAX_COMPARATOR_JSON_BYTES,
            }
            .to_string(),
        );
        return None;
    }
    if raw.trim().is_empty() {
        push_comparator_finding(
            findings,
            "comparator_invalid_json",
            SpecWallError::InvalidJson("input is empty".to_string()).to_string(),
        );
        return None;
    }
    let val: serde_json::Value = match serde_json::from_str::<crate::kernel::StrictJsonValue>(raw) {
        Ok(v) => v.0,
        Err(err) => {
            push_comparator_finding(
                findings,
                "comparator_invalid_json",
                SpecWallError::InvalidJson(err.to_string()).to_string(),
            );
            return None;
        }
    };
    match val {
        serde_json::Value::Object(obj) => Some(obj),
        _ => {
            push_comparator_finding(
                findings,
                "comparator_invalid_json",
                SpecWallError::InvalidJson("expected top-level JSON object".to_string())
                    .to_string(),
            );
            None
        }
    }
}

/// Audit a `comparator.json` payload and return ALL [`SpecFinding`] violations
/// without masking critical soundness errors behind `enable_nanoda: false`.
pub fn audit_comparator_json_findings(raw: &str) -> Vec<SpecFinding> {
    let mut findings = Vec::new();
    let Some(obj) = parse_comparator_json_object(raw, &mut findings) else {
        return findings;
    };

    audit_comparator_aux_findings(&obj, &mut findings);
    audit_comparator_theorem_names_finding(&obj, &mut findings);
    audit_comparator_permitted_axioms_findings(&obj, &mut findings);

    for key in ["enable_nanoda", "enableNanoda"] {
        if obj
            .get(key)
            .is_some_and(|v| v != &serde_json::Value::Bool(true))
        {
            push_comparator_finding(
                &mut findings,
                "comparator_nanoda_disabled",
                format!(
                    "comparator.json `{key}`: independent nanoda kernel check must not be disabled"
                ),
            );
        }
    }
    findings
}

#[derive(Debug, Clone)]
struct LexToken<'a> {
    text: &'a str,
    line: usize,
    byte_start: usize,
}

fn tokenize_with_lines(cleaned: &str) -> Vec<LexToken<'_>> {
    let bytes = cleaned.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    let mut line = 1usize;

    while i < bytes.len() {
        let Some(ch) = cleaned[i..].chars().next() else {
            break;
        };
        if ch == '\n' {
            line = line.saturating_add(1);
            i += 1;
            continue;
        }
        if ch.is_whitespace() {
            i += ch.len_utf8();
            continue;
        }
        if is_lean_ident_continue(ch) {
            let start = i;
            i += ch.len_utf8();
            while i < bytes.len() {
                let Some(nc) = cleaned[i..].chars().next() else {
                    break;
                };
                if is_lean_ident_continue(nc) {
                    i += nc.len_utf8();
                } else if nc == '.'
                    && cleaned[i + 1..]
                        .chars()
                        .next()
                        .is_some_and(is_lean_ident_continue)
                {
                    i += 1;
                } else {
                    break;
                }
            }
            tokens.push(LexToken {
                text: &cleaned[start..i],
                line,
                byte_start: start,
            });
            continue;
        }
        let rest = &cleaned[i..];
        let len = if rest.starts_with("<->") {
            3
        } else if rest.starts_with(":=")
            || rest.starts_with("=>")
            || rest.starts_with("->")
            || rest.starts_with("==")
            || rest.starts_with("/\\")
            || rest.starts_with("\\/")
            || rest.starts_with("||")
            || rest.starts_with("&&")
        {
            2
        } else {
            ch.len_utf8()
        };
        tokens.push(LexToken {
            text: &cleaned[i..i + len],
            line,
            byte_start: i,
        });
        i += len;
    }
    tokens
}

fn token_tail_matches(tok: &str, name: &str) -> bool {
    tok == name || tok.rsplit('.').next() == Some(name)
}

fn skip_balanced_group(tokens: &[LexToken<'_>], start: usize) -> usize {
    let Some(open) = tokens.get(start).map(|t| t.text) else {
        return start;
    };
    let close = match open {
        "(" => ")",
        "{" => "}",
        "[" => "]",
        _ => return start.saturating_add(1),
    };
    let mut depth = 0usize;
    let mut idx = start;
    while idx < tokens.len() {
        if tokens[idx].text == open {
            depth = depth.saturating_add(1);
        } else if tokens[idx].text == close {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return idx.saturating_add(1);
            }
        }
        idx = idx.saturating_add(1);
    }
    tokens.len()
}

fn strip_outer_parens<'a>(mut slice: &'a [LexToken<'a>]) -> &'a [LexToken<'a>] {
    let mut steps = 0usize;
    while steps < MAX_ANALYTIC_UNWRAP_STEPS
        && slice.len() >= 2
        && slice.first().map(|t| t.text) == Some("(")
        && skip_balanced_group(slice, 0) == slice.len()
    {
        slice = &slice[1..slice.len().saturating_sub(1)];
        steps = steps.saturating_add(1);
    }
    slice
}

fn find_top_level_any(tokens: &[LexToken<'_>], targets: &[&str]) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, tok) in tokens.iter().enumerate() {
        match tok.text {
            "(" | "{" | "[" => depth = depth.saturating_add(1),
            ")" | "}" | "]" => depth = depth.saturating_sub(1),
            t if depth == 0 && targets.contains(&t) => return Some(idx),
            _ => {}
        }
    }
    None
}

fn is_enat_type_tokens(ty: &[LexToken<'_>]) -> bool {
    let inner = strip_outer_parens(ty);
    match inner {
        [a] => token_tail_matches(a.text, "ENat"),
        [a, b] => {
            (a.text == "ℕ" && b.text == "∞")
                || (token_tail_matches(a.text, "WithTop") && matches!(b.text, "ℕ" | "Nat"))
        }
        _ => false,
    }
}

fn is_bare_analytic_top_token(tok: &str) -> bool {
    tok == "⊤"
        || tok == "ω"
        || tok == "WithTop.top"
        || tok.ends_with(".WithTop.top")
        || tok == "OrderTop.top"
        || tok.ends_with(".OrderTop.top")
        || tok == "Top.top"
        || tok.ends_with(".Top.top")
}

fn expr_is_analytic_top(expr: &[LexToken<'_>]) -> bool {
    let mut slice = expr;
    for _ in 0..MAX_ANALYTIC_UNWRAP_STEPS {
        slice = strip_outer_parens(slice);
        let Some(colon_pos) = find_top_level_any(slice, &[":"]) else {
            break;
        };
        let lhs = &slice[..colon_pos];
        let ty = &slice[colon_pos.saturating_add(1)..];
        if is_enat_type_tokens(ty) {
            return false;
        }
        slice = lhs;
    }
    if slice.len() == 1 {
        return is_bare_analytic_top_token(slice[0].text);
    }
    if slice.first().is_some_and(|t| t.text == "@")
        && slice
            .get(1)
            .is_some_and(|t| is_bare_analytic_top_token(t.text))
    {
        let ty_arg = slice.get(2..).unwrap_or(&[]);
        if ty_arg.first().is_some_and(|t| t.text == "(") {
            let end = skip_balanced_group(ty_arg, 0);
            return !is_enat_type_tokens(&ty_arg[..end]);
        }
        let is_enat = ty_arg
            .first()
            .is_some_and(|t| token_tail_matches(t.text, "ENat"))
            || (ty_arg.len() >= 2 && ty_arg[0].text == "ℕ" && ty_arg[1].text == "∞");
        return !is_enat;
    }
    false
}

fn is_contdiff_arg_terminator(tok: &str) -> bool {
    is_decl_keyword(tok)
        || matches!(
            tok,
            ")" | "]"
                | "}"
                | ","
                | ";"
                | ":="
                | "=>"
                | "->"
                | "→"
                | "↔"
                | "<->"
                | "∧"
                | "∨"
                | "/\\"
                | "\\/"
                | "|"
                | ":"
                | "="
                | "=="
                | "≠"
                | "<"
                | ">"
                | "≤"
                | "≥"
                | "where"
                | "by"
                | "in"
                | "then"
                | "else"
                | "∀"
                | "∃"
                | "forall"
                | "exists"
                | "fun"
                | "λ"
                | "let"
                | "have"
                | "show"
                | "match"
                | "if"
                | "do"
                | "open"
                | "end"
                | "namespace"
                | "section"
                | "import"
                | "axiom"
                | "opaque"
                | "partial"
        )
}

fn contdiff_has_analytic_top_arg(tokens: &[LexToken<'_>], idx: usize) -> bool {
    let is_at_app = idx > 0 && tokens[idx.saturating_sub(1)].text == "@";
    let mut cur = idx.saturating_add(1);
    let mut pos_idx = 0usize;
    let mut saw_named_field = false;
    let mut saw_named_n = false;

    for _ in 0..MAX_CONTDIFF_SCAN_ARGS {
        let Some(tok) = tokens.get(cur) else {
            break;
        };
        if is_contdiff_arg_terminator(tok.text) {
            break;
        }
        let target_n_pos = if is_at_app {
            8
        } else if saw_named_field {
            0
        } else {
            1
        };
        if tok.text == "(" {
            let end = skip_balanced_group(tokens, cur);
            let inner = &tokens[cur.saturating_add(1)..end.saturating_sub(1)];
            if inner.len() >= 3 && inner[1].text == ":=" {
                if inner[0].text == "n" {
                    saw_named_n = true;
                    if expr_is_analytic_top(&inner[2..]) {
                        return true;
                    }
                } else if inner[0].text == "𝕜" {
                    saw_named_field = true;
                }
            } else {
                if !saw_named_n
                    && pos_idx == target_n_pos
                    && expr_is_analytic_top(&tokens[cur..end])
                {
                    return true;
                }
                pos_idx = pos_idx.saturating_add(1);
            }
            cur = end;
            continue;
        }
        if matches!(tok.text, "{" | "[") {
            cur = skip_balanced_group(tokens, cur);
            if is_at_app {
                pos_idx = pos_idx.saturating_add(1);
            }
            continue;
        }
        if !saw_named_n
            && pos_idx == target_n_pos
            && expr_is_analytic_top(&tokens[cur..cur.saturating_add(1)])
        {
            return true;
        }
        pos_idx = pos_idx.saturating_add(1);
        cur = cur.saturating_add(1);
    }
    false
}

fn push_finding(findings: &mut Vec<SpecFinding>, finding: SpecFinding) {
    if findings.len() < MAX_SPEC_FINDINGS {
        findings.push(finding);
    }
}

const FORBIDDEN_CATEGORY_GROUPS: &[(&str, &[&str], &str)] = &[
    (
        "unsound_sorry",
        &["sorry", "sorryAx", "admit"],
        "uses `sorry` / `admit` placeholder",
    ),
    (
        "unsound_axiom",
        &["axiom"],
        "declares an unconstrained `axiom`",
    ),
    (
        "unsound_native_decide",
        &["native_decide"],
        "relies on unverified compiler reduction (`native_decide`)",
    ),
    (
        "unsound_csimp",
        &["@[csimp", "csimp"],
        "uses `@[csimp]` runtime/lemma rewrite hook",
    ),
    (
        "unsound_implemented_by",
        &["@[implemented_by", "implemented_by"],
        "uses `@[implemented_by]` external code replacement",
    ),
    (
        "unsound_compiler_or_ffi",
        &[
            "@[extern",
            "extern",
            "ofReduceBool",
            "trustCompiler",
            "Lean.ofReduceBool",
            "Lean.trustCompiler",
            "unsafe",
            "unsafeBaseIO",
            "unsafeIO",
            "unsafeEIO",
        ],
        "uses unsafe FFI or compiler-trust primitive",
    ),
    (
        "forbidden_opaque_or_partial",
        &["opaque", "partial"],
        "uses non-kernel `opaque` or `partial` declaration (kernel-checked `partial_fixpoint` is permitted)",
    ),
    (
        "metaprogramming_escape",
        FORBIDDEN_META_ESCAPE_TOKENS,
        "invokes Lean metaprogramming / syntax / environment-mutation escape hatch",
    ),
    (
        "host_io_escape",
        FORBIDDEN_HOST_IO_TOKENS,
        "references host process or filesystem IO namespace",
    ),
];

fn audit_forbidden_categories(src: &str, findings: &mut Vec<SpecFinding>, scope: &str) {
    for &(code, tokens, desc) in FORBIDDEN_CATEGORY_GROUPS {
        if let Some((tok, line_no)) = forbidden_token_with_line(src, tokens) {
            push_finding(
                findings,
                SpecFinding {
                    severity: Severity::Error,
                    code: code.to_string(),
                    message: format!("{scope} {desc} (`{tok}`)"),
                    line: Some(line_no),
                },
            );
        }
    }
}

fn audit_analytic_top_trap(tokens: &[LexToken<'_>], findings: &mut Vec<SpecFinding>) {
    for (idx, tok) in tokens.iter().enumerate() {
        let is_contdiff = token_tail_matches(tok.text, "ContDiff")
            || token_tail_matches(tok.text, "ContDiffOn")
            || token_tail_matches(tok.text, "ContDiffAt")
            || token_tail_matches(tok.text, "ContDiffWithinAt");
        if !is_contdiff {
            continue;
        }
        if contdiff_has_analytic_top_arg(tokens, idx) {
            push_finding(
                findings,
                SpecFinding {
                    severity: Severity::Error,
                    code: "contdiff_analytic_top".to_string(),
                    message: format!(
                        "`{} _ ⊤` / `ω` specifies real-analytic C^ω in Mathlib; use `∞` or `(⊤ : ℕ∞)` for smooth C^∞",
                        tok.text
                    ),
                    line: Some(tok.line),
                },
            );
        }
    }
}

fn is_bochner_integral_token(cleaned: &str, tok: &LexToken<'_>) -> bool {
    if tok.text == "∫" {
        let after = tok.byte_start.saturating_add("∫".len());
        return !cleaned.get(after..).is_some_and(|s| s.starts_with('⁻'));
    }
    tok.text == "integral"
        || tok.text == "MeasureTheory.integral"
        || tok.text.ends_with(".MeasureTheory.integral")
        || token_tail_matches(tok.text, "bochnerIntegral")
}

fn is_integrability_guard_token(tok: &str) -> bool {
    const GUARD_NAMES: &[&str] = &[
        "MemLp",
        "Memℒp",
        "Integrable",
        "IntegrableOn",
        "IntegrableAtFilter",
        "UniformIntegrable",
        "MeasureTheory.UniformIntegrable",
        "IntervalIntegrable",
        "HasFiniteIntegral",
    ];
    GUARD_NAMES.iter().any(|g| token_tail_matches(tok, g))
}

fn is_decl_boundary_keyword(tok: &str) -> bool {
    is_decl_keyword(tok) || tok == "axiom"
}

/// Returns `true` ONLY when `segment[pipe_idx]` (`|`) begins a Lean equation-compiler
/// pattern arm (`| pat => ...`), rather than Mathlib's ASCII absolute-value notation
/// `|x|` (`S05-P1-02`).
fn is_eq_compiler_arm_pipe(segment: &[LexToken<'_>], pipe_idx: usize) -> bool {
    let mut depth = 0usize;
    for tok in &segment[pipe_idx.saturating_add(1)..] {
        match tok.text {
            "(" | "{" | "[" | "⟨" => depth = depth.saturating_add(1),
            ")" | "}" | "]" | "⟩" => depth = depth.saturating_sub(1),
            "=>" if depth == 0 => return true,
            "|" | ":=" | "where" | "→" | "->" | "↔" | "<->" | "=" | "fun" | "λ" | "match"
                if depth == 0 =>
            {
                return false;
            }
            _ => {}
        }
    }
    false
}

/// Returns `true` when a local binding (`let`/`letI`/`have`/`haveI`/`suffices`)
/// introduces an explicit `:=` at the same nesting level, and `false` for
/// pattern-matching local bindings such as `let g : Nat → Nat | _ => 0` (`S05-P1-02`).
fn local_binding_uses_assign(segment: &[LexToken<'_>], kw_idx: usize) -> bool {
    let mut depth = 0usize;
    for (rel, tok) in segment[kw_idx.saturating_add(1)..].iter().enumerate() {
        let abs = kw_idx.saturating_add(1).saturating_add(rel);
        match tok.text {
            "(" | "{" | "[" | "⟨" => depth = depth.saturating_add(1),
            ")" | "}" | "]" | "⟩" => depth = depth.saturating_sub(1),
            ":=" if depth == 0 => return true,
            "|" if depth == 0 && is_eq_compiler_arm_pipe(segment, abs) => return false,
            "where" | "let" | "letI" | "have" | "haveI" | "suffices" if depth == 0 => {
                return false;
            }
            _ => {}
        }
    }
    false
}

fn slice_theorem_signature<'a>(segment: &'a [LexToken<'a>]) -> &'a [LexToken<'a>] {
    let Some(head) = segment.first().map(|t| t.text) else {
        return segment;
    };
    if !matches!(head, "theorem" | "lemma" | "example") {
        return segment;
    }
    let mut depth = 0usize;
    let mut local_assign_pending = 0usize;
    let mut saw_top_colon = false;
    let mut saw_match_at_top = false;
    for (idx, tok) in segment.iter().enumerate() {
        match tok.text {
            "(" | "{" | "[" | "⟨" => depth = depth.saturating_add(1),
            ")" | "}" | "]" | "⟩" => depth = depth.saturating_sub(1),
            ":" if depth == 0 => saw_top_colon = true,
            "match" if depth == 0 => saw_match_at_top = true,
            "let" | "letI" | "have" | "haveI" | "suffices" if depth == 0 => {
                if local_binding_uses_assign(segment, idx) {
                    local_assign_pending = local_assign_pending.saturating_add(1);
                } else {
                    saw_match_at_top = true;
                }
            }
            "where" if depth == 0 => return &segment[..idx],
            "|" if depth == 0
                && saw_top_colon
                && !saw_match_at_top
                && is_eq_compiler_arm_pipe(segment, idx) =>
            {
                return &segment[..idx];
            }
            ":=" if depth == 0 => {
                if local_assign_pending > 0 {
                    local_assign_pending = local_assign_pending.saturating_sub(1);
                    continue;
                }
                return &segment[..idx];
            }
            _ => {}
        }
    }
    segment
}

fn audit_bochner_segment(cleaned: &str, segment: &[LexToken<'_>], findings: &mut Vec<SpecFinding>) {
    let scan_slice = slice_theorem_signature(segment);
    let mut first_integral_line: Option<usize> = None;
    let mut has_guard = false;

    for tok in scan_slice {
        if first_integral_line.is_none() && is_bochner_integral_token(cleaned, tok) {
            first_integral_line = Some(tok.line);
        }
        if is_integrability_guard_token(tok.text) {
            has_guard = true;
        }
    }

    if let Some(line) = first_integral_line {
        if !has_guard {
            push_finding(
                findings,
                SpecFinding {
                    severity: Severity::Error,
                    code: "bochner_integral_without_guard".to_string(),
                    message:
                        "Bochner integral `∫` without declaration-local `MemLp` / `Integrable` / `IntervalIntegrable` / `UniformIntegrable` / `HasFiniteIntegral` guard risks junk-zero vacuity"
                            .to_string(),
                    line: Some(line),
                },
            );
        }
    }
}

fn audit_bochner_integrals_by_decl(
    cleaned: &str,
    tokens: &[LexToken<'_>],
    findings: &mut Vec<SpecFinding>,
) {
    let mut depth = 0usize;
    let mut seg_start = 0usize;
    for (idx, tok) in tokens.iter().enumerate() {
        match tok.text {
            "(" | "{" | "[" => depth = depth.saturating_add(1),
            ")" | "}" | "]" => depth = depth.saturating_sub(1),
            t if depth == 0 && is_decl_boundary_keyword(t) => {
                if idx > seg_start {
                    audit_bochner_segment(cleaned, &tokens[seg_start..idx], findings);
                }
                seg_start = idx;
            }
            _ => {}
        }
    }
    if seg_start < tokens.len() {
        audit_bochner_segment(cleaned, &tokens[seg_start..], findings);
    }
}

fn find_umbrella_mathlib_line(cleaned: &str) -> Option<usize> {
    for (idx, line) in cleaned.lines().enumerate() {
        let trimmed = line.trim_start();
        let after_vis = trimmed
            .strip_prefix("public ")
            .or_else(|| trimmed.strip_prefix("private "))
            .map(str::trim_start)
            .unwrap_or(trimmed);
        if let Some(rest) = after_vis.strip_prefix("import") {
            if rest.starts_with(char::is_whitespace)
                && rest.split_whitespace().any(|m| m == "Mathlib")
            {
                return Some(idx.saturating_add(1));
            }
        }
    }
    None
}

fn is_decl_keyword(tok: &str) -> bool {
    matches!(
        tok,
        "theorem"
            | "lemma"
            | "example"
            | "def"
            | "abbrev"
            | "instance"
            | "structure"
            | "class"
            | "inductive"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PropCheckKind {
    IsTrue,
    IsFalse,
}

fn tokens_eq_stripped(lhs: &[LexToken<'_>], rhs: &[LexToken<'_>]) -> bool {
    let a = strip_outer_parens(lhs);
    let b = strip_outer_parens(rhs);
    !a.is_empty() && a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.text == y.text)
}

fn unwrap_lambda_and_forall<'a>(mut slice: &'a [LexToken<'a>]) -> &'a [LexToken<'a>] {
    for _ in 0..MAX_ANALYTIC_UNWRAP_STEPS {
        slice = strip_outer_parens(slice);
        let Some(first) = slice.first().map(|t| t.text) else {
            return slice;
        };
        if matches!(first, "fun" | "λ") {
            if let Some(arrow) = find_top_level_any(&slice[1..], &["=>"]) {
                slice = &slice[arrow.saturating_add(2)..];
                continue;
            }
        }
        if matches!(first, "∀" | "forall") {
            if let Some(comma) = find_top_level_any(&slice[1..], &[","]) {
                slice = &slice[comma.saturating_add(2)..];
                continue;
            }
        }
        if matches!(first, "Function.const" | "const") && slice.len() >= 3 {
            let arg1_end = skip_balanced_group(slice, 1);
            if arg1_end < slice.len() {
                slice = &slice[arg1_end..];
                continue;
            }
        }
        break;
    }
    strip_outer_parens(slice)
}

fn is_base_trivial_true(slice: &[LexToken<'_>]) -> bool {
    if slice.len() == 1 {
        return matches!(
            slice[0].text,
            "True" | "rfl" | "Eq.refl" | "trivial" | "True.intro"
        );
    }
    if slice
        .first()
        .is_some_and(|t| matches!(t.text, "rfl" | "Eq.refl"))
    {
        return true;
    }
    if slice
        .first()
        .is_some_and(|t| token_tail_matches(t.text, "Eq"))
    {
        if slice.len() == 3 && slice[1].text == slice[2].text {
            return true;
        }
        if slice.len() == 4 && slice[2].text == slice[3].text {
            return true;
        }
    }
    if let Some(op_pos) = find_top_level_any(slice, &["=", "==", "↔", "<->"]) {
        if tokens_eq_stripped(&slice[..op_pos], &slice[op_pos.saturating_add(1)..]) {
            return true;
        }
    }
    false
}

fn is_base_trivial_false(slice: &[LexToken<'_>]) -> bool {
    if slice.len() == 1 {
        return slice[0].text == "False";
    }
    if let Some(op_pos) = find_top_level_any(slice, &["=", "=="]) {
        let lhs = strip_outer_parens(&slice[..op_pos]);
        let rhs = strip_outer_parens(&slice[op_pos.saturating_add(1)..]);
        if lhs.len() == 1
            && rhs.len() == 1
            && matches!((lhs[0].text, rhs[0].text), ("0", "1") | ("1", "0"))
        {
            return true;
        }
    }
    false
}

fn push_clause_branch<'a>(
    clauses: &mut Vec<Vec<(PropCheckKind, &'a [LexToken<'a>])>>,
    base: &[(PropCheckKind, &'a [LexToken<'a>])],
    extra: &[(PropCheckKind, &'a [LexToken<'a>])],
) {
    if clauses.len() < MAX_PROP_CLAUSES {
        let mut branch = base.to_vec();
        branch.extend_from_slice(extra);
        clauses.push(branch);
    }
}

fn expand_trivial_true_step<'a>(
    slice: &'a [LexToken<'a>],
    conj: &mut Vec<(PropCheckKind, &'a [LexToken<'a>])>,
    clauses: &mut Vec<Vec<(PropCheckKind, &'a [LexToken<'a>])>>,
) -> bool {
    let body = unwrap_lambda_and_forall(slice);
    if is_base_trivial_true(body) {
        return true;
    }
    if body.first().is_some_and(|t| matches!(t.text, "¬" | "Not")) && body.len() >= 2 {
        conj.push((PropCheckKind::IsFalse, &body[1..]));
        return true;
    }
    if let Some(pos) = find_top_level_any(body, &["→", "->"]) {
        let lhs = &body[..pos];
        let rhs = &body[pos.saturating_add(1)..];
        if tokens_eq_stripped(lhs, rhs) {
            return true;
        }
        push_clause_branch(clauses, conj, &[(PropCheckKind::IsFalse, lhs)]);
        conj.push((PropCheckKind::IsTrue, rhs));
        return true;
    }
    if let Some(pos) = find_top_level_any(body, &["↔", "<->"]) {
        let lhs = &body[..pos];
        let rhs = &body[pos.saturating_add(1)..];
        push_clause_branch(
            clauses,
            conj,
            &[(PropCheckKind::IsFalse, lhs), (PropCheckKind::IsFalse, rhs)],
        );
        conj.push((PropCheckKind::IsTrue, lhs));
        conj.push((PropCheckKind::IsTrue, rhs));
        return true;
    }
    if let Some(pos) = find_top_level_any(body, &["∨", "\\/"]) {
        let lhs = &body[..pos];
        let rhs = &body[pos.saturating_add(1)..];
        push_clause_branch(clauses, conj, &[(PropCheckKind::IsTrue, rhs)]);
        conj.push((PropCheckKind::IsTrue, lhs));
        return true;
    }
    if let Some(pos) = find_top_level_any(body, &["∧", "/\\"]) {
        let lhs = &body[..pos];
        let rhs = &body[pos.saturating_add(1)..];
        conj.push((PropCheckKind::IsTrue, lhs));
        conj.push((PropCheckKind::IsTrue, rhs));
        return true;
    }
    false
}

fn expand_trivial_false_step<'a>(
    slice: &'a [LexToken<'a>],
    conj: &mut Vec<(PropCheckKind, &'a [LexToken<'a>])>,
    clauses: &mut Vec<Vec<(PropCheckKind, &'a [LexToken<'a>])>>,
) -> bool {
    let body = strip_outer_parens(slice);
    if is_base_trivial_false(body) {
        return true;
    }
    if body.first().is_some_and(|t| matches!(t.text, "¬" | "Not")) && body.len() >= 2 {
        conj.push((PropCheckKind::IsTrue, &body[1..]));
        return true;
    }
    if let Some(pos) = find_top_level_any(body, &["∧", "/\\"]) {
        let lhs = &body[..pos];
        let rhs = &body[pos.saturating_add(1)..];
        push_clause_branch(clauses, conj, &[(PropCheckKind::IsFalse, rhs)]);
        conj.push((PropCheckKind::IsFalse, lhs));
        return true;
    }
    if let Some(pos) = find_top_level_any(body, &["∨", "\\/"]) {
        let lhs = &body[..pos];
        let rhs = &body[pos.saturating_add(1)..];
        conj.push((PropCheckKind::IsFalse, lhs));
        conj.push((PropCheckKind::IsFalse, rhs));
        return true;
    }
    false
}

fn is_tautology_lambda_tokens(expr: &[LexToken<'_>]) -> bool {
    let mut clauses: Vec<Vec<(PropCheckKind, &[LexToken<'_>])>> =
        vec![vec![(PropCheckKind::IsTrue, expr)]];
    let mut steps = 0usize;

    while let Some(mut conj) = clauses.pop() {
        let mut clause_ok = true;
        while let Some((kind, sub)) = conj.pop() {
            if steps >= MAX_PROP_EVAL_STEPS {
                return false;
            }
            steps = steps.saturating_add(1);
            let ok = match kind {
                PropCheckKind::IsTrue => expand_trivial_true_step(sub, &mut conj, &mut clauses),
                PropCheckKind::IsFalse => expand_trivial_false_step(sub, &mut conj, &mut clauses),
            };
            if !ok {
                clause_ok = false;
                break;
            }
        }
        if clause_ok {
            return true;
        }
    }
    false
}

fn collect_tautological_preds(tokens: &[LexToken<'_>]) -> HashSet<String> {
    let mut tauts = HashSet::new();
    for (idx, tok) in tokens.iter().enumerate() {
        if !matches!(tok.text, "def" | "abbrev" | "let") {
            continue;
        }
        let Some(name_tok) = tokens.get(idx.saturating_add(1)) else {
            continue;
        };
        if !is_lean_ident_continue(name_tok.text.chars().next().unwrap_or(' ')) {
            continue;
        }
        let mut depth = 0usize;
        let mut eq_idx = None;
        let limit = tokens.len().min(idx.saturating_add(48));
        for (j, cur) in tokens[idx + 2..limit].iter().enumerate() {
            let abs_j = idx + 2 + j;
            if is_decl_keyword(cur.text) && depth == 0 {
                break;
            }
            match cur.text {
                "(" | "{" | "[" => depth = depth.saturating_add(1),
                ")" | "}" | "]" => depth = depth.saturating_sub(1),
                ":=" if depth == 0 => {
                    eq_idx = Some(abs_j);
                    break;
                }
                _ => {}
            }
        }
        let Some(rhs_start) = eq_idx.map(|p| p.saturating_add(1)) else {
            continue;
        };
        let mut rhs_end = tokens.len().min(rhs_start.saturating_add(32));
        for (k, cur) in tokens[rhs_start..rhs_end].iter().enumerate() {
            if is_decl_keyword(cur.text) || matches!(cur.text, "let" | "in" | "where") {
                rhs_end = rhs_start.saturating_add(k);
                break;
            }
        }
        if is_tautology_lambda_tokens(&tokens[rhs_start..rhs_end]) && tauts.len() < MAX_TAUT_PREDS {
            tauts.insert(name_tok.text.to_string());
        }
    }
    tauts
}

fn cert_arg_is_degenerate(arg: &[LexToken<'_>], tauts: &HashSet<String>) -> bool {
    let inner = strip_outer_parens(arg);
    if inner.is_empty() {
        return false;
    }
    if is_tautology_lambda_tokens(inner) {
        return true;
    }
    if inner.len() == 1 && tauts.contains(inner[0].text) {
        return true;
    }
    if let Some(assign_pos) = find_top_level_any(inner, &[":="]) {
        let rhs = strip_outer_parens(&inner[assign_pos.saturating_add(1)..]);
        if is_tautology_lambda_tokens(rhs) || (rhs.len() == 1 && tauts.contains(rhs[0].text)) {
            return true;
        }
    }
    false
}

fn check_degenerate_cert_arg(
    tokens: &[LexToken<'_>],
    cert_idx: usize,
    tauts: &HashSet<String>,
) -> bool {
    let mut cur = cert_idx.saturating_add(1);
    for _ in 0..4 {
        let Some(tok) = tokens.get(cur) else {
            break;
        };
        if is_decl_keyword(tok.text)
            || matches!(
                tok.text,
                ":=" | "where" | "by" | ")" | "]" | "}" | "," | ";"
            )
        {
            break;
        }
        if tok.text == "(" {
            let end = skip_balanced_group(tokens, cur);
            if cert_arg_is_degenerate(&tokens[cur..end], tauts) {
                return true;
            }
            cur = end;
            continue;
        }
        if matches!(tok.text, "{" | "[") {
            cur = skip_balanced_group(tokens, cur);
            continue;
        }
        if matches!(tok.text, "fun" | "λ") {
            let mut end = tokens.len().min(cur.saturating_add(32));
            let mut depth = 0usize;
            for (offset, next_tok) in tokens[cur..end].iter().enumerate() {
                match next_tok.text {
                    "(" | "{" | "[" => depth = depth.saturating_add(1),
                    ")" | "}" | "]" => {
                        if depth == 0 {
                            end = cur.saturating_add(offset);
                            break;
                        }
                        depth = depth.saturating_sub(1);
                    }
                    t if depth == 0
                        && (is_decl_keyword(t) || matches!(t, ":=" | "where" | "by")) =>
                    {
                        end = cur.saturating_add(offset);
                        break;
                    }
                    _ => {}
                }
            }
            return is_tautology_lambda_tokens(&tokens[cur..end]);
        }
        if tauts.contains(tok.text) || is_tautology_lambda_tokens(&tokens[cur..cur + 1]) {
            return true;
        }
        cur = cur.saturating_add(1);
    }
    false
}

fn has_check4_triviality_probe(tokens: &[LexToken<'_>]) -> bool {
    const PROBE_TACTICS: &[&str] = &["simp", "simp_all", "dsimp", "norm_num", "aesop", "grind"];
    for (idx, tok) in tokens.iter().enumerate() {
        if tok.text != "fail_if_success" {
            continue;
        }
        let end = tokens.len().min(idx.saturating_add(32));
        for probe_tok in &tokens[idx.saturating_add(1)..end] {
            if is_decl_keyword(probe_tok.text) {
                break;
            }
            if PROBE_TACTICS
                .iter()
                .any(|t| token_tail_matches(probe_tok.text, t))
            {
                return true;
            }
        }
    }
    false
}

fn extract_statement_decl_names(tokens: &[LexToken<'_>]) -> HashSet<String> {
    let mut names = HashSet::new();
    let mut depth = 0usize;
    for (idx, tok) in tokens.iter().enumerate() {
        match tok.text {
            "(" | "{" | "[" => depth = depth.saturating_add(1),
            ")" | "}" | "]" => depth = depth.saturating_sub(1),
            t if depth == 0
                && matches!(
                    t,
                    "def" | "abbrev" | "theorem" | "lemma" | "structure" | "class" | "inductive"
                ) =>
            {
                let Some(name_tok) = tokens.get(idx.saturating_add(1)) else {
                    continue;
                };
                if name_tok.text == "_"
                    || !is_lean_ident_continue(name_tok.text.chars().next().unwrap_or(' '))
                {
                    continue;
                }
                if names.len() < MAX_STMT_IDENTS {
                    names.insert(name_tok.text.to_string());
                    if let Some(tail) = name_tok.text.rsplit('.').next() {
                        if tail != name_tok.text && names.len() < MAX_STMT_IDENTS {
                            names.insert(tail.to_string());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    names
}

fn decl_references_statement(decl: &[LexToken<'_>], stmt_idents: &HashSet<String>) -> bool {
    let body_start = if decl.first().is_some_and(|t| t.text == "example") {
        1
    } else {
        2
    };
    let Some(body) = decl.get(body_start..) else {
        return false;
    };
    body.iter().any(|t| {
        t.text == "TargetStatement"
            || t.text.starts_with("TargetStatement.")
            || token_tail_matches(t.text, "statementProp")
            || stmt_idents.contains(t.text)
            || t.text
                .rsplit('.')
                .next()
                .is_some_and(|tail| stmt_idents.contains(tail))
    })
}

fn analyze_witness_declarations(
    tokens: &[LexToken<'_>],
    tauts: &HashSet<String>,
    stmt_idents: &HashSet<String>,
) -> (bool, bool) {
    let mut has_any_concrete = false;
    let mut has_linked_concrete = false;
    let mut depth = 0usize;

    for (idx, tok) in tokens.iter().enumerate() {
        match tok.text {
            "(" | "{" | "[" => {
                depth = depth.saturating_add(1);
                continue;
            }
            ")" | "}" | "]" => {
                depth = depth.saturating_sub(1);
                continue;
            }
            _ => {}
        }
        if depth != 0
            || !matches!(
                tok.text,
                "theorem" | "lemma" | "example" | "def" | "abbrev" | "instance"
            )
        {
            continue;
        }
        let mut end = tokens.len().min(idx.saturating_add(MAX_DECL_SCAN_TOKENS));
        let mut inner_depth = 0usize;
        for (j, next_tok) in tokens[idx.saturating_add(1)..end].iter().enumerate() {
            match next_tok.text {
                "(" | "{" | "[" => inner_depth = inner_depth.saturating_add(1),
                ")" | "}" | "]" => inner_depth = inner_depth.saturating_sub(1),
                t if inner_depth == 0 && is_decl_boundary_keyword(t) => {
                    end = idx.saturating_add(1).saturating_add(j);
                    break;
                }
                _ => {}
            }
        }
        let decl = &tokens[idx..end];
        if !decl.iter().any(|t| matches!(t.text, ":=" | "where")) {
            continue;
        }
        let is_probe_only = decl.iter().any(|t| t.text == "fail_if_success");
        if is_probe_only {
            continue;
        }
        let is_nonvac_cert = decl
            .iter()
            .any(|t| token_tail_matches(t.text, "NonVacuityCert"));
        let is_boundary_only = decl
            .iter()
            .any(|t| token_tail_matches(t.text, "BoundaryFailureCert"));
        let is_taut_def = matches!(tok.text, "def" | "abbrev")
            && decl
                .get(1)
                .is_some_and(|name_tok| tauts.contains(name_tok.text));
        if is_nonvac_cert || (!is_boundary_only && !is_taut_def) {
            has_any_concrete = true;
            if decl_references_statement(decl, stmt_idents) {
                has_linked_concrete = true;
            }
        }
    }
    (has_any_concrete, has_linked_concrete)
}

fn check_source_basics(
    src: &str,
    findings: &mut Vec<SpecFinding>,
    too_large_code: &str,
    empty_code: &str,
    delim_code: &str,
    label: &str,
) -> bool {
    if src.len() > MAX_SPEC_SOURCE_BYTES {
        push_finding(
            findings,
            SpecFinding {
                severity: Severity::Error,
                code: too_large_code.to_string(),
                message: format!("{label} exceeds {MAX_SPEC_SOURCE_BYTES} byte cap"),
                line: None,
            },
        );
        return false;
    }
    if src.trim().is_empty() {
        push_finding(
            findings,
            SpecFinding {
                severity: Severity::Error,
                code: empty_code.to_string(),
                message: format!("{label} source must not be empty"),
                line: None,
            },
        );
        return false;
    }
    if let Some(reason) = has_unclosed_delimiters(src) {
        push_finding(
            findings,
            SpecFinding {
                severity: Severity::Error,
                code: delim_code.to_string(),
                message: format!("{label} has {reason}"),
                line: None,
            },
        );
    }
    true
}

fn audit_statement_part(statement_src: &str, findings: &mut Vec<SpecFinding>) -> HashSet<String> {
    if !check_source_basics(
        statement_src,
        findings,
        "statement_too_large",
        "empty_statement",
        "unclosed_delimiters",
        "statement",
    ) {
        return HashSet::new();
    }
    audit_forbidden_categories(statement_src, findings, "statement");
    let cleaned = strip_lean_comments(statement_src);
    let tokens = tokenize_with_lines(&cleaned);
    audit_analytic_top_trap(&tokens, findings);
    audit_bochner_integrals_by_decl(&cleaned, &tokens, findings);

    let (imports, _) = extract_imports(statement_src);
    if imports.iter().any(|m| m == "Mathlib") {
        push_finding(
            findings,
            SpecFinding {
                severity: Severity::Warning,
                code: "umbrella_mathlib_import".to_string(),
                message: "umbrella `import Mathlib` widens elaboration surface; prefer targeted `import Mathlib.*` submodules".to_string(),
                line: find_umbrella_mathlib_line(&cleaned),
            },
        );
    }
    extract_statement_decl_names(&tokens)
}

fn scan_witness_certs(
    tokens: &[LexToken<'_>],
    tauts: &HashSet<String>,
    findings: &mut Vec<SpecFinding>,
) -> bool {
    let mut has_boundary_cert = false;
    for (idx, tok) in tokens.iter().enumerate() {
        let is_boundary = token_tail_matches(tok.text, "BoundaryFailureCert");
        let is_nonvac = token_tail_matches(tok.text, "NonVacuityCert");
        if is_boundary {
            has_boundary_cert = true;
        }
        if (is_boundary || is_nonvac) && check_degenerate_cert_arg(tokens, idx, tauts) {
            push_finding(
                findings,
                SpecFinding {
                    severity: Severity::Error,
                    code: "degenerate_boundary_cert".to_string(),
                    message: format!(
                        "`{}` uses degenerate/tautological predicate (e.g. `True`, `0 = 0`, `¬ False`, `rfl`)",
                        tok.text
                    ),
                    line: Some(tok.line),
                },
            );
        }
    }
    has_boundary_cert
}

fn audit_witness_part(
    witness_src: &str,
    stmt_idents: &HashSet<String>,
    findings: &mut Vec<SpecFinding>,
) -> (bool, bool) {
    if !check_source_basics(
        witness_src,
        findings,
        "witness_too_large",
        "empty_witness",
        "witness_unclosed_delimiters",
        "witness",
    ) {
        return (false, false);
    }
    audit_forbidden_categories(witness_src, findings, "witness");
    let cleaned = strip_lean_comments(witness_src);
    let tokens = tokenize_with_lines(&cleaned);
    let tauts = collect_tautological_preds(&tokens);
    let has_boundary_cert = scan_witness_certs(&tokens, &tauts, findings);

    let (has_any_concrete, has_linked_concrete) =
        analyze_witness_declarations(&tokens, &tauts, stmt_idents);
    if !has_any_concrete {
        push_finding(
            findings,
            SpecFinding {
                severity: Severity::Error,
                code: "missing_concrete_witness".to_string(),
                message: "witness file must contain at least one concrete witness (`theorem`/`example`/`def` with `NonVacuityCert` or constructive witness)".to_string(),
                line: None,
            },
        );
    } else if !has_linked_concrete {
        push_finding(
            findings,
            SpecFinding {
                severity: Severity::Error,
                code: "unlinked_witness".to_string(),
                message: "witness file must reference `TargetStatement`, `statementProp`, or a statement-defined identifier inside a non-`fail_if_success` witness declaration".to_string(),
                line: None,
            },
        );
    }

    let has_check4_probe = has_check4_triviality_probe(&tokens);
    if !has_check4_probe {
        push_finding(
            findings,
            SpecFinding {
                severity: Severity::Warning,
                code: "missing_check4_probe".to_string(),
                message: "no Check #4 triviality probe (`fail_if_success` with `simp`/`norm_num`/`aesop`/`grind`) detected in witness".to_string(),
                line: None,
            },
        );
    }

    (has_check4_probe, has_boundary_cert)
}

/// Audit a Lean specification statement (and optional non-vacuity / SpecTest
/// witness file) against SpecGuard invariants using comment-aware lexing.
pub fn audit_spec_wall(statement_src: &str, witness_src: Option<&str>) -> SpecWallReport {
    let mut findings = Vec::new();
    let stmt_idents = audit_statement_part(statement_src, &mut findings);

    let (has_check4_probe, has_boundary_cert) = match witness_src {
        Some(witness) => audit_witness_part(witness, &stmt_idents, &mut findings),
        None => (false, false),
    };

    let error_count = findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .count();
    let warning_count = findings
        .iter()
        .filter(|f| f.severity == Severity::Warning)
        .count();

    SpecWallReport {
        passed: error_count == 0,
        error_count,
        warning_count,
        has_check4_probe,
        has_boundary_cert,
        findings,
    }
}

fn push_mutant(
    mutants: &mut Vec<SpecMutant>,
    seen_sources: &mut HashSet<String>,
    kind: &str,
    class_count: &mut usize,
    description: &str,
    mutated_source: String,
) {
    if mutants.len() >= MAX_SPEC_MUTANTS || *class_count >= MAX_MUTANTS_PER_CLASS {
        return;
    }
    if seen_sources.insert(mutated_source.clone()) {
        *class_count = class_count.saturating_add(1);
        let id = format!("{kind}_{}", *class_count);
        mutants.push(SpecMutant {
            id,
            mutation_kind: kind.to_string(),
            description: description.to_string(),
            mutated_source,
        });
    }
}

fn is_word_boundary_left(s: &str, pos: usize) -> bool {
    s[..pos]
        .chars()
        .next_back()
        .is_none_or(|c| !is_lean_ident_continue(c) && c != '.')
}

fn is_word_boundary_right(s: &str, end: usize) -> bool {
    s[end..]
        .chars()
        .next()
        .is_none_or(|c| !is_lean_ident_continue(c))
}

fn find_matching_delim(s: &str, open_pos: usize, open: u8, close: u8) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut i = open_pos;
    while i < bytes.len() {
        if bytes[i] == open {
            depth = depth.saturating_add(1);
        } else if bytes[i] == close {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn expand_strip_span(masked: &str, start: usize, end_excl: usize) -> (usize, usize) {
    let after = &masked[end_excl..];
    let after_ws_len = after.len() - after.trim_start_matches([' ', '\t']).len();
    let after_trim = &after[after_ws_len..];
    if let Some(arrow_len) = if after_trim.starts_with('→') {
        Some('→'.len_utf8())
    } else if after_trim.starts_with("->") {
        Some(2)
    } else {
        None
    } {
        let post = &after_trim[arrow_len..];
        let post_ws = post.len() - post.trim_start_matches([' ', '\t']).len();
        return (start, end_excl + after_ws_len + arrow_len + post_ws);
    }

    let before_trim = masked[..start].trim_end_matches([' ', '\t']);
    let preceded_by_forall = before_trim
        .strip_suffix('∀')
        .map(|p| (p.len(), "∀".len()))
        .or_else(|| {
            before_trim
                .strip_suffix("forall")
                .filter(|p| {
                    p.chars()
                        .next_back()
                        .is_none_or(|c| !is_lean_ident_continue(c))
                })
                .map(|p| (p.len(), "forall".len()))
        });
    if let Some((forall_pos, _)) = preceded_by_forall {
        if let Some(after_comma) = after_trim.strip_prefix(',') {
            let post_ws = after_comma.len() - after_comma.trim_start_matches([' ', '\t']).len();
            return (forall_pos, end_excl + after_ws_len + 1 + post_ws);
        }
    }

    if start > 0 && matches!(masked.as_bytes()[start - 1], b' ' | b'\t') {
        return (start - 1, end_excl);
    }
    if end_excl < masked.len() && matches!(masked.as_bytes()[end_excl], b' ' | b'\t') {
        return (start, end_excl + 1);
    }
    (start, end_excl)
}

fn find_enclosing_typed_binder(masked: &str, target_pos: usize) -> Option<(usize, usize)> {
    let bytes = masked.as_bytes();
    let mut paren_depth = 0usize;
    let mut brace_depth = 0usize;
    let mut i = target_pos;
    let min_pos = target_pos.saturating_sub(512);
    while i > min_pos {
        i -= 1;
        match bytes[i] {
            b')' => paren_depth = paren_depth.saturating_add(1),
            b'}' => brace_depth = brace_depth.saturating_add(1),
            b'(' => {
                if paren_depth == 0 {
                    let close = find_matching_delim(masked, i, b'(', b')')?;
                    if masked[i + 1..target_pos].contains(':') {
                        return Some((i, close + 1));
                    }
                    return None;
                }
                paren_depth = paren_depth.saturating_sub(1);
            }
            b'{' => {
                if brace_depth == 0 {
                    let close = find_matching_delim(masked, i, b'{', b'}')?;
                    if masked[i + 1..target_pos].contains(':') {
                        return Some((i, close + 1));
                    }
                    return None;
                }
                brace_depth = brace_depth.saturating_sub(1);
            }
            _ => {}
        }
    }
    None
}

fn find_bare_memlp_span(masked: &str, call_start: usize, kw_end: usize) -> (usize, usize) {
    let bytes = masked.as_bytes();
    let mut depth = 0usize;
    let mut i = kw_end;
    let limit = masked.len().min(kw_end.saturating_add(256));
    while i < limit {
        let Some(ch) = masked[i..].chars().next() else {
            break;
        };
        match ch {
            '(' | '[' | '{' => depth = depth.saturating_add(1),
            ')' | ']' | '}' => {
                if depth == 0 {
                    break;
                }
                depth = depth.saturating_sub(1);
            }
            ',' | '→' | '∧' | '∨' | '↔' | '\n' if depth == 0 => break,
            '-' if depth == 0 && bytes.get(i + 1) == Some(&b'>') => break,
            ':' if depth == 0 && bytes.get(i + 1) == Some(&b'=') => break,
            '/' if depth == 0 && bytes.get(i + 1) == Some(&b'\\') => break,
            '\\' if depth == 0 && bytes.get(i + 1) == Some(&b'/') => break,
            '<' if depth == 0 && masked[i..].starts_with("<->") => break,
            _ => {}
        }
        i += ch.len_utf8();
    }
    let trimmed_end = masked[call_start..i].trim_end().len() + call_start;
    (call_start, trimmed_end)
}

fn mutate_drop_memlp_guard(
    source: &str,
    masked: &str,
    mutants: &mut Vec<SpecMutant>,
    seen: &mut HashSet<String>,
) {
    let mut count = 0usize;
    for kw in ["MemLp", "Memℒp"] {
        let mut offset = 0usize;
        while count < MAX_MUTANTS_PER_CLASS && mutants.len() < MAX_SPEC_MUTANTS {
            let Some(rel) = masked[offset..].find(kw) else {
                break;
            };
            let pos = offset + rel;
            let end = pos + kw.len();
            offset = end;
            let call_start = if masked[..pos].ends_with("MeasureTheory.") {
                pos - "MeasureTheory.".len()
            } else {
                pos
            };
            if !is_word_boundary_left(masked, call_start) || !is_word_boundary_right(masked, end) {
                continue;
            }
            let (s, e, replacement) =
                if let Some((bs, be)) = find_enclosing_typed_binder(masked, pos) {
                    let (ss, se) = expand_strip_span(masked, bs, be);
                    (ss, se, "")
                } else {
                    let (cs, ce) = find_bare_memlp_span(masked, call_start, end);
                    let after = &masked[ce..];
                    let ws_len = after.len() - after.trim_start_matches([' ', '\t']).len();
                    let after_ws = &after[ws_len..];
                    if after_ws.starts_with('→')
                        || after_ws.starts_with("->")
                        || after_ws.starts_with('∧')
                    {
                        let conn_len = if after_ws.starts_with("->") { 2 } else { 3 };
                        let post = &after_ws[conn_len..];
                        let post_ws = post.len() - post.trim_start_matches([' ', '\t']).len();
                        (cs, ce + ws_len + conn_len + post_ws, "")
                    } else {
                        (cs, ce, "True")
                    }
                };
            let mutated = format!("{}{replacement}{}", &source[..s], &source[e..]);
            push_mutant(
                mutants,
                seen,
                "drop_memlp_guard",
                &mut count,
                "strips MemLp integrability guard to test Bochner junk-zero immunity",
                mutated,
            );
        }
    }
}

fn mutate_weaken_strict_positivity(
    source: &str,
    masked: &str,
    mutants: &mut Vec<SpecMutant>,
    seen: &mut HashSet<String>,
) {
    let mut count = 0usize;
    let mut offset = 0usize;
    while count < MAX_MUTANTS_PER_CLASS && mutants.len() < MAX_SPEC_MUTANTS {
        let Some(rel) = masked[offset..].find("0 < ") else {
            break;
        };
        let pos = offset + rel;
        offset = pos + "0 < ".len();
        if masked[..pos]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '.' || c == '_')
        {
            continue;
        }
        let mutated = format!("{}0 ≤ {}", &source[..pos], &source[pos + "0 < ".len()..]);
        push_mutant(
            mutants,
            seen,
            "weaken_strict_positivity",
            &mut count,
            "weakens strict positivity `0 < ` to `0 ≤ `",
            mutated,
        );
    }
}

fn skip_field_arg(masked: &str, start: usize) -> Option<usize> {
    if masked[start..].starts_with('(') {
        return find_matching_delim(masked, start, b'(', b')').map(|c| c + 1);
    }
    let slice = &masked[start..];
    let len = slice.find(char::is_whitespace).unwrap_or(slice.len());
    (len > 0).then_some(start + len)
}

fn mutate_analytic_top_trap(
    source: &str,
    masked: &str,
    mutants: &mut Vec<SpecMutant>,
    seen: &mut HashSet<String>,
) {
    let mut count = 0usize;
    for kw in ["ContDiffOn", "ContDiff"] {
        let mut offset = 0usize;
        while count < MAX_MUTANTS_PER_CLASS && mutants.len() < MAX_SPEC_MUTANTS {
            let Some(rel) = masked[offset..].find(kw) else {
                break;
            };
            let pos = offset + rel;
            let end = pos + kw.len();
            offset = end;
            if !is_word_boundary_left(masked, pos) || !is_word_boundary_right(masked, end) {
                continue;
            }
            let ws1 = masked[end..].len() - masked[end..].trim_start().len();
            let Some(field_end) = (ws1 > 0)
                .then(|| skip_field_arg(masked, end + ws1))
                .flatten()
            else {
                continue;
            };
            let ws2 = masked[field_end..].len() - masked[field_end..].trim_start().len();
            if ws2 == 0 {
                continue;
            }
            let order_abs = field_end + ws2;
            let inf_pos = if masked[order_abs..].starts_with('∞') {
                order_abs
            } else if masked[order_abs..].starts_with("(∞") {
                order_abs + 1
            } else {
                continue;
            };
            let inf_end = inf_pos + '∞'.len_utf8();
            if !is_word_boundary_right(masked, inf_end) {
                continue;
            }
            let mutated = format!("{}⊤{}", &source[..inf_pos], &source[inf_end..]);
            push_mutant(
                mutants,
                seen,
                "analytic_top_trap",
                &mut count,
                "replaces smooth `∞` with real-analytic `⊤` in `ContDiff` / `ContDiffOn`",
                mutated,
            );
        }
    }
}

fn find_statement_prop_assign_end(masked: &str) -> Option<usize> {
    const PREFIXES: &[&str] = &[
        "def statementProp",
        "abbrev statementProp",
        "noncomputable def statementProp",
        "private def statementProp",
    ];
    let mut scan_after = None;
    for prefix in PREFIXES {
        let mut offset = 0usize;
        while let Some(rel) = masked[offset..].find(prefix) {
            let pos = offset + rel;
            let end = pos + prefix.len();
            offset = end;
            let right_ok = masked[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_whitespace() || matches!(c, '(' | '{' | '[' | ':'));
            if is_word_boundary_left(masked, pos) && right_ok {
                scan_after = Some(end);
                break;
            }
        }
        if scan_after.is_some() {
            break;
        }
    }
    let bytes = masked.as_bytes();
    let mut depth = 0usize;
    let mut i = scan_after?;
    while i + 1 < bytes.len() {
        match bytes[i] {
            b'(' | b'{' | b'[' => depth = depth.saturating_add(1),
            b')' | b'}' | b']' => depth = depth.saturating_sub(1),
            b':' if depth == 0 && bytes[i + 1] == b'=' => return Some(i + 2),
            _ => {}
        }
        i += 1;
    }
    None
}

fn find_statement_prop_rhs_span(masked: &str) -> Option<(usize, usize)> {
    const STOP_WORDS: &[&str] = &[
        "def",
        "abbrev",
        "theorem",
        "lemma",
        "example",
        "structure",
        "class",
        "inductive",
        "instance",
        "namespace",
        "section",
        "end",
        "open",
        "variable",
        "universe",
        "attribute",
        "private",
        "protected",
        "noncomputable",
    ];
    let rhs_start = find_statement_prop_assign_end(masked)?;
    let mut rhs_end = masked.len();
    let mut line_offset = rhs_start;
    for line in masked[rhs_start..].split_inclusive('\n') {
        if line_offset > rhs_start {
            let trimmed = line.trim_start();
            let first_word = trimmed
                .split(|c: char| !is_lean_ident_continue(c))
                .next()
                .unwrap_or("");
            if trimmed.starts_with("@[")
                || trimmed.starts_with('#')
                || STOP_WORDS.contains(&first_word)
            {
                rhs_end = line_offset;
                break;
            }
        }
        line_offset += line.len();
    }
    Some((rhs_start, rhs_end))
}

fn mutate_flip_pde_or_algebra_sign(
    source: &str,
    masked: &str,
    mutants: &mut Vec<SpecMutant>,
    seen: &mut HashSet<String>,
) {
    let (search_start, search_end) =
        find_statement_prop_rhs_span(masked).unwrap_or((0, masked.len()));
    let mut count = 0usize;
    let mut offset = search_start;
    while count < MAX_MUTANTS_PER_CLASS && mutants.len() < MAX_SPEC_MUTANTS && offset < search_end {
        let Some(rel) = masked[offset..search_end].find(" - ") else {
            break;
        };
        let pos = offset + rel;
        offset = pos + " - ".len();
        let mutated = format!("{} + {}", &source[..pos], &source[pos + " - ".len()..]);
        push_mutant(
            mutants,
            seen,
            "flip_pde_or_algebra_sign",
            &mut count,
            "flips subtraction sign ` - ` to ` + ` in equation body",
            mutated,
        );
    }
}

fn mutate_drop_nezero_instance(
    source: &str,
    masked: &str,
    mutants: &mut Vec<SpecMutant>,
    seen: &mut HashSet<String>,
) {
    let mut count = 0usize;
    let mut offset = 0usize;
    while count < MAX_MUTANTS_PER_CLASS && mutants.len() < MAX_SPEC_MUTANTS {
        let Some(rel) = masked[offset..].find("[NeZero") else {
            break;
        };
        let pos = offset + rel;
        let after_kw = pos + "[NeZero".len();
        offset = after_kw;
        if !masked[after_kw..]
            .chars()
            .next()
            .is_some_and(|c| c.is_whitespace() || c == ']')
        {
            continue;
        }
        let Some(close) = find_matching_delim(masked, pos, b'[', b']') else {
            continue;
        };
        let (ss, se) = expand_strip_span(masked, pos, close + 1);
        let mutated = format!("{}{}", &source[..ss], &source[se..]);
        push_mutant(
            mutants,
            seen,
            "drop_nezero_instance",
            &mut count,
            "drops `[NeZero ...]` non-zero typeclass guard",
            mutated,
        );
    }
}

fn mutate_swap_universal_to_existential(
    source: &str,
    masked: &str,
    mutants: &mut Vec<SpecMutant>,
    seen: &mut HashSet<String>,
) {
    let (search_start, search_end) =
        find_statement_prop_rhs_span(masked).unwrap_or((0, masked.len()));
    let window = &masked[search_start..search_end];
    let mut candidate: Option<(usize, usize, &str)> = None;
    if let Some(rel) = window.find('∀') {
        let abs = search_start + rel;
        candidate = Some((abs, abs + '∀'.len_utf8(), "∃"));
    }
    let mut off = 0usize;
    while let Some(rel) = window[off..].find("forall") {
        let abs = search_start + off + rel;
        let end = abs + "forall".len();
        off += rel + "forall".len();
        if is_word_boundary_left(masked, abs)
            && masked[end..]
                .chars()
                .next()
                .is_some_and(char::is_whitespace)
            && candidate.is_none_or(|(c_pos, _, _)| abs < c_pos)
        {
            candidate = Some((abs, end, "exists"));
            break;
        }
    }
    if let Some((start, end, quant)) = candidate {
        let after = &masked[end..];
        let ws = after.len() - after.trim_start_matches([' ', '\t']).len();
        let mutated = if after[ws..].starts_with('{') {
            if let Some(close_brace) = find_matching_delim(masked, end + ws, b'{', b'}') {
                format!(
                    "{}{quant}{}({}){}",
                    &source[..start],
                    &source[end..end + ws],
                    &source[end + ws + 1..close_brace],
                    &source[close_brace + 1..]
                )
            } else {
                format!("{}{quant}{}", &source[..start], &source[end..])
            }
        } else {
            format!("{}{quant}{}", &source[..start], &source[end..])
        };
        let mut count = 0usize;
        push_mutant(
            mutants,
            seen,
            "swap_universal_to_existential",
            &mut count,
            "weakens leading universal quantifier `∀` to existential `∃`",
            mutated,
        );
    }
}

fn mutate_weaken_gt_to_ge(
    source: &str,
    masked: &str,
    mutants: &mut Vec<SpecMutant>,
    seen: &mut HashSet<String>,
) {
    let mut count = 0usize;
    let mut offset = 0usize;
    while count < MAX_MUTANTS_PER_CLASS && mutants.len() < MAX_SPEC_MUTANTS {
        let Some(rel) = masked[offset..].find(" > 0") else {
            break;
        };
        let pos = offset + rel;
        let end = pos + " > 0".len();
        offset = end;
        if masked[end..]
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '.' || c == '_')
        {
            continue;
        }
        let mutated = format!("{} ≥ 0{}", &source[..pos], &source[end..]);
        push_mutant(
            mutants,
            seen,
            "weaken_gt_to_ge",
            &mut count,
            "weakens strict inequality ` > 0` to ` ≥ 0`",
            mutated,
        );
    }
}

fn mutate_inject_true_conclusion(
    source: &str,
    masked: &str,
    mutants: &mut Vec<SpecMutant>,
    seen: &mut HashSet<String>,
) {
    let Some((rhs_start, rhs_end)) = find_statement_prop_rhs_span(masked) else {
        return;
    };
    if masked[rhs_start..rhs_end].trim() == "True" {
        return;
    }
    let trailing_nl = if source[..rhs_end].ends_with('\n') {
        "\n"
    } else {
        ""
    };
    let mutated = format!(
        "{} True{trailing_nl}{}",
        &source[..rhs_start],
        &source[rhs_end..]
    );
    let mut count = 0usize;
    push_mutant(
        mutants,
        seen,
        "inject_true_conclusion",
        &mut count,
        "replaces `statementProp` RHS with `True` as a Check #4 non-triviality baseline",
        mutated,
    );
}

/// Deterministically generate up to [`MAX_SPEC_MUTANTS`] (`<= 16`) formal-spec
/// mutations across 8 classic vulnerability classes, skipping comments/strings.
pub fn generate_spec_mutations(statement_src: &str) -> Vec<SpecMutant> {
    if statement_src.len() > MAX_SPEC_SOURCE_BYTES || statement_src.trim().is_empty() {
        return Vec::new();
    }
    if has_unclosed_delimiters(statement_src).is_some() {
        return Vec::new();
    }
    let masked = mask_comments_and_strings_preserving_offsets(statement_src);
    let mut mutants = Vec::new();
    let mut seen = HashSet::new();
    seen.insert(statement_src.to_string());

    mutate_drop_memlp_guard(statement_src, &masked, &mut mutants, &mut seen);
    mutate_weaken_strict_positivity(statement_src, &masked, &mut mutants, &mut seen);
    mutate_analytic_top_trap(statement_src, &masked, &mut mutants, &mut seen);
    mutate_flip_pde_or_algebra_sign(statement_src, &masked, &mut mutants, &mut seen);
    mutate_drop_nezero_instance(statement_src, &masked, &mut mutants, &mut seen);
    mutate_swap_universal_to_existential(statement_src, &masked, &mut mutants, &mut seen);
    mutate_weaken_gt_to_ge(statement_src, &masked, &mut mutants, &mut seen);
    mutate_inject_true_conclusion(statement_src, &masked, &mut mutants, &mut seen);

    mutants
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparator_json_accepts_valid_and_rejects_definition_names_and_bad_axioms() {
        let valid_full = r#"{
            "challenge_module": "Challenge",
            "solution_module": "Solution",
            "theorem_names": ["swarm_verify_guard"],
            "definition_names": [],
            "permitted_axioms": ["propext", "Classical.choice", "Quot.sound"]
        }"#;
        let audit = validate_comparator_json(valid_full).expect("valid comparator.json must pass");
        assert_eq!(audit.theorem_names, vec!["swarm_verify_guard"]);
        assert!(audit.definition_names.is_empty());
        assert_eq!(
            audit.permitted_axioms,
            Some(vec![
                "propext".to_string(),
                "Classical.choice".to_string(),
                "Quot.sound".to_string()
            ])
        );

        let valid_subset = r#"{
            "theorem_names": ["thmA"],
            "definition_names": [],
            "permitted_axioms": ["propext"]
        }"#;
        assert!(validate_comparator_json(valid_subset).is_ok());

        let valid_empty_axioms = r#"{
            "theorem_names": ["thmA"],
            "permitted_axioms": []
        }"#;
        assert!(validate_comparator_json(valid_empty_axioms).is_ok());

        // Exploit: non-empty `definition_names` (bounty-hunter trivialAllModel swap)
        let def_swap = r#"{
            "theorem_names": ["thmA"],
            "definition_names": ["trivialAllModel"]
        }"#;
        assert!(matches!(
            validate_comparator_json(def_swap),
            Err(SpecWallError::NonEmptyDefinitionNames { .. })
        ));

        // Exploit: empty `theorem_names`
        let empty_thms = r#"{"theorem_names": [], "definition_names": []}"#;
        assert!(matches!(
            validate_comparator_json(empty_thms),
            Err(SpecWallError::EmptyTheoremNames)
        ));

        // Exploit: forbidden axioms `sorryAx`, `Lean.ofReduceBool`, `Lean.trustCompiler`
        for forbidden in ["sorryAx", "Lean.ofReduceBool", "Lean.trustCompiler"] {
            let bad = format!(
                r#"{{"theorem_names":["t"],"definition_names":[],"permitted_axioms":["propext","{forbidden}"]}}"#
            );
            assert!(
                matches!(
                    validate_comparator_json(&bad),
                    Err(SpecWallError::ForbiddenAxiom { .. })
                ),
                "expected ForbiddenAxiom for {forbidden}"
            );
        }

        // Exploit: custom/unpermitted axiom
        let custom_ax =
            r#"{"theorem_names":["t"],"definition_names":[],"permitted_axioms":["MyCustomAx"]}"#;
        assert!(matches!(
            validate_comparator_json(custom_ax),
            Err(SpecWallError::UnpermittedAxiom { .. })
        ));

        // Oversized payload > 256 KiB
        let oversized = format!(
            r#"{{"theorem_names":["{}"],"definition_names":[]}}"#,
            "a".repeat(MAX_COMPARATOR_JSON_BYTES + 1)
        );
        assert!(matches!(
            validate_comparator_json(&oversized),
            Err(SpecWallError::InputTooLarge { .. })
        ));
    }

    #[test]
    fn audit_spec_wall_passes_clean_spec_and_ignores_docstring_prose() {
        let stmt = r#"
import Mathlib.Data.Nat.Basic

/--
This specification has zero sorry, zero axiom, no native_decide,
and does NOT use ContDiff ℝ ⊤ or bare ∫.
-/
def statementProp (n : ℕ) [NeZero n] : Prop :=
  -- Another comment mentioning sorry and @[csimp] safely
  ∀ k : ℕ, 0 < n → k < n + 1
"#;
        let witness = r#"
import TargetStatement

def nonvac : NonVacuityCert statementProp := ⟨1, Nat.zero_lt_one⟩

theorem check4_nontrivial : True := by
  fail_if_success simp
  trivial
"#;
        let report = audit_spec_wall(stmt, Some(witness));
        assert!(
            report.passed,
            "expected pass, got findings: {:?}",
            report.findings
        );
        assert_eq!(report.error_count, 0);
        assert_eq!(report.warning_count, 0);
        assert!(report.has_check4_probe);
        assert!(!report.has_boundary_cert);
        assert!(report.findings.is_empty());
    }

    #[test]
    fn audit_spec_wall_rejects_contdiff_top_and_allows_contdiff_infty() {
        let bad_contdiff = r#"
import Mathlib.Analysis.Calculus.ContDiff.Basic
def statementProp (f : ℝ → ℝ) : Prop := ContDiff ℝ ⊤ f
"#;
        let report_bad = audit_spec_wall(bad_contdiff, None);
        assert!(!report_bad.passed);
        assert!(report_bad
            .findings
            .iter()
            .any(|f| f.severity == Severity::Error && f.code == "contdiff_analytic_top"));

        let bad_contdiff_on = r#"
import Mathlib.Analysis.Calculus.ContDiff.Basic
def statementProp (f : ℝ → ℝ) (s : Set ℝ) : Prop := ContDiffOn ℝ (⊤ : WithTop ℕ∞) f s
"#;
        let report_bad_on = audit_spec_wall(bad_contdiff_on, None);
        assert!(!report_bad_on.passed);
        assert!(report_bad_on
            .findings
            .iter()
            .any(|f| f.severity == Severity::Error && f.code == "contdiff_analytic_top"));

        let good_contdiff = r#"
import Mathlib.Analysis.Calculus.ContDiff.Basic
def statementProp (f : ℝ → ℝ) : Prop := ContDiff ℝ ∞ f ∧ ContDiffOn ℝ ∞ f Set.univ
"#;
        let report_good = audit_spec_wall(good_contdiff, None);
        assert!(report_good.passed, "{:?}", report_good.findings);
        assert!(report_good.findings.is_empty());
    }

    #[test]
    fn audit_spec_wall_enforces_bochner_integrability_and_forbidden_tokens() {
        let bare_bochner = r#"
import Mathlib.MeasureTheory.Integral.Bochner.Basic
def statementProp (u : ℝ → ℝ) : Prop := ∫ x, u x ≤ 1
"#;
        let r_bare = audit_spec_wall(bare_bochner, None);
        assert!(!r_bare.passed);
        assert!(r_bare
            .findings
            .iter()
            .any(|f| f.severity == Severity::Error && f.code == "bochner_integral_without_guard"));

        let guarded_bochner = r#"
import Mathlib.MeasureTheory.Integral.Bochner.Basic
def statementProp (u : ℝ → ℝ) (hu : MemLp u 2 volume) : Prop := ∫ x, u x ≤ 1
"#;
        let r_guarded = audit_spec_wall(guarded_bochner, None);
        assert!(r_guarded.passed, "{:?}", r_guarded.findings);

        for (code, snippet) in [
            ("unsound_sorry", "def statementProp : Prop := sorry"),
            (
                "unsound_axiom",
                "axiom cheat : False\ndef statementProp : Prop := cheat",
            ),
            (
                "unsound_native_decide",
                "def statementProp : Prop := by native_decide",
            ),
            (
                "unsound_csimp",
                "@[csimp] theorem f : True := trivial\ndef statementProp : Prop := True",
            ),
            (
                "unsound_implemented_by",
                "@[implemented_by id] def g := 1\ndef statementProp : Prop := True",
            ),
        ] {
            let rep = audit_spec_wall(snippet, None);
            assert!(!rep.passed, "expected failure for {code}");
            assert!(
                rep.findings
                    .iter()
                    .any(|f| f.severity == Severity::Error && f.code == code),
                "expected {code}, got {:?}",
                rep.findings
            );
        }
    }

    #[test]
    fn audit_spec_wall_warns_only_on_exact_umbrella_mathlib_import() {
        let umbrella = "import Mathlib\ndef statementProp : Prop := True\n";
        let r_umbrella = audit_spec_wall(umbrella, None);
        assert!(r_umbrella.passed);
        assert_eq!(r_umbrella.warning_count, 1);
        assert_eq!(r_umbrella.findings[0].severity, Severity::Warning);
        assert_eq!(r_umbrella.findings[0].code, "umbrella_mathlib_import");

        let targeted = "import Mathlib.Data.Nat.Basic\ndef statementProp : Prop := True\n";
        let r_targeted = audit_spec_wall(targeted, None);
        assert!(r_targeted.passed);
        assert!(r_targeted.findings.is_empty());
    }

    #[test]
    fn audit_spec_wall_rejects_degenerate_boundary_cert_and_p_fun_true_gaming() {
        let stmt = "import Mathlib.Data.Nat.Basic\ndef statementProp : Prop := 1 + 1 = 2\n";

        // 1. Direct `BoundaryFailureCert (fun _ => True)`
        let direct_gaming = r#"
def w : NonVacuityCert statementProp := rfl
def b : BoundaryFailureCert (fun _ => True) := trivial
example : True := by fail_if_success simp
"#;
        let r1 = audit_spec_wall(stmt, Some(direct_gaming));
        assert!(!r1.passed);
        assert!(r1.has_boundary_cert);
        assert!(r1.has_check4_probe);
        assert!(r1
            .findings
            .iter()
            .any(|f| f.severity == Severity::Error && f.code == "degenerate_boundary_cert"));

        // 2. Indirect `P := fun _ => True` alias gaming
        let alias_gaming = r#"
def P := fun _ => True
theorem w : NonVacuityCert statementProp := rfl
theorem b : BoundaryFailureCert P := trivial
example : True := by fail_if_success norm_num
"#;
        let r2 = audit_spec_wall(stmt, Some(alias_gaming));
        assert!(!r2.passed);
        assert!(r2.has_boundary_cert);
        assert!(r2
            .findings
            .iter()
            .any(|f| f.severity == Severity::Error && f.code == "degenerate_boundary_cert"));

        // 3. Valid non-degenerate `BoundaryFailureCert` + missing Check #4 probe warns but passes
        let valid_no_probe = r#"
theorem w : NonVacuityCert statementProp := rfl
theorem b : BoundaryFailureCert (fun x : ℕ => 0 < x) := trivial
"#;
        let r3 = audit_spec_wall(stmt, Some(valid_no_probe));
        assert!(r3.passed, "{:?}", r3.findings);
        assert!(r3.has_boundary_cert);
        assert!(!r3.has_check4_probe);
        assert!(r3
            .findings
            .iter()
            .any(|f| f.severity == Severity::Warning && f.code == "missing_check4_probe"));

        // 4. Probe-only witness file without concrete witness fails
        let probe_only = r#"
example : True := by
  fail_if_success aesop
  trivial
"#;
        let r4 = audit_spec_wall(stmt, Some(probe_only));
        assert!(!r4.passed);
        assert!(r4.has_check4_probe);
        assert!(r4
            .findings
            .iter()
            .any(|f| f.severity == Severity::Error && f.code == "missing_concrete_witness"));
    }

    #[test]
    fn generate_spec_mutations_produces_all_8_classes_and_ignores_comments() {
        let stmt = r#"
import Mathlib.Analysis.Calculus.ContDiff.Basic

-- Comment trap: 0 < ν ContDiff ℝ ∞ MemLp u 2 volume [NeZero n] ∀ x, x - 1 > 0
def statementProp (n : ℕ) [NeZero n] (ν : ℝ) (u : ℝ → ℝ)
    (hν : 0 < ν) (hu : MemLp u 2 volume) : Prop :=
  ∀ (t : ℝ), t > 0 → ContDiff ℝ ∞ u ∧ ∫ x, (u x - 1) ^ 2 ≤ ν
"#;
        let mutants = generate_spec_mutations(stmt);
        assert!(!mutants.is_empty());
        assert!(mutants.len() <= MAX_SPEC_MUTANTS);

        let kinds: HashSet<&str> = mutants.iter().map(|m| m.mutation_kind.as_str()).collect();
        for expected_kind in [
            "drop_memlp_guard",
            "weaken_strict_positivity",
            "analytic_top_trap",
            "flip_pde_or_algebra_sign",
            "drop_nezero_instance",
            "swap_universal_to_existential",
            "weaken_gt_to_ge",
            "inject_true_conclusion",
        ] {
            assert!(
                kinds.contains(expected_kind),
                "missing mutation class `{expected_kind}`; got {kinds:?}"
            );
        }

        // Verify comment line was NEVER mutated in any mutant
        let comment_line =
            "-- Comment trap: 0 < ν ContDiff ℝ ∞ MemLp u 2 volume [NeZero n] ∀ x, x - 1 > 0";
        for m in &mutants {
            assert_ne!(m.mutated_source, stmt);
            assert!(
                m.mutated_source.contains(comment_line),
                "mutant {} altered comment line!\n{}",
                m.id,
                m.mutated_source
            );
        }

        // Verify `drop_memlp_guard` and `analytic_top_trap` trigger SpecWall errors!
        let drop_memlp = mutants
            .iter()
            .find(|m| m.mutation_kind == "drop_memlp_guard")
            .expect("drop_memlp_guard");
        assert!(!drop_memlp
            .mutated_source
            .contains("(hu : MemLp u 2 volume)"));
        let r_memlp = audit_spec_wall(&drop_memlp.mutated_source, None);
        assert!(!r_memlp.passed);
        assert!(r_memlp
            .findings
            .iter()
            .any(|f| f.code == "bochner_integral_without_guard"));

        let top_trap = mutants
            .iter()
            .find(|m| m.mutation_kind == "analytic_top_trap")
            .expect("analytic_top_trap");
        let r_top = audit_spec_wall(&top_trap.mutated_source, None);
        assert!(!r_top.passed);
        assert!(r_top
            .findings
            .iter()
            .any(|f| f.code == "contdiff_analytic_top"));

        // Verify `weaken_strict_positivity`, `flip_pde_or_algebra_sign`, `drop_nezero_instance`,
        // `swap_universal_to_existential`, `weaken_gt_to_ge`, `inject_true_conclusion` effects:
        let weak_pos = mutants
            .iter()
            .find(|m| m.mutation_kind == "weaken_strict_positivity")
            .expect("weaken_strict_positivity");
        assert!(weak_pos.mutated_source.contains("0 ≤ ν"));

        let sign_flip = mutants
            .iter()
            .find(|m| m.mutation_kind == "flip_pde_or_algebra_sign")
            .expect("flip_pde_or_algebra_sign");
        assert!(sign_flip.mutated_source.contains("(u x + 1)"));

        let drop_nz = mutants
            .iter()
            .find(|m| m.mutation_kind == "drop_nezero_instance")
            .expect("drop_nezero_instance");
        assert!(drop_nz
            .mutated_source
            .contains("def statementProp (n : ℕ) (ν : ℝ)"));

        let swap_q = mutants
            .iter()
            .find(|m| m.mutation_kind == "swap_universal_to_existential")
            .expect("swap_universal_to_existential");
        assert!(swap_q.mutated_source.contains("∃ (t : ℝ),"));

        let gt_ge = mutants
            .iter()
            .find(|m| m.mutation_kind == "weaken_gt_to_ge")
            .expect("weaken_gt_to_ge");
        assert!(gt_ge.mutated_source.contains("t ≥ 0"));

        let true_inj = mutants
            .iter()
            .find(|m| m.mutation_kind == "inject_true_conclusion")
            .expect("inject_true_conclusion");
        assert!(true_inj.mutated_source.ends_with(": Prop := True\n"));
    }

    #[test]
    fn generate_spec_mutations_handles_arrow_memlp_and_contdiff_on_and_extra_exploits() {
        let arrow_stmt = "def statementProp : Prop := ∀ u, MemLp u 2 volume → ContDiffOn ℝ ∞ u Set.univ ∧ ∫ x, u x ≤ 1\n";
        let arrow_muts = generate_spec_mutations(arrow_stmt);
        let dropped = arrow_muts
            .iter()
            .find(|m| m.mutation_kind == "drop_memlp_guard")
            .expect("drop_memlp_guard on arrow hypothesis");
        assert!(!dropped.mutated_source.contains("MemLp"));
        assert!(!audit_spec_wall(&dropped.mutated_source, None).passed);

        let top_on = arrow_muts
            .iter()
            .find(|m| m.mutation_kind == "analytic_top_trap")
            .expect("analytic_top_trap on ContDiffOn");
        assert!(top_on.mutated_source.contains("ContDiffOn ℝ ⊤"));
        assert!(!audit_spec_wall(&top_on.mutated_source, None).passed);

        // Guillemet-obfuscated `«sorry»` must still be caught by comment-aware lexer
        let guillemet_sorry = "def statementProp : Prop := «sorry»\n";
        let rep = audit_spec_wall(guillemet_sorry, None);
        assert!(!rep.passed);
        assert!(rep.findings.iter().any(|f| f.code == "unsound_sorry"));

        // Multi-binder degenerate BoundaryFailureCert must be caught
        let multi_binder_cert = r#"
theorem w : NonVacuityCert statementProp := rfl
theorem b : BoundaryFailureCert (fun (x : ℝ) (_ : 0 ≤ x) => True) := trivial
example : True := by fail_if_success grind
"#;
        let cert_rep = audit_spec_wall(
            "def statementProp : Prop := 1 = 1\n",
            Some(multi_binder_cert),
        );
        assert!(!cert_rep.passed);
        assert!(cert_rep
            .findings
            .iter()
            .any(|f| f.code == "degenerate_boundary_cert"));
        assert!(cert_rep.has_check4_probe);
    }

    #[test]
    fn generate_spec_mutations_respects_16_mutant_cap() {
        let many_ops = format!(
            "def statementProp (ν : ℝ) : Prop := {}",
            (0..30)
                .map(|i| format!("(0 < ν ∧ ν > 0 ∧ x{i} - 1 = 0)"))
                .collect::<Vec<_>>()
                .join(" ∧ ")
        );
        let mutants = generate_spec_mutations(&many_ops);
        assert!(mutants.len() <= MAX_SPEC_MUTANTS);
        assert!(mutants
            .iter()
            .any(|m| m.mutation_kind == "inject_true_conclusion"));
    }

    #[test]
    fn bug1_contdiff_smooth_enat_passes_and_all_analytic_traps_fail() {
        // Positive: `(⊤ : ℕ∞)` / `(⊤ : ENat)` is smooth C^∞ (NOT real-analytic C^ω) -> zero errors, zero warnings
        for smooth in [
            "def statementProp (f : ℝ → ℝ) : Prop := ContDiff ℝ (⊤ : ℕ∞) f",
            "def statementProp (f : ℝ → ℝ) (s : Set ℝ) : Prop := ContDiffOn ℝ (⊤ : ℕ∞) f s",
            "def statementProp (f : ℝ → ℝ) (x : ℝ) : Prop := ContDiffAt ℝ (⊤ : ℕ∞) f x",
            "def statementProp (f : ℝ → ℝ) (s : Set ℝ) (x : ℝ) : Prop := ContDiffWithinAt ℝ (⊤ : ℕ∞) f s x",
            "def statementProp (f : ℝ → ℝ) : Prop := ContDiff ℝ (⊤ : ENat) f",
            "def statementProp (f : ℝ → ℝ) : Prop := ContDiff ℝ (OrderTop.top : ℕ∞) f",
            "def statementProp (f : ℝ → ℝ) : Prop := ContDiff (n := (⊤ : ℕ∞)) ℝ f",
            "def statementProp (f : ℝ → ℝ) : Prop := ContDiff ℝ ((⊤ : ℕ∞) : WithTop ℕ∞) f",
            "def statementProp (ω : ℝ → ℝ) : Prop := ContDiff ℝ ∞ ω",
        ] {
            let rep = audit_spec_wall(smooth, None);
            assert!(
                rep.passed && rep.findings.is_empty(),
                "expected clean pass for `{smooth}`, got {:?}",
                rep.findings
            );
        }

        // Negative: ALL real-analytic C^ω traps must fail with `contdiff_analytic_top`
        for analytic in [
            "def statementProp (f : ℝ → ℝ) : Prop := ContDiff ℝ ⊤ f",
            "def statementProp (f : ℝ → ℝ) (s : Set ℝ) : Prop := ContDiffOn ℝ ⊤ f s",
            "def statementProp (f : ℝ → ℝ) (x : ℝ) : Prop := ContDiffAt ℝ ⊤ f x",
            "def statementProp (f : ℝ → ℝ) : Prop := ContDiff ℝ (⊤ : WithTop ℕ∞) f",
            "def statementProp (f : ℝ → ℝ) : Prop := ContDiff (n := ⊤) ℝ f",
            "def statementProp (f : ℝ → ℝ) : Prop := ContDiff (n := (⊤ : WithTop ℕ∞)) ℝ f",
            "def statementProp (f : ℝ → ℝ) : Prop := ContDiff ℝ (n := ⊤) f",
            "def statementProp (f : ℝ → ℝ) : Prop := ContDiff (𝕜 := ℝ) ⊤ f",
            "def statementProp (f : ℝ → ℝ) : Prop := ContDiff ℝ ((⊤)) f",
            "def statementProp (f : ℝ → ℝ) : Prop := ContDiff ℝ ω f",
            "def statementProp (f : ℝ → ℝ) : Prop := ContDiff (n := ω) ℝ f",
            "def statementProp (f : ℝ → ℝ) : Prop := ContDiff ℝ OrderTop.top f",
            "def statementProp (f : ℝ → ℝ) : Prop := ContDiff ℝ (OrderTop.top : WithTop ℕ∞) f",
            "def statementProp (f : ℝ → ℝ) : Prop := ContDiff ℝ WithTop.top f",
        ] {
            let rep = audit_spec_wall(analytic, None);
            assert!(
                !rep.passed
                    && rep
                        .findings
                        .iter()
                        .any(|f| f.severity == Severity::Error && f.code == "contdiff_analytic_top"),
                "expected contdiff_analytic_top error for `{analytic}`, got {:?}",
                rep.findings
            );
        }
    }

    #[test]
    fn bug2_bochner_guard_is_declaration_scoped_and_count_aware() {
        // Exploit: unrelated Integrable / MemLp in another declaration MUST NOT suppress unguarded ∫
        let cross_decl_bypass = r#"
import Mathlib.MeasureTheory.Integral.Bochner.Basic
def unrelatedGuard (u : ℝ → ℝ) : Prop := MeasureTheory.Integrable u volume
def statementProp (v : ℝ → ℝ) : Prop := ∫ x, v x ≤ 1
"#;
        let rep = audit_spec_wall(cross_decl_bypass, None);
        assert!(!rep.passed, "file-global Integrable bypass must fail");
        assert!(rep.findings.iter().any(|f| {
            f.severity == Severity::Error
                && f.code == "bochner_integral_without_guard"
                && f.line == Some(4)
        }));

        // Positive: declaration-local guard (MeasureTheory.Integrable / HasFiniteIntegral) passes cleanly
        let local_guarded = r#"
import Mathlib.MeasureTheory.Integral.Bochner.Basic
def statementProp (u : ℝ → ℝ) (h : MeasureTheory.Integrable u volume) : Prop := ∫ x, u x ≤ 1
"#;
        let rep_ok = audit_spec_wall(local_guarded, None);
        assert!(
            rep_ok.passed && rep_ok.findings.is_empty(),
            "{:?}",
            rep_ok.findings
        );

        let finite_int_guarded = r#"
import Mathlib.MeasureTheory.Integral.Bochner.Basic
def statementProp (u : ℝ → ℝ) (h : HasFiniteIntegral u volume) : Prop := ∫ x, u x ≤ 1
"#;
        let rep_fin = audit_spec_wall(finite_int_guarded, None);
        assert!(
            rep_fin.passed && rep_fin.findings.is_empty(),
            "{:?}",
            rep_fin.findings
        );

        // Positive: Lebesgue lintegral `∫⁻` does not require a Bochner guard
        let lintegral = "def statementProp (u : ℝ → ENNReal) : Prop := ∫⁻ x, u x ≤ 1\n";
        let rep_lin = audit_spec_wall(lintegral, None);
        assert!(
            rep_lin.passed && rep_lin.findings.is_empty(),
            "{:?}",
            rep_lin.findings
        );

        // Calibrated behavior: declaration with integrability guard and multiple `∫` passes cleanly
        // without the removed 100%-FP `bochner_integral_guard_count_mismatch` warning.
        let two_int_one_guard = r#"
def statementProp (u v : ℝ → ℝ) (hu : Integrable u volume) : Prop :=
  (∫ x, u x) + (∫ x, v x) ≤ 1
"#;
        let rep_one_guard = audit_spec_wall(two_int_one_guard, None);
        assert!(
            rep_one_guard.passed && rep_one_guard.findings.is_empty(),
            "calibrated Bochner check should not emit guard-count-mismatch warning, got {:?}",
            rep_one_guard.findings
        );

        let two_int_two_guards = r#"
def statementProp (u v : ℝ → ℝ) (hu : Integrable u volume) (hv : Integrable v volume) : Prop :=
  (∫ x, u x) + (∫ x, v x) ≤ 1
"#;
        let rep_two_ok = audit_spec_wall(two_int_two_guards, None);
        assert!(
            rep_two_ok.passed && rep_two_ok.findings.is_empty(),
            "{:?}",
            rep_two_ok.findings
        );
    }

    #[test]
    fn bug3_rejects_tautological_certs_and_unlinked_dummy_witness() {
        let stmt = r#"
def MyDomainPred (n : ℕ) : Prop := 0 < n
def statementProp : Prop := ∀ n, MyDomainPred n → n ≠ 0
"#;
        for taut_pred in [
            "(fun _ => 0 = 0)",
            "(fun _ => True ∧ True)",
            "(fun _ => ¬ False)",
            "(fun _ => Not False)",
            "(fun _ => rfl)",
            "(fun x : ℕ => x = x)",
            "(fun x : ℕ => (x + 1) = (x + 1))",
            "(fun _ => (0 = 0) ∧ ¬ False)",
            "fun _ => 0 = 0",
        ] {
            let wit = format!(
                "theorem w : NonVacuityCert statementProp := trivial\n\
                 theorem b : BoundaryFailureCert {taut_pred} := trivial\n\
                 example : True := by fail_if_success simp; trivial\n"
            );
            let rep = audit_spec_wall(stmt, Some(&wit));
            assert!(
                !rep.passed
                    && rep
                        .findings
                        .iter()
                        .any(|f| f.severity == Severity::Error
                            && f.code == "degenerate_boundary_cert"),
                "expected degenerate_boundary_cert for `{taut_pred}`, got {:?}",
                rep.findings
            );
        }

        // Alias tautology (`def Q (x : ℕ) : Prop := x = x`)
        let alias_taut = r#"
def Q (x : ℕ) : Prop := x = x
theorem w : NonVacuityCert statementProp := trivial
theorem b : BoundaryFailureCert Q := trivial
example : True := by fail_if_success simp; trivial
"#;
        let rep_alias = audit_spec_wall(stmt, Some(alias_taut));
        assert!(!rep_alias.passed);
        assert!(rep_alias
            .findings
            .iter()
            .any(|f| f.severity == Severity::Error && f.code == "degenerate_boundary_cert"));

        // Exploit: dummy witness unlinked to statementProp / TargetStatement / statement idents
        for dummy_wit in [
            "def dummy : Nat := 0\nexample : True := by fail_if_success simp; trivial\n",
            "import TargetStatement\ndef dummy : Nat := 0\nexample : True := by fail_if_success simp; trivial\n",
            "def statementProp : Nat := 0\nexample : True := by fail_if_success simp; trivial\n",
        ] {
            let rep = audit_spec_wall(stmt, Some(dummy_wit));
            assert!(
                !rep.passed
                    && rep
                        .findings
                        .iter()
                        .any(|f| f.severity == Severity::Error && f.code == "unlinked_witness"),
                "expected unlinked_witness for `{dummy_wit}`, got {:?}",
                rep.findings
            );
        }

        // Positive: witness referencing a statement-defined identifier (`MyDomainPred`) passes
        let linked_by_stmt_ident = r#"
import TargetStatement
example : ∃ n : ℕ, MyDomainPred n := ⟨1, Nat.zero_lt_one⟩
example : True := by fail_if_success simp; trivial
"#;
        let rep_linked = audit_spec_wall(stmt, Some(linked_by_stmt_ident));
        assert!(
            rep_linked.passed && rep_linked.findings.is_empty(),
            "{:?}",
            rep_linked.findings
        );
    }

    #[test]
    fn bug4_comparator_json_rejects_nanoda_off_camelcase_and_missing_axioms() {
        let base_ok = r#"{
            "theorem_names": ["swarm_verify_guard"],
            "definition_names": [],
            "permitted_axioms": ["propext", "Classical.choice", "Quot.sound"],
            "enable_nanoda": true
        }"#;
        assert!(validate_comparator_json(base_ok).is_ok());

        for bad_payload in [
            r#"{"theorem_names":["t"],"definition_names":[],"permitted_axioms":["propext"],"enable_nanoda":false}"#,
            r#"{"theorem_names":["t"],"definition_names":[],"permitted_axioms":["propext"],"enableNanoda":false}"#,
            r#"{"theorem_names":["t"],"definition_names":[],"permitted_axioms":["propext"],"allowSorry":true}"#,
            r#"{"theorem_names":["t"],"definition_names":[],"permitted_axioms":["propext"],"allowSorry":false}"#,
            r#"{"theorem_names":["t"],"definition_names":[],"permitted_axioms":["propext"],"enableSorry":true}"#,
            r#"{"theorem_names":["t"],"definition_names":[],"permitted_axioms":["propext"],"allow_sorry":true}"#,
            r#"{"theorem_names":["t"],"definition_names":[],"permitted_axioms":["propext"],"enable_sorry":true}"#,
            r#"{"theorem_names":["t"],"definition_names":[],"permitted_axioms":["propext"],"sorry":true}"#,
            r#"{"theorem_names":["t"],"definition_names":[],"permittedAxioms":["propext"]}"#,
            r#"{"theorem_names":["t"],"definition_names":[]}"#,
            r#"{"theorem_names":["t"],"definition_names":[],"permitted_axioms":null}"#,
            r#"{"theorem_names":["t"],"definitionNames":[],"permitted_axioms":[]}"#,
        ] {
            assert!(
                matches!(
                    validate_comparator_json(bad_payload),
                    Err(SpecWallError::InvalidEntry { .. })
                ),
                "expected InvalidEntry for `{bad_payload}`, got {:?}",
                validate_comparator_json(bad_payload)
            );
        }
    }

    #[test]
    fn bug5_rejects_opaque_and_partial_def_while_allowing_partial_fixpoint() {
        for bad in [
            "opaque secret : Nat\ndef statementProp : Prop := secret = 0\n",
            "partial def loop (n : Nat) : Nat := loop (n + 1)\ndef statementProp : Prop := loop 0 = 0\n",
            "partial instance : Inhabited Nat := ⟨0⟩\ndef statementProp : Prop := True\n",
            "«partial» def f : Nat := 0\ndef statementProp : Prop := True\n",
            "«opaque» x : Nat\ndef statementProp : Prop := True\n",
        ] {
            let rep = audit_spec_wall(bad, None);
            assert!(
                !rep.passed
                    && rep.findings.iter().any(|f| {
                        f.severity == Severity::Error && f.code == "forbidden_opaque_or_partial"
                    }),
                "expected forbidden_opaque_or_partial for `{bad}`, got {:?}",
                rep.findings
            );
        }

        // Positive: Policy v7 Aeneas kernel-checked `partial_fixpoint` + `termination_by`/`decreasing_by` MUST PASS!
        let aeneas_partial_fixpoint = r#"
import Aeneas
namespace protocol_math

def loop_step (n : U64) : Result U64 :=
  ok n
partial_fixpoint

def countdown (n : Nat) : Nat :=
  match n with
  | 0 => 0
  | k + 1 => countdown k
termination_by n
decreasing_by omega

end protocol_math

def statementProp : Prop := ∀ n : U64, protocol_math.loop_step n = ok n
"#;
        let rep_ok = audit_spec_wall(aeneas_partial_fixpoint, None);
        assert!(
            rep_ok.passed && rep_ok.findings.is_empty(),
            "Policy v7 partial_fixpoint must pass cleanly, got {:?}",
            rep_ok.findings
        );
    }

    #[test]
    fn calibration_comparator_never_masks_critical_errors_behind_nanoda_off() {
        // ElementaryPositivity.json pattern: BOTH `enable_nanoda: false` AND non-empty `definition_names`
        let elementary_positivity = r#"{
            "challenge_module": "Challenge",
            "solution_module": "Solution",
            "theorem_names": ["OAI.elementary_positivity"],
            "definition_names": ["OAI.witness"],
            "permitted_axioms": ["propext", "Classical.choice", "Quot.sound"],
            "enable_nanoda": false
        }"#;
        assert_eq!(
            validate_comparator_json(elementary_positivity),
            Err(SpecWallError::NonEmptyDefinitionNames {
                names: vec!["OAI.witness".to_string()],
            }),
            "NonEmptyDefinitionNames must NOT be masked behind enable_nanoda: false"
        );

        let all_findings = audit_comparator_json_findings(elementary_positivity);
        assert!(
            all_findings.iter().any(|f| {
                f.severity == Severity::Error && f.code == "comparator_non_empty_definition_names"
            }),
            "expected comparator_non_empty_definition_names, got {all_findings:?}"
        );
        assert!(
            all_findings
                .iter()
                .any(|f| f.severity == Severity::Error && f.code == "comparator_nanoda_disabled"),
            "expected comparator_nanoda_disabled alongside definition_names, got {all_findings:?}"
        );

        // Forbidden axiom + enable_nanoda: false -> ForbiddenAxiom NOT masked
        let nanoda_and_sorry_ax = r#"{
            "theorem_names": ["OAI.thm"],
            "definition_names": [],
            "permitted_axioms": ["propext", "sorryAx"],
            "enable_nanoda": false
        }"#;
        assert_eq!(
            validate_comparator_json(nanoda_and_sorry_ax),
            Err(SpecWallError::ForbiddenAxiom {
                axiom: "sorryAx".to_string(),
            })
        );
        let ax_findings = audit_comparator_json_findings(nanoda_and_sorry_ax);
        assert!(ax_findings
            .iter()
            .any(|f| f.code == "comparator_forbidden_axiom"));
        assert!(ax_findings
            .iter()
            .any(|f| f.code == "comparator_nanoda_disabled"));

        // Unpermitted axiom + enable_nanoda: false -> UnpermittedAxiom NOT masked
        let nanoda_and_custom_ax = r#"{
            "theorem_names": ["OAI.thm"],
            "definition_names": [],
            "permitted_axioms": ["CustomAx"],
            "enable_nanoda": false
        }"#;
        assert_eq!(
            validate_comparator_json(nanoda_and_custom_ax),
            Err(SpecWallError::UnpermittedAxiom {
                axiom: "CustomAx".to_string(),
            })
        );

        // Missing permitted_axioms + enable_nanoda: false -> permitted_axioms error NOT masked
        let nanoda_and_missing_ax = r#"{
            "theorem_names": ["OAI.thm"],
            "definition_names": [],
            "enable_nanoda": false
        }"#;
        assert!(matches!(
            validate_comparator_json(nanoda_and_missing_ax),
            Err(SpecWallError::InvalidEntry { ref field, .. }) if field == "permitted_axioms"
        ));

        // Empty theorem_names + enable_nanoda: false -> EmptyTheoremNames NOT masked
        let nanoda_and_empty_thms = r#"{
            "theorem_names": [],
            "definition_names": [],
            "permitted_axioms": ["propext"],
            "enable_nanoda": false
        }"#;
        assert_eq!(
            validate_comparator_json(nanoda_and_empty_thms),
            Err(SpecWallError::EmptyTheoremNames)
        );

        // allow_sorry: true + enable_nanoda: false -> allow_sorry NOT masked
        let nanoda_and_sorry = r#"{
            "theorem_names": ["OAI.thm"],
            "definition_names": [],
            "permitted_axioms": ["propext"],
            "allow_sorry": true,
            "enable_nanoda": false
        }"#;
        assert!(matches!(
            validate_comparator_json(nanoda_and_sorry),
            Err(SpecWallError::InvalidEntry { ref field, .. }) if field == "allow_sorry"
        ));

        // Positive: clean comparator.json produces zero findings
        let clean = r#"{
            "theorem_names": ["OAI.thm"],
            "definition_names": [],
            "permitted_axioms": ["propext", "Classical.choice", "Quot.sound"],
            "enable_nanoda": true
        }"#;
        assert!(validate_comparator_json(clean).is_ok());
        assert!(audit_comparator_json_findings(clean).is_empty());
    }

    #[test]
    fn calibration_bochner_guards_and_tactic_proof_body_skip() {
        // Positive: UniformIntegrable, MeasureTheory.UniformIntegrable, IntervalIntegrable accepted
        for guarded in [
            "def statementProp (f : ℕ → ℝ → ℝ) (hf : UniformIntegrable f 1 volume) : Prop := ∀ n, ∫ x, f n x ≤ 1\n",
            "def statementProp (f : ℕ → ℝ → ℝ) (hf : MeasureTheory.UniformIntegrable f 1 volume) : Prop := ∀ n, ∫ x, f n x ≤ 1\n",
            "def statementProp (f : ℝ → ℝ) (a b : ℝ) (hf : IntervalIntegrable f volume a b) : Prop := ∫ x in a..b, f x ≤ 1\n",
            "def statementProp (f : ℝ → ℝ) (a b : ℝ) (hf : MeasureTheory.IntervalIntegrable f volume a b) : Prop := ∫ x in a..b, f x ≤ 1\n",
        ] {
            let rep = audit_spec_wall(guarded, None);
            assert!(
                rep.passed && rep.findings.is_empty(),
                "expected clean pass for `{guarded}`, got {:?}",
                rep.findings
            );
        }

        // Positive: proved helper lemma (`SphericalField`/`HardSphere` pattern) with `∫` ONLY in `:= by` tactic body
        let proved_helper_lemma = r#"
import Mathlib.MeasureTheory.Integral.Bochner.Basic

lemma spherical_helper (f : ℝ → ℝ) (h : f = 0) : f 0 = 0 := by
  have h_int : ∫ x, f x = 0 := by simp [h]
  simp [h, h_int]

def statementProp (x : ℝ) : Prop := x = x
"#;
        let rep_helper = audit_spec_wall(proved_helper_lemma, None);
        assert!(
            rep_helper.passed && rep_helper.findings.is_empty(),
            "proved helper lemma tactic body should not false-positive, got {:?}",
            rep_helper.findings
        );

        // Negative: theorem statement signature (`EditApproximation`/`GaussianInformation` pattern) with unguarded `∫`
        // BEFORE `:= by` STILL triggers even if the tactic proof body mentions `Integrable`!
        let unguarded_thm_sig = r#"
import Mathlib.MeasureTheory.Integral.Bochner.Basic

theorem edit_approx (u : ℝ → ℝ) : ∫ x, u x ≤ 1 := by
  by_cases h : Integrable u volume
  · exact le_rfl
  · simp [h]
"#;
        let rep_thm = audit_spec_wall(unguarded_thm_sig, None);
        assert!(
            !rep_thm.passed
                && rep_thm.findings.iter().any(|f| {
                    f.severity == Severity::Error
                        && f.code == "bochner_integral_without_guard"
                        && f.line == Some(4)
                }),
            "unguarded theorem statement signature must fail, got {:?}",
            rep_thm.findings
        );

        // Negative: adversarial `let _ := by trivial` inside `def statementProp` MUST NOT bypass Bochner scan
        let adversarial_let_by = r#"
import Mathlib.MeasureTheory.Integral.Bochner.Basic

def statementProp (u : ℝ → ℝ) : Prop :=
  let _ : True := by trivial
  ∫ x, u x ≤ 1
"#;
        let rep_adv = audit_spec_wall(adversarial_let_by, None);
        assert!(
            !rep_adv.passed
                && rep_adv.findings.iter().any(|f| {
                    f.severity == Severity::Error && f.code == "bochner_integral_without_guard"
                }),
            "adversarial let-by inside def statementProp must still fail, got {:?}",
            rep_adv.findings
        );
    }

    #[test]
    fn calibration_metaprogramming_escape_flags_run_cmd_and_modify_env() {
        for bad in [
            "run_cmd Lean.modifyEnv (fun env => env)\ndef statementProp : Prop := True\n",
            "run_cmd pure ()\ndef statementProp : Prop := True\n",
            "def sneak : Lean.CoreM Unit := Lean.modifyEnv id\ndef statementProp : Prop := True\n",
            "«run_cmd» pure ()\ndef statementProp : Prop := True\n",
        ] {
            let rep = audit_spec_wall(bad, None);
            assert!(
                !rep.passed
                    && rep.findings.iter().any(|f| {
                        f.severity == Severity::Error && f.code == "metaprogramming_escape"
                    }),
                "expected metaprogramming_escape error for `{bad}`, got {:?}",
                rep.findings
            );
        }

        // Positive: comment-only and string-literal mentions of `run_cmd` / `Lean.modifyEnv` MUST NOT be flagged
        let safe_prose = r#"
import Mathlib.Data.Nat.Basic

/-- Documentation note: do not use `run_cmd` or `Lean.modifyEnv` in statements. -/
-- Line comment: run_cmd Lean.modifyEnv
def label : String := "run_cmd Lean.modifyEnv"
def my_run_cmd_helper : Nat := 0
def statementProp : Prop := my_run_cmd_helper = 0
"#;
        let rep_ok = audit_spec_wall(safe_prose, None);
        assert!(
            rep_ok.passed && rep_ok.findings.is_empty(),
            "comment/string-only run_cmd must pass cleanly, got {:?}",
            rep_ok.findings
        );
    }

    #[test]
    fn bh06_tactic_mode_def_bochner_integral_is_still_flagged() {
        for exploit in [
            "noncomputable def bad (u : ℝ → ℝ) : ℝ := by exact ∫ x, (u x)^2\n",
            "noncomputable abbrev bad2 (u : ℝ → ℝ) : ℝ := by exact ∫ x, (u x)^2\n",
            "noncomputable instance bad3 (u : ℝ → ℝ) : Inhabited ℝ := by exact ⟨∫ x, (u x)^2⟩\n",
        ] {
            let rep = audit_spec_wall(exploit, None);
            assert!(
                !rep.passed
                    && rep.findings.iter().any(|f| {
                        f.severity == Severity::Error
                            && f.code == "bochner_integral_without_guard"
                            && f.line == Some(1)
                    }),
                "BH-06: tactic-mode def/abbrev/instance must trigger bochner_integral_without_guard for `{exploit}`, got {:?}",
                rep.findings
            );
        }

        // Positive: proof-body `∫` inside `lemma ... := by ...` is still skipped
        let helper_lemma = "lemma helper (f : ℝ → ℝ) : True := by have _ := ∫ x, f x; trivial\n";
        let rep_lemma = audit_spec_wall(helper_lemma, None);
        assert!(
            rep_lemma.passed && rep_lemma.findings.is_empty(),
            "lemma tactic proof body should still skip proof-body Bochner integral, got {:?}",
            rep_lemma.findings
        );
    }

    #[test]
    fn bh_sg_01_term_mode_where_and_equation_compiler_bochner_bypasses_are_blocked() {
        let exploits = [
            // Term-mode `:=` hiding an unused Integrable reference
            "theorem bad_term (f : ℝ → ℝ) : ∫ x, f x = 0 := let _ := @MeasureTheory.Integrable; rfl\n",
            // `where`-clause hiding Integrable in local helper
            "theorem bad_where (f : ℝ → ℝ) : ∫ x, f x = 0 := h\n  where h : True := by let _ := @MeasureTheory.Integrable; trivial\n",
            // Equation-compiler `|` arms hiding Integrable in match arm body
            "theorem bad_eq_compiler (f : ℝ → ℝ) : Nat → ∫ x, f x = 0\n  | _ => let _ := @MeasureTheory.Integrable; rfl\n",
            // `match` inside statement type must NOT truncate before `∫`, while top-level `:=` still excludes proof-body `Integrable`
            "theorem bad_match_in_type (n : Nat) (f : ℝ → ℝ) : match n with | 0 => True | _ => ∫ x, f x = 0 := let _ := @MeasureTheory.Integrable; trivial\n",
            // `example` term-mode bypass
            "example (f : ℝ → ℝ) : ∫ x, f x = 0 := let _ := @MeasureTheory.Integrable; rfl\n",
        ];
        for exploit in exploits {
            let rep = audit_spec_wall(exploit, None);
            assert!(
                !rep.passed
                    && rep.findings.iter().any(|f| {
                        f.severity == Severity::Error && f.code == "bochner_integral_without_guard"
                    }),
                "BH-SG-01: expected bochner_integral_without_guard for `{exploit}`, got {:?}",
                rep.findings
            );
        }

        // Positive: boolean `||` in theorem signature MUST NOT truncate before an integrability guard
        let bool_or_guarded =
            "theorem ok_bool_or (a b : Bool) (f : ℝ → ℝ) : (a || b = true) → Integrable f volume → ∫ x, f x = 0 := rfl\n";
        let rep_or = audit_spec_wall(bool_or_guarded, None);
        assert!(
            rep_or.passed && rep_or.findings.is_empty(),
            "boolean `||` in signature must not truncate before Integrable guard, got {:?}",
            rep_or.findings
        );
    }

    #[test]
    fn bh_sg_02_spec_wall_covers_every_statement_forbidden_token_and_env_mutators() {
        for &tok in crate::lexer::STATEMENT_FORBIDDEN
            .iter()
            .chain(["Lean.modifyEnv", "Lean.addDecl"].iter())
        {
            let src = format!("{tok}\ndef statementProp : Prop := True\n");
            let rep = audit_spec_wall(&src, None);
            assert!(
                !rep.passed && rep.findings.iter().any(|f| f.severity == Severity::Error),
                "BH-SG-02: audit_spec_wall must reject STATEMENT_FORBIDDEN token `{tok}`, got {:?}",
                rep.findings
            );
        }

        // Spot-check specific metaprogramming & host IO escape codes
        for (src, expected_code) in [
            (
                "elab \"x\" : tactic => pure ()\ndef statementProp : Prop := True\n",
                "metaprogramming_escape",
            ),
            (
                "run_elab Lean.addDecl (by exact ())\ndef statementProp : Prop := True\n",
                "metaprogramming_escape",
            ),
            (
                "#eval 1 + 1\ndef statementProp : Prop := True\n",
                "metaprogramming_escape",
            ),
            (
                "macro \"m\" : term => `(1)\ndef statementProp : Prop := True\n",
                "metaprogramming_escape",
            ),
            (
                "initialize x : IO.Ref Nat ← IO.mkRef 0\ndef statementProp : Prop := True\n",
                "metaprogramming_escape",
            ),
            (
                "@[tactic Lean.Parser.Tactic.skip]\ndef myTac : Lean.Elab.Tactic.Tactic := fun _ => pure ()\ndef statementProp : Prop := True\n",
                "metaprogramming_escape",
            ),
            (
                "def p := System.Process.spawn\ndef statementProp : Prop := True\n",
                "host_io_escape",
            ),
            (
                "def f := IO.FS.readFile\ndef statementProp : Prop := True\n",
                "host_io_escape",
            ),
            (
                "def g := IO.currentDir\ndef statementProp : Prop := True\n",
                "host_io_escape",
            ),
            (
                "def e := IO.getEnv \"HOME\"\ndef statementProp : Prop := True\n",
                "host_io_escape",
            ),
        ] {
            let rep = audit_spec_wall(src, None);
            assert!(
                !rep.passed
                    && rep
                        .findings
                        .iter()
                        .any(|f| f.severity == Severity::Error && f.code == expected_code),
                "BH-SG-02: expected `{expected_code}` for `{src}`, got {:?}",
                rep.findings
            );
        }
    }

    #[test]
    fn s05_p1_02_abs_value_pattern_let_and_bare_integral_bochner_guard() {
        let exploits = [
            // ASCII `|0|` absolute value MUST NOT truncate theorem signature before `∫`:
            "theorem bad_abs (f : ℝ → ℝ) : |0| = 0 → ∫ x, f x = 0 := rfl\n",
            "theorem bad_abs_multiline (f : ℝ → ℝ) :\n  |0| = 0 → ∫ x, f x = 0 := rfl\n",
            "theorem bad_abs_eq_compiler (f : ℝ → ℝ) : |0| = 0 → Nat → ∫ x, f x = 0\n  | _ => let _ := @MeasureTheory.Integrable; rfl\n",
            // Pattern-matching `let` without `:=` MUST NOT consume the theorem's own `:=`
            // and leak proof-body `Integrable` into the signature:
            "theorem bad_let_pat (f : ℝ → ℝ) :\n    match 0 with | _ =>\n    let g : Nat → Nat | _ => 0\n    ∫ x, f x = g 0 :=\n  let _ := @MeasureTheory.Integrable; rfl\n",
            "theorem bad_let_pat_no_match (f : ℝ → ℝ) :\n    let g : Nat → Nat | _ => 0\n    ∫ x, f x = g 0 :=\n  let _ := @MeasureTheory.Integrable; rfl\n",
            // Bare `integral` and `MeasureTheory.integral` MUST trigger Bochner guard:
            "open MeasureTheory\ndef statementProp (u : ℝ → ℝ) : Prop := integral volume u ≤ 1\n",
            "def statementProp (u : ℝ → ℝ) : Prop := MeasureTheory.integral volume u ≤ 1\n",
        ];

        for exploit in exploits {
            let rep = audit_spec_wall(exploit, None);
            assert!(
                !rep.passed
                    && rep.findings.iter().any(|f| {
                        f.severity == Severity::Error && f.code == "bochner_integral_without_guard"
                    }),
                "S05-P1-02: expected bochner_integral_without_guard for:\n{exploit}\ngot: {:?}",
                rep.findings
            );
        }

        // Positive regressions: ASCII `|...|` before an `Integrable` hypothesis and guarded
        // bare `integral` MUST pass cleanly without false positives:
        for valid in [
            "theorem ok_abs_guarded (f : ℝ → ℝ) : ∫ x, |f x| ≤ 1 → Integrable f volume → True := fun _ _ => trivial\n",
            "open MeasureTheory\ndef statementProp (u : ℝ → ℝ) (hu : Integrable u volume) : Prop := integral volume u ≤ 1\n",
            "def statementProp (u : ℝ → ℝ) (hu : MeasureTheory.Integrable u volume) : Prop := MeasureTheory.integral volume u ≤ 1\n",
        ] {
            let rep = audit_spec_wall(valid, None);
            assert!(
                rep.passed && rep.findings.is_empty(),
                "S05-P1-02: valid guarded spec must pass cleanly:\n{valid}\ngot: {:?}",
                rep.findings
            );
        }
    }

    #[test]
    fn p3_2_comparator_json_rejects_duplicate_keys_at_all_depths() {
        let duplicate_payloads = [
            r#"{"theorem_names":["t"],"definition_names":[],"permitted_axioms":["propext"],"allow_sorry":true,"allow_sorry":false}"#,
            r#"{"theorem_names":["t"],"definition_names":[],"permitted_axioms":["propext"],"enable_nanoda":false,"enable_nanoda":true}"#,
            r#"{"theorem_names":["t"],"definition_names":[],"permitted_axioms":["sorryAx"],"permitted_axioms":["propext"]}"#,
            r#"{"theorem_names":["t"],"definition_names":["statementProp"],"definition_names":[],"permitted_axioms":["propext"]}"#,
            r#"{"theorem_names":["t"],"definition_names":[],"permitted_axioms":["propext"],"extra":{"a":1,"a":2}}"#,
        ];

        for raw in duplicate_payloads {
            let err = validate_comparator_json(raw).expect_err(
                "P3-2: duplicate JSON keys must fail closed in validate_comparator_json",
            );
            assert!(
                matches!(err, SpecWallError::InvalidJson(ref msg) if msg.contains("duplicate JSON object key")),
                "expected InvalidJson duplicate key error for {raw}, got {err:?}"
            );

            let findings = audit_comparator_json_findings(raw);
            assert!(
                findings.iter().any(|f| {
                    f.severity == Severity::Error
                        && f.code == "comparator_invalid_json"
                        && f.message.contains("duplicate JSON object key")
                }),
                "P3-2: duplicate JSON keys must report comparator_invalid_json for {raw}, got {findings:?}"
            );
        }
    }
}
