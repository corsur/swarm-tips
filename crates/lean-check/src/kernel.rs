use std::io::BufRead;

use serde::{Deserialize, Serialize};

use crate::lexer::{is_lean_ident_continue, is_valid_lean_decl_ident};
use crate::types::{
    truncate_for_detail, ConCheckerVerdict, LeanDiagnostic, ALWAYS_FORBIDDEN_AXIOMS, GUARD_THEOREM,
    SUBMISSION_MODULE, TARGET_STATEMENT_PROP,
};

fn parse_lean_diagnostic_header(line: &str) -> Option<(String, u32, u32, String, String)> {
    // Lean 4 format: `<path>:<line>:<col>: <severity>: <message>`
    for severity in ["error", "warning", "info"] {
        let marker = format!(": {severity}: ");
        let Some(sev_pos) = line.find(&marker) else {
            continue;
        };
        let prefix = &line[..sev_pos];
        let mut rev = prefix.rsplitn(3, ':');
        let col_str = rev.next()?;
        let line_str = rev.next()?;
        let file_raw = rev.next()?;
        let Ok(col_num) = col_str.trim().parse::<u32>() else {
            continue;
        };
        let Ok(line_num) = line_str.trim().parse::<u32>() else {
            continue;
        };
        let file = file_raw
            .rsplit('/')
            .next()
            .unwrap_or(file_raw)
            .trim()
            .to_string();
        if file.is_empty() {
            continue;
        }
        let message = line[sev_pos + marker.len()..].to_string();
        return Some((file, line_num, col_num, severity.to_string(), message));
    }
    None
}

/// Parse Lean 4 stdout/stderr into structured diagnostics, adjusting `Submission.lean`
/// line numbers by `submission_line_delta` so diagnostics point to the solver's raw file.
pub fn parse_lean_diagnostics(output: &str, submission_line_delta: i32) -> Vec<LeanDiagnostic> {
    const MAX_DIAGNOSTICS: usize = 20;
    const MAX_MSG_CHARS: usize = 1_500;

    let mut out: Vec<LeanDiagnostic> = Vec::new();
    let mut current: Option<LeanDiagnostic> = None;

    for raw_line in output.lines() {
        if let Some((file, line_num, col_num, severity, message)) =
            parse_lean_diagnostic_header(raw_line)
        {
            if let Some(prev) = current.take() {
                out.push(prev);
                if out.len() >= MAX_DIAGNOSTICS {
                    break;
                }
            }
            let adjusted_line = if file == format!("{SUBMISSION_MODULE}.lean") {
                let shifted = i64::from(line_num).saturating_add(i64::from(submission_line_delta));
                u32::try_from(shifted.max(1)).unwrap_or(u32::MAX)
            } else {
                line_num
            };
            current = Some(LeanDiagnostic {
                file,
                line: adjusted_line,
                column: col_num,
                severity,
                message,
            });
        } else if let Some(ref mut diag) = current {
            if diag.message.len() < MAX_MSG_CHARS {
                diag.message.push('\n');
                let remaining = MAX_MSG_CHARS.saturating_sub(diag.message.len());
                diag.message.extend(raw_line.chars().take(remaining));
            }
        }
    }

    if out.len() < MAX_DIAGNOSTICS {
        if let Some(prev) = current.take() {
            out.push(prev);
        }
    }
    for diag in &mut out {
        diag.message = diag.message.trim_end().to_string();
    }
    out
}
/// Configuration JSON consumed by standalone `nanoda_bin` (`ammkrn/nanoda_lib`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NanodaConfig {
    pub export_file_path: String,
    pub use_stdin: bool,
    pub permitted_axioms: Vec<String>,
    pub unpermitted_axiom_hard_error: bool,
    pub nat_extension: bool,
    pub string_extension: bool,
    pub print_success_message: bool,
    /// Must be `false` when `pp_to_stdout` / `pp_output_path` are unset: in
    /// `ammkrn/nanoda_lib`, `Config::print_axioms` uses `#[serde(default = "default_true")]`
    /// and `pp_selected_declars(None)` pushes `"Unable to print axioms"` when `true`.
    pub print_axioms: bool,
}

impl NanodaConfig {
    pub fn strict(export_file_path: impl Into<String>, permitted_axioms: &[String]) -> Self {
        let filtered: Vec<String> = permitted_axioms
            .iter()
            .filter(|ax| !ALWAYS_FORBIDDEN_AXIOMS.contains(&ax.as_str()))
            .cloned()
            .collect();
        Self {
            export_file_path: export_file_path.into(),
            use_stdin: false,
            permitted_axioms: filtered,
            unpermitted_axiom_hard_error: true,
            nat_extension: true,
            string_extension: true,
            print_success_message: true,
            print_axioms: false,
        }
    }
}

/// Parsed summary of a `lean4export` v3 NDJSON output file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportInspection {
    pub axioms: Vec<String>,
    /// Sorted, deduplicated `SwarmProofs.Generated.*` declarations actually
    /// referenced in `swarm_verify_guard`'s minimal kernel DAG (unused `import`s
    /// are pruned by `lean4export`, making citations unforgeable).
    pub used_swarm_proofs: Vec<String>,
    pub declaration_count: usize,
    pub has_guard_theorem: bool,
    pub has_target_prop: bool,
    /// `false` if `swarm_verify_guard` has exact kernel type
    /// `const(SwarmVerifyTarget.statementProp, [])`; `true` if it has exact
    /// kernel type `app(const(Not, []), const(SwarmVerifyTarget.statementProp, []))`.
    pub guard_is_disproof: bool,
}

/// Maximum bytes accepted on a single `lean4export` NDJSON line (16 MiB).
pub const MAX_EXPORT_LINE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum total NDJSON lines accepted from a single `lean4export` stream.
pub const MAX_EXPORT_LINES: usize = 50_000_000;
/// Maximum component nesting depth for any `lean4export` hierarchical name.
pub const MAX_EXPORT_NAME_DEPTH: usize = 64;
/// Maximum materialized UTF-8 byte length for a single `lean4export` name (4 KiB).
pub const MAX_EXPORT_NAME_BYTES: usize = 4 * 1024;
/// Minimum per-entry HashMap/String overhead charged per name-table entry (`F2-6`).
pub const EXPORT_NAME_ENTRY_OVERHEAD_BYTES: usize = 64;
/// Maximum cumulative memory bytes charged across the `lean4export` name table (64 MiB).
pub const MAX_EXPORT_NAME_TABLE_BYTES: usize = 64 * 1024 * 1024;
/// Maximum total declarations tracked in `seen_decl_names` (`F2-6`).
pub const MAX_EXPORT_DECLARATIONS: usize = 2_000_000;
/// Maximum `const` / negated-target expression map entries tracked during inspection (`F2-6`).
pub const MAX_EXPORT_CONST_EXPRS: usize = 4_000_000;
/// Maximum sparse overflow IDs tracked in [`CompactIdSet`] (`F2-6`).
pub const MAX_COMPACT_ID_OVERFLOW_ENTRIES: usize = 2_000_000;
/// Maximum exported axioms tracked before failing closed (`F2-6`).
pub const MAX_EXPORT_AXIOMS: usize = 65_536;

/// Format a single `lean4export` hierarchical name segment so a literal `.` or
/// empty component inside `Name.str` can NEVER alias a multi-component dotted
/// name (e.g. `Name.str(0, "SwarmVerifyTarget.statementProp")` or
/// `Name.str(0, "Classical.choice")` or `Name.str(Name.str(0, ""), "Not")`) (`F2-6`).
fn format_export_name_component(part: &str) -> std::borrow::Cow<'_, str> {
    if !part.is_empty()
        && !part
            .chars()
            .any(|c| matches!(c, '.' | '«' | '»' | '\\' | '\0'))
    {
        return std::borrow::Cow::Borrowed(part);
    }
    let mut escaped = String::with_capacity(part.len().saturating_add(4));
    escaped.push('«');
    for ch in part.chars() {
        match ch {
            '\\' | '«' | '»' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            '\0' => escaped.push_str("\\0"),
            other => escaped.push(other),
        }
    }
    escaped.push('»');
    std::borrow::Cow::Owned(escaped)
}

fn read_bounded_line<R: std::io::BufRead>(
    reader: &mut R,
    raw_buf: &mut Vec<u8>,
    max_bytes: usize,
    line_no: usize,
) -> Result<Option<String>, String> {
    use std::io::Read as _;

    raw_buf.clear();
    let limit = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let n = reader
        .by_ref()
        .take(limit)
        .read_until(b'\n', raw_buf)
        .map_err(|e| format!("failed to read lean4export output: {e}"))?;
    if n == 0 {
        return Ok(None);
    }
    if raw_buf.len() > max_bytes {
        return Err(format!(
            "lean4export line {line_no} exceeded maximum allowed size ({max_bytes} bytes)"
        ));
    }
    let line = std::str::from_utf8(raw_buf)
        .map_err(|e| format!("lean4export line {line_no} is not valid UTF-8: {e}"))?
        .to_string();
    Ok(Some(line))
}

/// Inspect and validate the `lean4export` v3 NDJSON output from a streaming
/// [`std::io::BufRead`]:
/// 1. Only v3 NDJSON exports are accepted (legacy non-JSON text exports are
///    rejected fail-closed because they cannot be independently type-checked by
///    `nanoda_bin`).
/// 2. Every exported declaration must be safe (`isUnsafe == false`, `safety == "safe"`).
/// 3. Every exported axiom (`"axiom"`) must be in `allowlist` and must NOT be
///    in [`ALWAYS_FORBIDDEN_AXIOMS`] (`sorryAx`, `Lean.ofReduceBool`, `Lean.trustCompiler`).
/// 4. `SwarmVerifyTarget.statementProp` must appear as a safe `def` with empty
///    `levelParams`, and `swarm_verify_guard` must appear as a `thm` with empty
///    `levelParams` whose exact kernel `"type"` expression is either
///    `const(SwarmVerifyTarget.statementProp, [])` (`guard_is_disproof == false`)
///    or `app(const(Not, []), const(SwarmVerifyTarget.statementProp, []))`
///    (`guard_is_disproof == true`).
pub fn inspect_lean4export_reader<R: std::io::BufRead>(
    mut reader: R,
    allowlist: &[String],
) -> Result<ExportInspection, String> {
    if allowlist.is_empty() {
        return Err("axiom allowlist must not be empty".to_string());
    }

    let mut raw_buf = Vec::new();
    let mut first_line_idx = 0usize;
    let first_line = loop {
        first_line_idx = first_line_idx.saturating_add(1);
        let Some(line) = read_bounded_line(
            &mut reader,
            &mut raw_buf,
            MAX_EXPORT_LINE_BYTES,
            first_line_idx,
        )?
        else {
            return Err("lean4export produced empty output".to_string());
        };
        if !line.trim().is_empty() {
            break line;
        }
    };

    if !first_line.trim_start().starts_with('{') {
        return Err(
            "unsupported non-JSON lean4export format; v3 NDJSON output is required".to_string(),
        );
    }

    let inspection = parse_ndjson_export_reader(&first_line, first_line_idx, reader)?;

    for axiom in &inspection.axioms {
        if ALWAYS_FORBIDDEN_AXIOMS.contains(&axiom.as_str()) {
            return Err(format!(
                "export contains forbidden axiom `{}`",
                truncate_for_detail(axiom)
            ));
        }
        if !allowlist.iter().any(|allowed| allowed == axiom) {
            return Err(format!(
                "axiom `{}` is not in the policy allow-list",
                truncate_for_detail(axiom)
            ));
        }
    }

    if !inspection.has_guard_theorem {
        return Err(format!(
            "lean4export output is missing guard theorem `{GUARD_THEOREM}` — create `Check.lean` \
             with `import TargetStatement`, `import Solution`, and \
             `theorem {GUARD_THEOREM} : {TARGET_STATEMENT_PROP} := @_root_.proof`, then export \
             with `lake env lean4export --export-unsafe Check -- {GUARD_THEOREM}`"
        ));
    }
    if !inspection.has_target_prop {
        return Err(format!(
            "lean4export output is missing target proposition `{TARGET_STATEMENT_PROP}` — define \
             `def _root_.{TARGET_STATEMENT_PROP} : Prop := @_root_.statementProp` at the bottom \
             of `TargetStatement.lean` and export `Check` via \
             `lake env lean4export --export-unsafe Check -- {GUARD_THEOREM}`"
        ));
    }
    if inspection.declaration_count == 0 {
        return Err("lean4export output contained zero declarations".to_string());
    }

    Ok(inspection)
}

/// Inspect and validate `lean4export` v3 NDJSON output AND verify that
/// `swarm_verify_guard`'s exact kernel type matches `expected_disproof`:
/// - `expected_disproof == false` ⇒ `const(SwarmVerifyTarget.statementProp, [])`
/// - `expected_disproof == true`  ⇒ `app(const(Not, []), const(SwarmVerifyTarget.statementProp, []))`
pub fn inspect_lean4export_reader_with_polarity<R: std::io::BufRead>(
    reader: R,
    allowlist: &[String],
    expected_disproof: bool,
) -> Result<ExportInspection, String> {
    let inspection = inspect_lean4export_reader(reader, allowlist)?;
    if inspection.guard_is_disproof != expected_disproof {
        let actual_desc = if inspection.guard_is_disproof {
            format!("disproof (`Not {TARGET_STATEMENT_PROP}`)")
        } else {
            format!("positive (`{TARGET_STATEMENT_PROP}`)")
        };
        let expected_desc = if expected_disproof {
            format!("disproof (`Not {TARGET_STATEMENT_PROP}`)")
        } else {
            format!("positive (`{TARGET_STATEMENT_PROP}`)")
        };
        return Err(format!(
            "guard theorem `{GUARD_THEOREM}` polarity mismatch: export has {actual_desc}, expected {expected_desc}"
        ));
    }
    Ok(inspection)
}

/// Inspect and validate `lean4export` v3 NDJSON output, accepting either
/// positive (`SwarmVerifyTarget.statementProp`) or disproof
/// (`Not SwarmVerifyTarget.statementProp`) polarity when `allows_disproof` is
/// `true`, and rejecting disproofs when `allows_disproof` is `false`.
///
/// The underlying parser still enforces that `swarm_verify_guard` has one of
/// those two exact concrete kernel types (never `P ∨ ¬P` or a tautology).
pub fn inspect_lean4export_reader_auto_polarity<R: std::io::BufRead>(
    reader: R,
    allowlist: &[String],
    allows_disproof: bool,
) -> Result<ExportInspection, String> {
    let inspection = inspect_lean4export_reader(reader, allowlist)?;
    if inspection.guard_is_disproof && !allows_disproof {
        return Err(format!(
            "guard theorem `{GUARD_THEOREM}` polarity mismatch: export has disproof (`Not {TARGET_STATEMENT_PROP}`), expected positive (`{TARGET_STATEMENT_PROP}`) — disproof requires `-- {}` in statement_lean",
            crate::types::BIDIRECTIONAL_POLARITY_MARKER
        ));
    }
    Ok(inspection)
}

/// Inspect and validate in-memory `lean4export` output.
pub fn inspect_lean4export(
    raw_export: &str,
    allowlist: &[String],
) -> Result<ExportInspection, String> {
    inspect_lean4export_reader(std::io::Cursor::new(raw_export.as_bytes()), allowlist)
}

/// Inspect and validate in-memory `lean4export` output with expected polarity.
pub fn inspect_lean4export_with_polarity(
    raw_export: &str,
    allowlist: &[String],
    expected_disproof: bool,
) -> Result<ExportInspection, String> {
    inspect_lean4export_reader_with_polarity(
        std::io::Cursor::new(raw_export.as_bytes()),
        allowlist,
        expected_disproof,
    )
}

/// Inspect and validate in-memory `lean4export` output with automatic polarity
/// detection for bidirectional statements.
pub fn inspect_lean4export_auto_polarity(
    raw_export: &str,
    allowlist: &[String],
    allows_disproof: bool,
) -> Result<ExportInspection, String> {
    inspect_lean4export_reader_auto_polarity(
        std::io::Cursor::new(raw_export.as_bytes()),
        allowlist,
        allows_disproof,
    )
}

/// Returns `true` iff `name` is a canonical `SwarmProofs.Generated.<Module>.<Decl>...`
/// symbol with at least 4 dot-separated valid Lean identifier segments (rejecting
/// guillemet-escaped, shallow, or malformed symbols, `P2-02`).
pub fn is_valid_swarm_proof_symbol(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(SWARM_PROOFS_GENERATED_PREFIX) else {
        return false;
    };
    let mut count = 0usize;
    for seg in rest.split('.') {
        if !is_valid_lean_decl_ident(seg) {
            return false;
        }
        count = count.saturating_add(1);
    }
    count >= 2
}

/// Cross-check recorded `SwarmProofs.Generated.*` citations against an explicit
/// trusted registry manifest prefix allowlist (e.g. `SwarmProofs.Generated.ArtifactH...`).
/// Fails closed if ANY cited `SwarmProofs.Generated.*` symbol is malformed or does
/// not match a trusted prefix on a strict `.` segment boundary (`P2-02`).
///
/// Passing an empty `allowed_module_prefixes` slice enforces that NO
/// `SwarmProofs.Generated.*` symbol may appear in the export (e.g., for policies
/// that do not permit `SwarmProofs` imports).
pub fn validate_used_swarm_proofs(
    used_swarm_proofs: &[String],
    allowed_module_prefixes: &[String],
) -> Result<(), String> {
    for sym in used_swarm_proofs {
        if !is_valid_swarm_proof_symbol(sym) {
            return Err(format!(
                "malformed `{SWARM_PROOFS_GENERATED_PREFIX}` citation `{}`",
                truncate_for_detail(sym)
            ));
        }
        let trusted = allowed_module_prefixes.iter().any(|prefix| {
            let trimmed = prefix.trim_end_matches('.');
            let Some(rest) = trimmed.strip_prefix(SWARM_PROOFS_GENERATED_PREFIX) else {
                return false;
            };
            if rest.is_empty() || !rest.split('.').all(is_valid_lean_decl_ident) {
                return false;
            }
            sym == trimmed
                || sym
                    .strip_prefix(trimmed)
                    .is_some_and(|tail| tail.starts_with('.'))
        });
        if !trusted {
            return Err(format!(
                "untrusted or forged `{SWARM_PROOFS_GENERATED_PREFIX}` citation `{}` \
                 (not present in trusted registry manifest prefixes)",
                truncate_for_detail(sym)
            ));
        }
    }
    Ok(())
}

/// Inspect `lean4export` v3 NDJSON from a reader AND validate all recorded
/// `SwarmProofs.Generated.*` citations against `allowed_module_prefixes` (`P2-02`).
pub fn inspect_lean4export_reader_with_trusted_swarm_proofs<R: std::io::BufRead>(
    reader: R,
    allowlist: &[String],
    allowed_module_prefixes: &[String],
) -> Result<ExportInspection, String> {
    let inspection = inspect_lean4export_reader(reader, allowlist)?;
    validate_used_swarm_proofs(&inspection.used_swarm_proofs, allowed_module_prefixes)?;
    Ok(inspection)
}

/// Inspect in-memory `lean4export` v3 NDJSON AND validate all recorded
/// `SwarmProofs.Generated.*` citations against `allowed_module_prefixes` (`P2-02`).
pub fn inspect_lean4export_with_trusted_swarm_proofs(
    raw_export: &str,
    allowlist: &[String],
    allowed_module_prefixes: &[String],
) -> Result<ExportInspection, String> {
    inspect_lean4export_reader_with_trusted_swarm_proofs(
        std::io::Cursor::new(raw_export.as_bytes()),
        allowlist,
        allowed_module_prefixes,
    )
}

const ALLOWED_NDJSON_TOP_LEVEL_KEYS: &[&str] = &[
    "meta",
    "in",
    "str",
    "num",
    "il",
    "succ",
    "max",
    "imax",
    "param",
    "ie",
    "bvar",
    "natVal",
    "strVal",
    "sort",
    "const",
    "app",
    "lam",
    "forallE",
    "letE",
    "proj",
    "mdata",
    "axiom",
    "def",
    "thm",
    "opaque",
    "quot",
    "inductive",
];

/// Strict `serde_json::Value` wrapper that rejects duplicate object keys at
/// EVERY nesting depth so solver-supplied `lean4export` NDJSON cannot exploit
/// last-key-wins vs first-key-wins parser differentials (`S05-P1-06`).
pub(crate) struct StrictJsonValue(pub(crate) serde_json::Value);

impl<'de> Deserialize<'de> for StrictJsonValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct StrictVisitor;

        impl<'de> serde::de::Visitor<'de> for StrictVisitor {
            type Value = StrictJsonValue;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a valid JSON value with unique object keys")
            }

            fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
                Ok(StrictJsonValue(serde_json::Value::Bool(v)))
            }

            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                Ok(StrictJsonValue(serde_json::Value::Number(v.into())))
            }

            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                Ok(StrictJsonValue(serde_json::Value::Number(v.into())))
            }

            fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                let num = serde_json::Number::from_f64(v)
                    .ok_or_else(|| E::custom("non-finite JSON number"))?;
                Ok(StrictJsonValue(serde_json::Value::Number(num)))
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(StrictJsonValue(serde_json::Value::String(v.to_string())))
            }

            fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
                Ok(StrictJsonValue(serde_json::Value::String(v)))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(StrictJsonValue(serde_json::Value::Null))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(StrictJsonValue(serde_json::Value::Null))
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::SeqAccess<'de>,
            {
                let mut vec = Vec::new();
                while let Some(elem) = seq.next_element::<StrictJsonValue>()? {
                    vec.push(elem.0);
                }
                Ok(StrictJsonValue(serde_json::Value::Array(vec)))
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut obj = serde_json::Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    if obj.contains_key(&key) {
                        return Err(serde::de::Error::custom(format!(
                            "duplicate JSON object key `{}`",
                            truncate_for_detail(&key)
                        )));
                    }
                    let val = map.next_value::<StrictJsonValue>()?;
                    obj.insert(key, val.0);
                }
                Ok(StrictJsonValue(serde_json::Value::Object(obj)))
            }
        }

        deserializer.deserialize_any(StrictVisitor)
    }
}

fn parse_strict_ndjson_object(line: &str, line_no: usize) -> Result<serde_json::Value, String> {
    let val = serde_json::from_str::<StrictJsonValue>(line)
        .map_err(|e| format!("malformed lean4export NDJSON on line {line_no}: {e}"))?
        .0;
    let Some(obj) = val.as_object() else {
        return Err(format!(
            "malformed lean4export NDJSON on line {line_no}: expected JSON object"
        ));
    };
    if obj.is_empty() {
        return Err(format!(
            "malformed lean4export NDJSON on line {line_no}: empty JSON object"
        ));
    }
    for key in obj.keys() {
        if !ALLOWED_NDJSON_TOP_LEVEL_KEYS.contains(&key.as_str()) {
            return Err(format!(
                "unknown lean4export NDJSON top-level key `{}` on line {line_no}",
                truncate_for_detail(key)
            ));
        }
    }
    Ok(val)
}

fn check_ndjson_decl_safety(decl_obj: &serde_json::Value, name: &str) -> Result<(), String> {
    if let Some(is_unsafe_val) = decl_obj.get("isUnsafe") {
        match is_unsafe_val.as_bool() {
            Some(false) => {}
            Some(true) => {
                return Err(format!(
                    "export contains unsafe declaration `{}`",
                    truncate_for_detail(name)
                ));
            }
            None => {
                return Err(format!(
                    "export contains non-boolean `isUnsafe` field on declaration `{}`",
                    truncate_for_detail(name)
                ));
            }
        }
    }
    if let Some(safety_val) = decl_obj.get("safety") {
        match safety_val.as_str() {
            Some("safe") => {}
            Some(safety) => {
                return Err(format!(
                    "export contains non-safe declaration `{}` (safety={})",
                    truncate_for_detail(name),
                    truncate_for_detail(safety)
                ));
            }
            None => {
                return Err(format!(
                    "export contains non-string `safety` field on declaration `{}`",
                    truncate_for_detail(name)
                ));
            }
        }
    }
    Ok(())
}

fn check_empty_level_params(
    decl_obj: &serde_json::Value,
    kind: &str,
    name: &str,
    line_no: usize,
) -> Result<(), String> {
    let level_params = decl_obj
        .get("levelParams")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| format!("missing `{kind}.levelParams` for `{name}` on line {line_no}"))?;
    if !level_params.is_empty() {
        return Err(format!(
            "{kind} `{name}` must have empty `levelParams` (found {} universe param(s))",
            level_params.len()
        ));
    }
    Ok(())
}

fn resolve_name_idx(
    names: &std::collections::HashMap<u64, String>,
    idx: u64,
) -> Result<String, String> {
    names
        .get(&idx)
        .cloned()
        .ok_or_else(|| format!("lean4export referenced unknown name index {idx}"))
}

const SWARM_PROOFS_GENERATED_PREFIX: &str = "SwarmProofs.Generated.";

/// Upper bound (exclusive) for the dense bitset backing [`CompactIdSet`]:
/// `2^30` IDs = 128 MiB max bitset (~64 MiB for 500M expression IDs vs ~16 GiB
/// for `HashSet<u64>`). IDs at or above this limit fall back to `overflow`.
const COMPACT_ID_DENSE_LIMIT: u64 = 1u64 << 30;

/// Maximum per-insert dense bitset growth (16,384 `u64` words = 1,048,576 IDs
/// = 128 KiB). Prevents a small adversarial NDJSON input with a huge sparse
/// `"ie"` / `"il"` jump (e.g. `{"ie": 1000000000}` on line 1) from triggering a
/// 128 MiB allocation; such sparse IDs spill cleanly to `overflow`.
const COMPACT_ID_MAX_GROW_WORDS: usize = 16_384;

/// Hybrid dense bitset + sparse overflow set for tracking seen `lean4export`
/// `"ie"` / `"il"` indices. Covers `0..COMPACT_ID_DENSE_LIMIT` in `N / 8` bytes
/// while guarding against sparse-jump allocation DoS.
pub(crate) struct CompactIdSet {
    words: Vec<u64>,
    overflow: std::collections::HashSet<u64>,
}

impl CompactIdSet {
    pub(crate) fn new() -> Self {
        Self {
            words: Vec::new(),
            overflow: std::collections::HashSet::new(),
        }
    }

    pub(crate) fn contains(&self, id: u64) -> bool {
        if id < COMPACT_ID_DENSE_LIMIT {
            let word_idx = (id / 64) as usize;
            if let Some(&word) = self.words.get(word_idx) {
                if (word & (1u64 << (id % 64))) != 0 {
                    return true;
                }
            }
        }
        !self.overflow.is_empty() && self.overflow.contains(&id)
    }

    pub(crate) fn insert_bounded(
        &mut self,
        id: u64,
        max_overflow: usize,
    ) -> Result<bool, &'static str> {
        if self.contains(id) {
            return Ok(false);
        }
        if id < COMPACT_ID_DENSE_LIMIT {
            let word_idx = (id / 64) as usize;
            if word_idx <= self.words.len().saturating_add(COMPACT_ID_MAX_GROW_WORDS) {
                if word_idx >= self.words.len() {
                    self.words.resize(word_idx + 1, 0);
                }
                self.words[word_idx] |= 1u64 << (id % 64);
                return Ok(true);
            }
        }
        if self.overflow.len() >= max_overflow {
            return Err("sparse ID overflow table exceeded maximum entry cap");
        }
        Ok(self.overflow.insert(id))
    }

    pub(crate) fn insert(&mut self, id: u64) -> bool {
        self.insert_bounded(id, MAX_COMPACT_ID_OVERFLOW_ENTRIES)
            .unwrap_or(false)
    }

    #[cfg(test)]
    pub(crate) fn dense_word_count(&self) -> usize {
        self.words.len()
    }

    #[cfg(test)]
    pub(crate) fn overflow_len(&self) -> usize {
        self.overflow.len()
    }
}

struct ExportLimits {
    max_line_bytes: usize,
    max_name_table_bytes: usize,
    max_declarations: usize,
    max_const_exprs: usize,
    max_overflow_ids: usize,
}

impl ExportLimits {
    fn standard() -> Self {
        Self {
            max_line_bytes: MAX_EXPORT_LINE_BYTES,
            max_name_table_bytes: MAX_EXPORT_NAME_TABLE_BYTES,
            max_declarations: MAX_EXPORT_DECLARATIONS,
            max_const_exprs: MAX_EXPORT_CONST_EXPRS,
            max_overflow_ids: MAX_COMPACT_ID_OVERFLOW_ENTRIES,
        }
    }
}

struct ExportAccumulator {
    names: std::collections::HashMap<u64, String>,
    /// Nesting depth of each name index (root `0` has depth `0`).
    name_depths: std::collections::HashMap<u64, usize>,
    /// Cumulative memory bytes charged across all entries in `names`
    /// (`formatted_len + EXPORT_NAME_ENTRY_OVERHEAD_BYTES` per entry).
    name_table_bytes: usize,
    /// Upper bound on `name_table_bytes` (defaults to [`MAX_EXPORT_NAME_TABLE_BYTES`]).
    max_name_table_bytes: usize,
    max_declarations: usize,
    max_const_exprs: usize,
    max_overflow_ids: usize,
    /// All `"il"` universe-level indices seen so far (pre-seeded with implicit `0 = Level.zero`).
    seen_level_ids: CompactIdSet,
    /// All `"ie"` expression indices seen so far (every `"ie"` must be globally unique).
    seen_expr_ids: CompactIdSet,
    /// All declaration names seen across `axiom`/`def`/`thm`/`opaque`/`quot`/`inductive`.
    seen_decl_names: std::collections::HashSet<String>,
    /// `"ie"` expr indices matching `const(SwarmVerifyTarget.statementProp, [])`.
    target_prop_expr_ids: std::collections::HashSet<u64>,
    /// `"ie"` expr indices matching `const(Not, [])`.
    not_const_expr_ids: std::collections::HashSet<u64>,
    /// `"ie"` expr indices matching `app(const(Not, []), const(SwarmVerifyTarget.statementProp, []))`.
    negated_target_expr_ids: std::collections::HashSet<u64>,
    /// `"ie"` expr indices matching `sort(0)` (`Prop`), for canonical `Not`/`False` validation.
    sort_zero_expr_ids: std::collections::HashSet<u64>,
    /// `"ie"` expr indices matching `bvar(0)`, for canonical `Not` body validation.
    bvar_zero_expr_ids: std::collections::HashSet<u64>,
    /// `"ie"` expr indices matching `const(False, [])`, for canonical `Not` body validation.
    false_const_expr_ids: std::collections::HashSet<u64>,
    /// `"ie"` expr indices matching `forallE(_, Prop, Prop)` (`Prop → Prop`).
    prop_to_prop_expr_ids: std::collections::HashSet<u64>,
    /// `"ie"` expr indices matching `forallE(_, bvar(0), False)` (`a → False`).
    bvar0_to_false_expr_ids: std::collections::HashSet<u64>,
    /// `"ie"` expr indices matching `lam(_, Prop, forallE(_, bvar(0), False))`.
    canonical_not_value_expr_ids: std::collections::HashSet<u64>,
    /// Map from `"ie"` `const` expr index to `"in"` name index (tiny compared to total exprs;
    /// used only to print human-readable head constant names on `swarm_verify_guard` type errors).
    const_expr_name_idx: std::collections::HashMap<u64, u64>,
    axioms: Vec<String>,
    used_swarm_proofs: Vec<String>,
    used_swarm_proofs_seen: std::collections::HashSet<String>,
    declaration_count: usize,
    has_guard_theorem: bool,
    guard_is_disproof: bool,
    has_target_prop: bool,
    seen_false_inductive: bool,
    seen_not_def: bool,
}

impl ExportAccumulator {
    fn with_limits(limits: &ExportLimits) -> Self {
        let mut names = std::collections::HashMap::new();
        names.insert(0, String::new());
        let mut name_depths = std::collections::HashMap::new();
        name_depths.insert(0, 0);
        let mut seen_level_ids = CompactIdSet::new();
        seen_level_ids.insert(0);
        Self {
            names,
            name_depths,
            name_table_bytes: 0,
            max_name_table_bytes: limits.max_name_table_bytes,
            max_declarations: limits.max_declarations,
            max_const_exprs: limits.max_const_exprs,
            max_overflow_ids: limits.max_overflow_ids,
            seen_level_ids,
            seen_expr_ids: CompactIdSet::new(),
            seen_decl_names: std::collections::HashSet::new(),
            target_prop_expr_ids: std::collections::HashSet::new(),
            not_const_expr_ids: std::collections::HashSet::new(),
            negated_target_expr_ids: std::collections::HashSet::new(),
            sort_zero_expr_ids: std::collections::HashSet::new(),
            bvar_zero_expr_ids: std::collections::HashSet::new(),
            false_const_expr_ids: std::collections::HashSet::new(),
            prop_to_prop_expr_ids: std::collections::HashSet::new(),
            bvar0_to_false_expr_ids: std::collections::HashSet::new(),
            canonical_not_value_expr_ids: std::collections::HashSet::new(),
            const_expr_name_idx: std::collections::HashMap::new(),
            axioms: Vec::new(),
            used_swarm_proofs: Vec::new(),
            used_swarm_proofs_seen: std::collections::HashSet::new(),
            declaration_count: 0,
            has_guard_theorem: false,
            guard_is_disproof: false,
            has_target_prop: false,
            seen_false_inductive: false,
            seen_not_def: false,
        }
    }

    fn insert_bounded_expr_id(
        set: &mut std::collections::HashSet<u64>,
        id: u64,
        cap: usize,
        label: &str,
        line_no: usize,
    ) -> Result<(), String> {
        if set.len() >= cap && !set.contains(&id) {
            return Err(format!(
                "lean4export {label} table exceeded maximum entry cap ({cap}) on line {line_no}"
            ));
        }
        set.insert(id);
        Ok(())
    }

    fn insert_name(
        &mut self,
        idx: u64,
        pre: u64,
        part: &str,
        line_no: usize,
    ) -> Result<(), String> {
        let parent_len = self
            .names
            .get(&pre)
            .ok_or_else(|| format!("lean4export referenced unknown name index {pre}"))?
            .len();
        let parent_depth = self.name_depths.get(&pre).copied().unwrap_or(0);
        let new_depth = parent_depth.saturating_add(1);
        if new_depth > MAX_EXPORT_NAME_DEPTH {
            return Err(format!(
                "lean4export name index {idx} on line {line_no} exceeded maximum name depth ({MAX_EXPORT_NAME_DEPTH})"
            ));
        }
        let formatted_part = format_export_name_component(part);
        let sep_len = usize::from(pre != 0);
        let new_len = parent_len
            .saturating_add(sep_len)
            .saturating_add(formatted_part.len());
        if new_len > MAX_EXPORT_NAME_BYTES {
            return Err(format!(
                "lean4export name index {idx} on line {line_no} exceeded maximum name length ({MAX_EXPORT_NAME_BYTES} bytes)"
            ));
        }
        // F2-6: Charge at least EXPORT_NAME_ENTRY_OVERHEAD_BYTES (64 bytes) per
        // entry so zero-length or 1-byte names cannot flood HashMap memory past
        // the byte budget.
        let entry_cost = new_len.saturating_add(EXPORT_NAME_ENTRY_OVERHEAD_BYTES);
        let next_total = self.name_table_bytes.saturating_add(entry_cost);
        if next_total > self.max_name_table_bytes {
            return Err(format!(
                "lean4export name table exceeded maximum memory budget ({} bytes) on line {line_no}",
                self.max_name_table_bytes
            ));
        }
        let full = if pre == 0 {
            formatted_part.into_owned()
        } else {
            let parent = self
                .names
                .get(&pre)
                .ok_or_else(|| format!("lean4export referenced unknown name index {pre}"))?;
            let mut s = String::with_capacity(new_len);
            s.push_str(parent);
            s.push('.');
            s.push_str(&formatted_part);
            s
        };
        self.name_table_bytes = next_total;
        self.name_depths.insert(idx, new_depth);
        self.names.insert(idx, full);
        Ok(())
    }

    fn record_used_swarm_proof(
        &mut self,
        kind: &str,
        name: &str,
        line_no: usize,
    ) -> Result<(), String> {
        if !name.starts_with(SWARM_PROOFS_GENERATED_PREFIX) {
            return Ok(());
        }
        if kind == "axiom" {
            return Err(format!(
                "forged axiom `{}` under reserved `{SWARM_PROOFS_GENERATED_PREFIX}` namespace on line {line_no}",
                truncate_for_detail(name)
            ));
        }
        if !is_valid_swarm_proof_symbol(name) {
            return Err(format!(
                "malformed `{SWARM_PROOFS_GENERATED_PREFIX}` symbol `{}` on line {line_no}",
                truncate_for_detail(name)
            ));
        }
        if self.used_swarm_proofs_seen.insert(name.to_string()) {
            self.used_swarm_proofs.push(name.to_string());
        }
        Ok(())
    }

    fn into_inspection(mut self) -> ExportInspection {
        self.used_swarm_proofs.sort();
        ExportInspection {
            axioms: self.axioms,
            used_swarm_proofs: self.used_swarm_proofs,
            declaration_count: self.declaration_count,
            has_guard_theorem: self.has_guard_theorem,
            has_target_prop: self.has_target_prop,
            guard_is_disproof: self.guard_is_disproof,
        }
    }

    fn process_ndjson_line(&mut self, raw_line: &str, line_no: usize) -> Result<(), String> {
        let line = raw_line.trim();
        if line.is_empty() {
            return Ok(());
        }
        let val = parse_strict_ndjson_object(line, line_no)?;

        if let Some(idx) = val.get("in").and_then(serde_json::Value::as_u64) {
            if self.names.contains_key(&idx) {
                return Err(format!(
                    "duplicate lean4export name index {idx} on line {line_no}"
                ));
            }
            if val.get("str").is_some() && val.get("num").is_some() {
                return Err(format!(
                    "name record `in={idx}` has both `str` and `num` on line {line_no}"
                ));
            }
            if let Some(str_obj) = val.get("str") {
                let pre = str_obj
                    .get("pre")
                    .and_then(serde_json::Value::as_u64)
                    .ok_or_else(|| format!("missing `str.pre` on line {line_no}"))?;
                let part = str_obj
                    .get("str")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| format!("missing `str.str` on line {line_no}"))?;
                self.insert_name(idx, pre, part, line_no)?;
            } else if let Some(num_obj) = val.get("num") {
                let pre = num_obj
                    .get("pre")
                    .and_then(serde_json::Value::as_u64)
                    .ok_or_else(|| format!("missing `num.pre` on line {line_no}"))?;
                let part = match num_obj.get("i") {
                    Some(serde_json::Value::Number(n)) if n.is_u64() => n.to_string(),
                    Some(serde_json::Value::String(s))
                        if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) =>
                    {
                        s.clone()
                    }
                    _ => return Err(format!("missing or invalid `num.i` on line {line_no}")),
                };
                self.insert_name(idx, pre, &part, line_no)?;
            } else {
                return Err(format!(
                    "name record `in={idx}` missing `str` or `num` on line {line_no}"
                ));
            }
        }

        if let Some(il) = val.get("il").and_then(serde_json::Value::as_u64) {
            let inserted = self
                .seen_level_ids
                .insert_bounded(il, self.max_overflow_ids)
                .map_err(|e| format!("lean4export level table on line {line_no}: {e}"))?;
            if !inserted {
                return Err(format!(
                    "duplicate lean4export level index {il} on line {line_no}"
                ));
            }
        }

        if let Some(ie) = val.get("ie").and_then(serde_json::Value::as_u64) {
            let inserted = self
                .seen_expr_ids
                .insert_bounded(ie, self.max_overflow_ids)
                .map_err(|e| format!("lean4export expr table on line {line_no}: {e}"))?;
            if !inserted {
                return Err(format!(
                    "duplicate lean4export expr index {ie} on line {line_no}"
                ));
            }
            const EXPR_VARIANT_KEYS: &[&str] = &[
                "bvar", "natVal", "strVal", "sort", "const", "app", "lam", "forallE", "letE",
                "proj", "mdata",
            ];
            let expr_variants = EXPR_VARIANT_KEYS
                .iter()
                .filter(|k| val.get(*k).is_some())
                .count();
            if expr_variants != 1 {
                return Err(format!(
                    "expr record `ie={ie}` must specify exactly one expression variant (found {expr_variants}) on line {line_no}"
                ));
            }
            if let Some(sort_lvl) = val.get("sort").and_then(serde_json::Value::as_u64) {
                if sort_lvl == 0 {
                    Self::insert_bounded_expr_id(
                        &mut self.sort_zero_expr_ids,
                        ie,
                        self.max_const_exprs,
                        "sort-zero",
                        line_no,
                    )?;
                }
            } else if let Some(bvar_idx) = val.get("bvar").and_then(serde_json::Value::as_u64) {
                if bvar_idx == 0 {
                    Self::insert_bounded_expr_id(
                        &mut self.bvar_zero_expr_ids,
                        ie,
                        self.max_const_exprs,
                        "bvar-zero",
                        line_no,
                    )?;
                }
            } else if let Some(const_obj) = val.get("const") {
                if self.const_expr_name_idx.len() >= self.max_const_exprs {
                    return Err(format!(
                        "lean4export const-expr table exceeded maximum entry cap ({}) on line {line_no}",
                        self.max_const_exprs
                    ));
                }
                let name_idx = const_obj
                    .get("name")
                    .and_then(serde_json::Value::as_u64)
                    .ok_or_else(|| format!("missing `const.name` on line {line_no}"))?;
                let name = resolve_name_idx(&self.names, name_idx)?;
                let us = const_obj
                    .get("us")
                    .and_then(serde_json::Value::as_array)
                    .ok_or_else(|| format!("missing `const.us` on line {line_no}"))?;
                self.const_expr_name_idx.insert(ie, name_idx);
                if us.is_empty() {
                    if name == TARGET_STATEMENT_PROP {
                        self.target_prop_expr_ids.insert(ie);
                    } else if name == "Not" {
                        self.not_const_expr_ids.insert(ie);
                    } else if name == "False" {
                        self.false_const_expr_ids.insert(ie);
                    }
                }
            } else if let Some(app_obj) = val.get("app") {
                let fn_idx = app_obj
                    .get("fn")
                    .and_then(serde_json::Value::as_u64)
                    .ok_or_else(|| format!("missing `app.fn` on line {line_no}"))?;
                let arg_idx = app_obj
                    .get("arg")
                    .and_then(serde_json::Value::as_u64)
                    .ok_or_else(|| format!("missing `app.arg` on line {line_no}"))?;
                if self.not_const_expr_ids.contains(&fn_idx)
                    && self.target_prop_expr_ids.contains(&arg_idx)
                {
                    Self::insert_bounded_expr_id(
                        &mut self.negated_target_expr_ids,
                        ie,
                        self.max_const_exprs,
                        "negated-target",
                        line_no,
                    )?;
                }
            } else if let Some(fe_obj) = val.get("forallE") {
                let ty = fe_obj.get("type").and_then(serde_json::Value::as_u64);
                let body = fe_obj.get("body").and_then(serde_json::Value::as_u64);
                if let (Some(ty), Some(body)) = (ty, body) {
                    if self.sort_zero_expr_ids.contains(&ty)
                        && self.sort_zero_expr_ids.contains(&body)
                    {
                        Self::insert_bounded_expr_id(
                            &mut self.prop_to_prop_expr_ids,
                            ie,
                            self.max_const_exprs,
                            "prop-to-prop",
                            line_no,
                        )?;
                    } else if self.bvar_zero_expr_ids.contains(&ty)
                        && self.false_const_expr_ids.contains(&body)
                    {
                        Self::insert_bounded_expr_id(
                            &mut self.bvar0_to_false_expr_ids,
                            ie,
                            self.max_const_exprs,
                            "bvar0-to-false",
                            line_no,
                        )?;
                    }
                }
            } else if let Some(lam_obj) = val.get("lam") {
                let ty = lam_obj.get("type").and_then(serde_json::Value::as_u64);
                let body = lam_obj.get("body").and_then(serde_json::Value::as_u64);
                if let (Some(ty), Some(body)) = (ty, body) {
                    if self.sort_zero_expr_ids.contains(&ty)
                        && self.bvar0_to_false_expr_ids.contains(&body)
                    {
                        Self::insert_bounded_expr_id(
                            &mut self.canonical_not_value_expr_ids,
                            ie,
                            self.max_const_exprs,
                            "canonical-not",
                            line_no,
                        )?;
                    }
                }
            }
        }

        for kind in ["axiom", "def", "thm", "opaque", "quot"] {
            if let Some(decl_obj) = val.get(kind) {
                let name_idx = decl_obj
                    .get("name")
                    .and_then(serde_json::Value::as_u64)
                    .ok_or_else(|| format!("missing `{kind}.name` on line {line_no}"))?;
                let name = resolve_name_idx(&self.names, name_idx)?;
                check_ndjson_decl_safety(decl_obj, &name)?;
                if kind == "def" {
                    if let Some(hints_val) = decl_obj.get("hints") {
                        validate_def_hints(hints_val, &name, line_no)?;
                    }
                }
                if name == "False" {
                    return Err(format!(
                        "core symbol `False` cannot be declared as `{kind}` on line {line_no} \
                         (must only be Lean's empty `inductive False : Prop`)"
                    ));
                }
                if name == "Not" {
                    if kind != "def" {
                        return Err(format!(
                            "core symbol `Not` cannot be declared as `{kind}` on line {line_no} \
                             (must be canonical `def Not (a : Prop) : Prop := a → False`)"
                        ));
                    }
                    check_empty_level_params(decl_obj, kind, &name, line_no)?;
                    let type_idx = decl_obj
                        .get("type")
                        .and_then(serde_json::Value::as_u64)
                        .ok_or_else(|| format!("missing `def.type` for `Not` on line {line_no}"))?;
                    let value_idx = decl_obj
                        .get("value")
                        .and_then(serde_json::Value::as_u64)
                        .ok_or_else(|| {
                            format!("missing `def.value` for `Not` on line {line_no}")
                        })?;
                    if !self.prop_to_prop_expr_ids.contains(&type_idx)
                        || !self.canonical_not_value_expr_ids.contains(&value_idx)
                    {
                        return Err(format!(
                            "core symbol `Not` cannot be redefined as a custom `def` on line {line_no} \
                             (must be canonical `fun a : Prop => a → False`)"
                        ));
                    }
                    self.seen_not_def = true;
                }
                if name == GUARD_THEOREM {
                    if kind != "thm" {
                        return Err(format!(
                            "guard declaration `{GUARD_THEOREM}` must be a `thm`, found `{kind}`"
                        ));
                    }
                    if self.has_guard_theorem {
                        return Err(format!(
                            "duplicate guard theorem `{GUARD_THEOREM}` on line {line_no}"
                        ));
                    }
                    check_empty_level_params(decl_obj, kind, &name, line_no)?;
                    let type_idx = decl_obj
                        .get("type")
                        .and_then(serde_json::Value::as_u64)
                        .ok_or_else(|| {
                            format!("missing `thm.type` for `{GUARD_THEOREM}` on line {line_no}")
                        })?;
                    if self.target_prop_expr_ids.contains(&type_idx) {
                        self.guard_is_disproof = false;
                    } else if self.negated_target_expr_ids.contains(&type_idx) {
                        self.guard_is_disproof = true;
                    } else {
                        let resolved_const = self
                            .const_expr_name_idx
                            .get(&type_idx)
                            .and_then(|nid| self.names.get(nid))
                            .map(|c| format!(" (const `{}`)", truncate_for_detail(c)))
                            .unwrap_or_default();
                        return Err(format!(
                            "guard theorem `{GUARD_THEOREM}` has invalid kernel type expr {type_idx}{resolved_const} \
                             (must be exact `{TARGET_STATEMENT_PROP}` or `Not {TARGET_STATEMENT_PROP}`). \
                             Define `def _root_.{TARGET_STATEMENT_PROP} : Prop := @_root_.statementProp` \
                             in `TargetStatement.lean`, declare \
                             `theorem {GUARD_THEOREM} : {TARGET_STATEMENT_PROP} := @_root_.proof` in `Check.lean`, \
                             and export with `lake env lean4export --export-unsafe Check -- {GUARD_THEOREM}`"
                        ));
                    }
                    self.has_guard_theorem = true;
                }
                if name == TARGET_STATEMENT_PROP {
                    if kind != "def" {
                        return Err(format!(
                            "target proposition `{TARGET_STATEMENT_PROP}` must be a `def`, found `{kind}`"
                        ));
                    }
                    if self.has_target_prop {
                        return Err(format!(
                            "duplicate target proposition `{TARGET_STATEMENT_PROP}` on line {line_no}"
                        ));
                    }
                    check_empty_level_params(decl_obj, kind, &name, line_no)?;
                    self.has_target_prop = true;
                }
                if self.declaration_count >= self.max_declarations {
                    return Err(format!(
                        "lean4export exceeded maximum declaration cap ({}) on line {line_no}",
                        self.max_declarations
                    ));
                }
                if !self.seen_decl_names.insert(name.clone()) {
                    return Err(format!(
                        "duplicate lean4export declaration `{}` on line {line_no}",
                        truncate_for_detail(&name)
                    ));
                }
                self.declaration_count += 1;
                self.record_used_swarm_proof(kind, &name, line_no)?;
                if kind == "axiom" {
                    if self.axioms.len() >= MAX_EXPORT_AXIOMS {
                        return Err(format!(
                            "lean4export exceeded maximum axiom cap ({MAX_EXPORT_AXIOMS}) on line {line_no}"
                        ));
                    }
                    self.axioms.push(name);
                }
            }
        }

        if let Some(ind_obj) = val.get("inductive") {
            check_ndjson_decl_safety(ind_obj, "<inductive>")?;
            for sub_key in ["types", "ctors", "recs"] {
                if let Some(arr) = ind_obj.get(sub_key).and_then(serde_json::Value::as_array) {
                    for item in arr {
                        let name_idx = item
                            .get("name")
                            .and_then(serde_json::Value::as_u64)
                            .ok_or_else(|| {
                                format!("missing `inductive.{sub_key}.name` on line {line_no}")
                            })?;
                        let name = resolve_name_idx(&self.names, name_idx)?;
                        if name == GUARD_THEOREM || name == TARGET_STATEMENT_PROP {
                            return Err(format!(
                                "reserved verification symbol `{name}` cannot be an inductive declaration"
                            ));
                        }
                        if name == "Not" {
                            return Err(format!(
                                "core symbol `Not` cannot be an inductive declaration on line {line_no}"
                            ));
                        }
                        if name == "False" {
                            if sub_key != "types" {
                                return Err(format!(
                                    "core symbol `False` cannot appear in `inductive.{sub_key}` on line {line_no}"
                                ));
                            }
                            check_empty_level_params(item, "inductive", &name, line_no)?;
                            let type_idx = item
                                .get("type")
                                .and_then(serde_json::Value::as_u64)
                                .ok_or_else(|| {
                                    format!("missing `inductive.types.type` for `False` on line {line_no}")
                                })?;
                            let item_ctors_empty = item
                                .get("ctors")
                                .and_then(serde_json::Value::as_array)
                                .is_some_and(Vec::is_empty);
                            let block_ctors_empty = ind_obj
                                .get("ctors")
                                .and_then(serde_json::Value::as_array)
                                .is_some_and(Vec::is_empty);
                            let num_params_zero =
                                item.get("numParams").and_then(serde_json::Value::as_u64)
                                    == Some(0);
                            let num_indices_zero =
                                item.get("numIndices").and_then(serde_json::Value::as_u64)
                                    == Some(0);
                            let all_singleton = item
                                .get("all")
                                .and_then(serde_json::Value::as_array)
                                .is_some_and(|all| {
                                    all.len() == 1 && all[0].as_u64() == Some(name_idx)
                                });
                            if !self.sort_zero_expr_ids.contains(&type_idx)
                                || !item_ctors_empty
                                || !block_ctors_empty
                                || !num_params_zero
                                || !num_indices_zero
                                || !all_singleton
                            {
                                return Err(format!(
                                    "core symbol `False` must be Lean's canonical empty `inductive False : Prop` on line {line_no}"
                                ));
                            }
                            self.seen_false_inductive = true;
                        }
                        check_ndjson_decl_safety(item, &name)?;
                        if self.declaration_count >= self.max_declarations {
                            return Err(format!(
                                "lean4export exceeded maximum declaration cap ({}) on line {line_no}",
                                self.max_declarations
                            ));
                        }
                        if !self.seen_decl_names.insert(name.clone()) {
                            return Err(format!(
                                "duplicate lean4export declaration `{}` on line {line_no}",
                                truncate_for_detail(&name)
                            ));
                        }
                        self.declaration_count += 1;
                        self.record_used_swarm_proof("inductive", &name, line_no)?;
                    }
                }
            }
        }
        Ok(())
    }
}

/// Validate `def.hints` against the `lean4export` v3 NDJSON `ReducibilityHints` schema
/// accepted by `con-leche` and `con-ron`:
/// - `"opaque"` or `"abbrev"` (string)
/// - `{"opaque": null}` or `{"abbrev": null}` (single-key object)
/// - `{"regular": <u32>}` (single-key object with non-negative height <= `u32::MAX`)
fn validate_def_hints(
    hints: &serde_json::Value,
    decl_name: &str,
    line_no: usize,
) -> Result<(), String> {
    let valid = match hints {
        serde_json::Value::String(s) => matches!(s.as_str(), "opaque" | "abbrev"),
        serde_json::Value::Object(map) if map.len() == 1 => {
            if let Some(v) = map.get("opaque").or_else(|| map.get("abbrev")) {
                v.is_null()
            } else if let Some(v) = map.get("regular") {
                v.as_u64().is_some_and(|h| h <= u64::from(u32::MAX))
            } else {
                false
            }
        }
        _ => false,
    };
    if !valid {
        return Err(format!(
            "malformed `def.hints` field for `{}` on line {line_no}: expected \"opaque\", \
             \"abbrev\", or {{\"regular\": <uint>}} (do not hand-edit lean4export NDJSON; \
             regenerate via `lake env lean4export --export-unsafe Check -- {GUARD_THEOREM}`)",
            truncate_for_detail(decl_name)
        ));
    }
    Ok(())
}

fn parse_ndjson_export_reader<R: std::io::BufRead>(
    first_line: &str,
    first_line_no: usize,
    reader: R,
) -> Result<ExportInspection, String> {
    parse_ndjson_export_reader_with_limits(
        first_line,
        first_line_no,
        reader,
        &ExportLimits::standard(),
    )
}

fn parse_ndjson_export_reader_with_limits<R: std::io::BufRead>(
    first_line: &str,
    first_line_no: usize,
    mut reader: R,
    limits: &ExportLimits,
) -> Result<ExportInspection, String> {
    let mut acc = ExportAccumulator::with_limits(limits);
    acc.process_ndjson_line(first_line, first_line_no)?;

    let mut raw_buf = Vec::new();
    let mut line_no = first_line_no;
    loop {
        line_no = line_no.saturating_add(1);
        if line_no > MAX_EXPORT_LINES {
            return Err(format!(
                "lean4export exceeded maximum line bound ({MAX_EXPORT_LINES} lines)"
            ));
        }
        let Some(line) =
            read_bounded_line(&mut reader, &mut raw_buf, limits.max_line_bytes, line_no)?
        else {
            break;
        };
        acc.process_ndjson_line(&line, line_no)?;
    }

    if acc.seen_not_def && !acc.seen_false_inductive {
        return Err(
            "export defines `Not` without canonical empty `inductive False : Prop`".to_string(),
        );
    }

    Ok(acc.into_inspection())
}

#[cfg(test)]
pub(crate) fn inspect_lean4export_reader_with_limits<R: std::io::BufRead>(
    reader: R,
    max_line_bytes: usize,
    max_name_table_bytes: usize,
) -> Result<ExportInspection, String> {
    let limits = ExportLimits {
        max_line_bytes,
        max_name_table_bytes,
        ..ExportLimits::standard()
    };
    inspect_lean4export_reader_with_custom_caps(reader, &limits)
}

#[cfg(test)]
pub(crate) fn inspect_lean4export_reader_with_caps<R: std::io::BufRead>(
    reader: R,
    max_name_table_bytes: usize,
    max_declarations: usize,
    max_const_exprs: usize,
    max_overflow_ids: usize,
) -> Result<ExportInspection, String> {
    let limits = ExportLimits {
        max_line_bytes: MAX_EXPORT_LINE_BYTES,
        max_name_table_bytes,
        max_declarations,
        max_const_exprs,
        max_overflow_ids,
    };
    inspect_lean4export_reader_with_custom_caps(reader, &limits)
}

#[cfg(test)]
fn inspect_lean4export_reader_with_custom_caps<R: std::io::BufRead>(
    mut reader: R,
    limits: &ExportLimits,
) -> Result<ExportInspection, String> {
    let mut raw_buf = Vec::new();
    let mut first_line_idx = 0usize;
    let first_line = loop {
        first_line_idx = first_line_idx.saturating_add(1);
        let Some(line) = read_bounded_line(
            &mut reader,
            &mut raw_buf,
            limits.max_line_bytes,
            first_line_idx,
        )?
        else {
            return Err("lean4export produced empty output".to_string());
        };
        if !line.trim().is_empty() {
            break line;
        }
    };
    parse_ndjson_export_reader_with_limits(&first_line, first_line_idx, reader, limits)
}

/// Validate the standalone `nanoda_bin` execution result and return the positive
/// count of kernel-checked declarations (`Checked <N> declarations with no errors`).
pub fn evaluate_nanoda_output(run: &LeanRun) -> Result<usize, String> {
    if run.timed_out {
        return Err("nanoda kernel check exceeded the policy wall-clock cap".to_string());
    }
    if !run.exit_ok {
        return Err(format!(
            "nanoda kernel verification failed: {}",
            truncate(&run.output)
        ));
    }
    if run
        .output
        .contains("skipping exported but unpermitted axioms")
        || run.output.contains("pretty printer errors")
    {
        return Err(format!(
            "nanoda reported unpermitted axioms or errors: {}",
            truncate(&run.output)
        ));
    }

    let mut checked_counts = Vec::new();
    for line in run.output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Checked ") {
            if let Some(num_str) = rest.strip_suffix(" declarations with no errors") {
                if let Ok(count) = num_str.trim().parse::<usize>() {
                    checked_counts.push(count);
                }
            }
        }
    }
    if checked_counts.len() != 1 {
        return Err(format!(
            "expected exactly one `Checked <N> declarations with no errors` line from nanoda, found {}",
            checked_counts.len()
        ));
    }
    let count = checked_counts[0];
    if count == 0 {
        return Err("nanoda checked 0 declarations".to_string());
    }
    Ok(count)
}

fn combine_checker_streams(stdout: &str, stderr: &str) -> String {
    let err_trim = stderr.trim();
    let out_trim = stdout.trim();
    match (err_trim.is_empty(), out_trim.is_empty()) {
        (false, false) => truncate(&format!("{err_trim}\n{out_trim}")),
        (false, true) => truncate(err_trim),
        (true, false) => truncate(out_trim),
        (true, true) => String::new(),
    }
}

fn contains_word_bounded(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let mut offset = 0usize;
    while let Some(pos) = haystack[offset..].find(needle) {
        let abs = offset + pos;
        let before_ok = haystack[..abs]
            .chars()
            .next_back()
            .is_none_or(|c| !is_lean_ident_continue(c) && c != '.');
        let after_ok = haystack[abs + needle.len()..]
            .chars()
            .next()
            .is_none_or(|c| !is_lean_ident_continue(c) && c != '.');
        if before_ok && after_ok {
            return true;
        }
        offset = abs + needle.len();
    }
    false
}

fn parse_justified_count_from_summary(line: &str) -> Option<u64> {
    let just_pos = line.find("justified")?;
    let before = line[..just_pos].trim_end();
    let tokens: Vec<&str> = before.split_whitespace().collect();
    if let Some(&last) = tokens.last() {
        if let Ok(n) = last.trim_matches(',').parse::<u64>() {
            return Some(n);
        }
        if matches!(
            last,
            "axiom"
                | "axioms"
                | "hole"
                | "holes"
                | "theorem"
                | "theorems"
                | "declaration"
                | "declarations"
        ) && tokens.len() >= 2
        {
            if let Ok(n) = tokens[tokens.len() - 2].trim_matches(',').parse::<u64>() {
                return Some(n);
            }
        }
    }
    None
}

/// Evaluate raw exit code + stdout/stderr from `leanprover/con-leche --compare`
/// or `leanprover/con-ron --compare` against their upstream arena CLI contract:
/// - Exit `0` AND stdout contains `accepted <N> ... justified ...` AND a
///   per-hole justified line citing `expected_justified_symbol` (e.g.
///   `swarm_verify_guard`) → [`ConCheckerVerdict::Accepted`].
/// - Exit `1` → [`ConCheckerVerdict::Rejected`].
/// - Exit `2` → [`ConCheckerVerdict::Declined`] (unsupported feature / limit,
///   e.g. `con-ron` 32-bit handle table overflow → triggers `nanoda_bin` fallback).
/// - Exit `3` (malformed NDJSON / schema parse error in solver input) →
///   [`ConCheckerVerdict::Rejected`] unless stderr indicates a missing file / I/O error.
/// - Any other exit code or missing acceptance / justified symbol proof line →
///   [`ConCheckerVerdict::Error`] (fail closed).
pub fn evaluate_con_checker_output(
    checker_name: &str,
    exit_code: Option<i32>,
    stdout: &str,
    stderr: &str,
    expected_justified_symbol: &str,
) -> ConCheckerVerdict {
    match exit_code {
        Some(1) => {
            let detail = combine_checker_streams(stdout, stderr);
            if detail.is_empty() {
                ConCheckerVerdict::Rejected(format!("{checker_name} rejected proof (exit code 1)"))
            } else {
                ConCheckerVerdict::Rejected(format!("{checker_name} rejected proof: {detail}"))
            }
        }
        Some(2) => {
            let detail = combine_checker_streams(stdout, stderr);
            if detail.is_empty() {
                ConCheckerVerdict::Declined(format!("{checker_name} declined proof (exit code 2)"))
            } else {
                ConCheckerVerdict::Declined(format!("{checker_name} declined proof: {detail}"))
            }
        }
        Some(3) => {
            let detail = combine_checker_streams(stdout, stderr);
            let lower = detail.to_ascii_lowercase();
            let looks_like_io_or_cli_error = lower.contains("no such file")
                || lower.contains("cannot open")
                || lower.contains("permission denied")
                || lower.contains("usage:");
            if looks_like_io_or_cli_error {
                ConCheckerVerdict::Error(format!(
                    "{checker_name} I/O or CLI invocation error (exit code 3): {detail}"
                ))
            } else if detail.is_empty() {
                ConCheckerVerdict::Rejected(format!(
                    "{checker_name} rejected malformed lean4export NDJSON (exit code 3) — \
                     regenerate via `lake env lean4export --export-unsafe Check -- {GUARD_THEOREM}`"
                ))
            } else {
                ConCheckerVerdict::Rejected(format!(
                    "{checker_name} rejected malformed lean4export NDJSON: {detail} \
                     (do not hand-edit NDJSON; regenerate via `lake env lean4export --export-unsafe Check -- {GUARD_THEOREM}`)"
                ))
            }
        }
        Some(0) => {
            if expected_justified_symbol.is_empty() {
                return ConCheckerVerdict::Error(format!(
                    "{checker_name}: expected_justified_symbol must not be empty"
                ));
            }
            let summary_line = stdout
                .lines()
                .find(|line| line.contains("accepted ") && line.contains("justified"));
            let Some(summary) = summary_line else {
                return ConCheckerVerdict::Error(format!(
                    "{checker_name} exited 0 without an `accepted ... justified` summary line: {}",
                    combine_checker_streams(stdout, stderr)
                ));
            };

            let declarations = summary
                .find("accepted ")
                .and_then(|pos| summary[pos + "accepted ".len()..].split_whitespace().next())
                .and_then(|tok| tok.trim_matches(',').parse::<u64>().ok())
                .unwrap_or(0);
            if declarations == 0 {
                return ConCheckerVerdict::Error(format!(
                    "{checker_name} exited 0 with 0 accepted declarations in summary: {}",
                    truncate(summary)
                ));
            }

            let mut per_symbol_justified_lines = 0u64;
            let mut matched_expected_symbol = false;
            for line in stdout.lines() {
                if line.contains("accepted ") {
                    continue;
                }
                if let Some(j_pos) = line.find("justified") {
                    per_symbol_justified_lines = per_symbol_justified_lines.saturating_add(1);
                    if contains_word_bounded(&line[..j_pos], expected_justified_symbol) {
                        matched_expected_symbol = true;
                    }
                }
            }

            if !matched_expected_symbol {
                return ConCheckerVerdict::Error(format!(
                    "{checker_name} exited 0 without justifying expected symbol `{expected_justified_symbol}`: {}",
                    truncate(stdout.trim())
                ));
            }

            let justified_count =
                parse_justified_count_from_summary(summary).unwrap_or(per_symbol_justified_lines);
            if justified_count == 0 {
                return ConCheckerVerdict::Error(format!(
                    "{checker_name} exited 0 reporting 0 justified declarations: {}",
                    truncate(summary)
                ));
            }

            ConCheckerVerdict::Accepted {
                declarations,
                justified_count,
            }
        }
        other => {
            let detail = combine_checker_streams(stdout, stderr);
            if detail.is_empty() {
                ConCheckerVerdict::Error(format!("{checker_name} exited unexpectedly ({other:?})"))
            } else {
                ConCheckerVerdict::Error(format!(
                    "{checker_name} exited unexpectedly ({other:?}): {detail}"
                ))
            }
        }
    }
}

/// Streaming Stage B verdict evaluator combining `lean4export` inspection with
/// standalone `nanoda_bin` external kernel verification.
///
/// **Security note (`S05-P0-04`):** `nanoda_bin` verifies internal kernel
/// well-typedness of `export_reader` only — it never compares
/// `SwarmVerifyTarget.statementProp` against an external challenge export.
/// Callers verifying untrusted `.ndjson` exports MUST either compile
/// `TargetStatement.olean` locally and cross-check its exported definitions OR
/// pair with `con-leche --compare` / `con-ron --compare` against a trusted
/// `Challenge.ndjson`.
pub fn evaluate_stage_b_reader<R: std::io::BufRead>(
    export_reader: R,
    nanoda_run: &LeanRun,
    allowlist: &[String],
) -> LeanEvaluation {
    if allowlist.is_empty() {
        return LeanEvaluation::fail("axiom allowlist must not be empty");
    }
    let inspection = match inspect_lean4export_reader(export_reader, allowlist) {
        Ok(ins) => ins,
        Err(detail) => return LeanEvaluation::fail(detail),
    };
    let checked_count = match evaluate_nanoda_output(nanoda_run) {
        Ok(c) => c,
        Err(detail) => return LeanEvaluation::fail(detail),
    };
    let detail = format!(
        "proof kernel-checked by nanoda ({checked_count} declarations); axioms: [{}]",
        inspection
            .axioms
            .iter()
            .map(|a| truncate_for_detail(a))
            .collect::<Vec<_>>()
            .join(", ")
    );
    LeanEvaluation {
        passed: true,
        axioms: inspection.axioms,
        detail,
    }
}

/// Streaming Stage B verdict evaluator enforcing expected positive vs. disproof
/// kernel polarity on `swarm_verify_guard`.
///
/// See [`evaluate_stage_b_reader`] for target-statement comparison requirements
/// when verifying untrusted exports with `nanoda_bin`.
pub fn evaluate_stage_b_reader_with_polarity<R: std::io::BufRead>(
    export_reader: R,
    nanoda_run: &LeanRun,
    allowlist: &[String],
    expected_disproof: bool,
) -> LeanEvaluation {
    if allowlist.is_empty() {
        return LeanEvaluation::fail("axiom allowlist must not be empty");
    }
    let inspection =
        match inspect_lean4export_reader_with_polarity(export_reader, allowlist, expected_disproof)
        {
            Ok(ins) => ins,
            Err(detail) => return LeanEvaluation::fail(detail),
        };
    let checked_count = match evaluate_nanoda_output(nanoda_run) {
        Ok(c) => c,
        Err(detail) => return LeanEvaluation::fail(detail),
    };
    let detail = format!(
        "proof kernel-checked by nanoda ({checked_count} declarations); axioms: [{}]",
        inspection
            .axioms
            .iter()
            .map(|a| truncate_for_detail(a))
            .collect::<Vec<_>>()
            .join(", ")
    );
    LeanEvaluation {
        passed: true,
        axioms: inspection.axioms,
        detail,
    }
}

/// Full pure Stage B verdict evaluator combining in-memory `lean4export`
/// inspection with standalone `nanoda_bin` external kernel verification.
pub fn evaluate_stage_b(
    raw_export: &str,
    nanoda_run: &LeanRun,
    allowlist: &[String],
) -> LeanEvaluation {
    evaluate_stage_b_reader(
        std::io::Cursor::new(raw_export.as_bytes()),
        nanoda_run,
        allowlist,
    )
}

/// Full pure Stage B verdict evaluator enforcing expected guard polarity.
pub fn evaluate_stage_b_with_polarity(
    raw_export: &str,
    nanoda_run: &LeanRun,
    allowlist: &[String],
    expected_disproof: bool,
) -> LeanEvaluation {
    evaluate_stage_b_reader_with_polarity(
        std::io::Cursor::new(raw_export.as_bytes()),
        nanoda_run,
        allowlist,
        expected_disproof,
    )
}

/// Raw result of one lean invocation. Produced by the runner's process spawn,
/// consumed by [`evaluate_lean_output`] or [`evaluate_nanoda_output`].
#[derive(Debug, Clone)]
pub struct LeanRun {
    pub timed_out: bool,
    pub exit_ok: bool,
    pub output: String,
}

/// Verdict derived from a lean run. `axioms` is populated on a pass so the
/// attester can re-check them; on a fail it is the offending/empty set and
/// `detail` explains why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeanEvaluation {
    pub passed: bool,
    pub axioms: Vec<String>,
    pub detail: String,
}

impl LeanEvaluation {
    fn fail(detail: impl Into<String>) -> Self {
        Self {
            passed: false,
            axioms: Vec::new(),
            detail: detail.into(),
        }
    }
}

/// Decide pass/fail from a lean run. Pure — unit-tested with canned output.
///
///   timeout               → fail
///   nonzero exit          → fail
///   `sorry` / `sorryAx`   → fail
///   ≠ 1 guard axioms line → fail (0 = never ran, >1 = forged output)
///   axiom ∉ allow-list    → fail
///   else                  → pass (with the allow-listed axiom set)
pub fn evaluate_lean_output(run: &LeanRun, allowlist: &[String]) -> LeanEvaluation {
    if allowlist.is_empty() {
        return LeanEvaluation::fail("axiom allowlist must not be empty");
    }
    if run.timed_out {
        return LeanEvaluation::fail("lean check exceeded the policy wall-clock cap");
    }
    if !run.exit_ok {
        return LeanEvaluation::fail(format!(
            "lean elaboration failed: {}",
            truncate(&run.output)
        ));
    }
    if run.output.contains("declaration uses `sorry`") || run.output.contains("sorryAx") {
        return LeanEvaluation::fail("proof uses sorry");
    }

    let axiom_lines: Vec<&str> = run
        .output
        .lines()
        .filter(|line| is_guard_axioms_line(line))
        .collect();
    if axiom_lines.len() != 1 {
        return LeanEvaluation::fail(format!(
            "expected exactly one `#print axioms {GUARD_THEOREM}` result line, found {}",
            axiom_lines.len()
        ));
    }
    let axioms = parse_axioms(axiom_lines[0]);
    for axiom in &axioms {
        if ALWAYS_FORBIDDEN_AXIOMS.contains(&axiom.as_str())
            || !allowlist.iter().any(|allowed| allowed == axiom)
        {
            // The axiom name comes from Lean's stdout, which the submitted
            // proof influences. Echoing it back unbounded let a submission
            // decide the size of our response body; truncate it.
            return LeanEvaluation::fail(format!(
                "axiom `{}` is not in the policy allow-list",
                truncate_for_detail(axiom)
            ));
        }
    }
    let detail = format!(
        "proof checked; axioms: [{}]",
        axioms
            .iter()
            .map(|a| truncate_for_detail(a))
            .collect::<Vec<_>>()
            .join(", ")
    );
    LeanEvaluation {
        passed: true,
        axioms,
        detail,
    }
}
/// `#print axioms` result lines for the guard theorem, both shapes:
///   `'swarm_verify_guard' depends on axioms: [a, b]`
///   `'swarm_verify_guard' does not depend on any axioms`
fn is_guard_axioms_line(line: &str) -> bool {
    let prefix = format!("'{GUARD_THEOREM}'");
    let line = line.trim_start();
    line.starts_with(&prefix)
        && (line.contains("depends on axioms:") || line.contains("does not depend on any axioms"))
}

/// Extract the axiom names from a guard axioms line ([] when axiom-free).
pub fn parse_axioms(line: &str) -> Vec<String> {
    let Some(open) = line.find('[') else {
        return Vec::new();
    };
    let Some(close) = line.rfind(']') else {
        return Vec::new();
    };
    if close <= open {
        return Vec::new();
    }
    line[open.saturating_add(1)..close]
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn truncate(s: &str) -> String {
    const MAX: usize = 2_000;
    if s.len() <= MAX {
        return s.to_string();
    }
    let cut = s
        .char_indices()
        .take_while(|(i, _)| *i < MAX)
        .last()
        .map(|(i, c)| i.saturating_add(c.len_utf8()))
        .unwrap_or(0);
    format!("{}…", &s[..cut])
}
