use crate::registry::{compute_3p_fee_split, MIN_TIMEOUT_MS};
use crate::router::{
    error_response, error_response_with_dispatch, EgressState, ProviderCircuitBreakers,
    EGRESS_USER_AGENT, MAX_CALLER_ID_BYTES, MAX_IDEMPOTENCY_KEY_BYTES,
};
use axum::extract::rejection::JsonRejection;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use jsonschema::{Retrieve, Uri, Validator};
use safe_http_fetch::reqwest_client::{
    safe_post_mcp_json_or_single_sse_tracked, McpFetchError, McpStreamBodyMode,
};
use safe_http_fetch::{ExternalFetchError, ExternalProviderPolicy, SafeFetchError};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use url::Url;

/// Disjoint per-vendor concurrency cap for 3P MCP tools (`4` slots/vendor).
pub const DEFAULT_3P_VENDOR_MAX_CONCURRENT: usize = 4;
/// Consecutive vendor faults before opening the 3P vendor circuit breaker (`3` faults).
pub const VENDOR_CIRCUIT_BREAKER_FAILURE_THRESHOLD: u32 = 3;
/// Open duration for a tripped 3P vendor circuit breaker (`30s`).
pub const VENDOR_CIRCUIT_BREAKER_OPEN_DURATION: Duration = Duration::from_secs(30);
/// Hard wall-clock timeout ceiling for 3P Streamable HTTP MCP calls (`15s`).
pub const MAX_3P_MCP_TIMEOUT_MS: u64 = 15_000;
/// Hard response byte ceiling for 3P Streamable HTTP MCP calls (`256 KiB`).
pub const MAX_3P_MCP_RESPONSE_BYTES: usize = 256 * 1024;
/// Hard request byte ceiling for serialized 3P MCP JSON-RPC envelopes (`64 KiB`).
pub const MAX_3P_MCP_REQUEST_BYTES: usize = 64 * 1024;
/// Maximum compiled JSON Schema validators retained in the bounded in-memory LRU.
pub const SCHEMA_CACHE_MAX_ENTRIES: usize = 256;
/// Maximum JSON Schema AST nesting depth permitted before compilation (`MCP-4`).
pub const MAX_SCHEMA_DEPTH: usize = 16;
/// Maximum total JSON nodes permitted inside a single 3P tool schema (`MCP-4`).
pub const MAX_SCHEMA_NODES: usize = 512;
/// Maximum total expanded schema nodes after resolving acyclic local `$ref` DAGs (`EG-1`).
pub const MAX_SCHEMA_EXPANDED_NODES: usize = 1024;
/// Maximum total expanded local `$ref` dereferences / path multiplicity from root (`EG-1`).
pub const MAX_SCHEMA_REF_EXPANSIONS: usize = 128;
/// Maximum expanded nesting depth across resolved local `$ref` chains (`EG-1`).
pub const MAX_SCHEMA_EXPANDED_DEPTH: usize = 32;
/// Maximum regex patterns (`pattern` + `patternProperties`) permitted per schema (`MCP-4`).
pub const MAX_SCHEMA_REGEX_COUNT: usize = 16;
/// Maximum byte length of any single regex pattern inside a schema (`MCP-4`).
pub const MAX_SCHEMA_PATTERN_BYTES: usize = 256;
/// Maximum bounded quantifier repeat count `{m,n}` permitted in schema regexes (`MCP-4`).
pub const MAX_SCHEMA_REGEX_REPEAT: usize = 256;
/// Maximum concurrent `spawn_blocking` schema compilation / validation jobs (`MCP-4`).
pub const MAX_CONCURRENT_SCHEMA_CPU_TASKS: usize = 8;
/// Maximum time a request waits for a `spawn_blocking` schema CPU permit (`MCP-4`).
const SCHEMA_CPU_PERMIT_TIMEOUT: Duration = Duration::from_secs(2);
/// Hard wall-clock execution timeout for a single `spawn_blocking` schema compilation or
/// validation job (`EG-1`).
pub const SCHEMA_CPU_EXEC_TIMEOUT: Duration = Duration::from_secs(1);
/// Maximum distinct 3P vendor bulkheads retained in memory.
pub const MAX_VENDOR_BULKHEADS: usize = 4_096;
/// Maximum optional server-side vendor auth headers attached to an outbound 3P call.
pub const MAX_3P_VENDOR_HEADERS: usize = 8;

/// Maximum compiled regex NFA/DFA size budget (`256 KiB`) enforced via `regex::RegexBuilder`
/// (`MCP-4`) to prevent stacked-quantifier NFA compilation blowups (`((((a{256}){256})...))`).
const MAX_SCHEMA_REGEX_COMPILED_BYTES: usize = 256 * 1024;

/// Validate that a JSON Schema regex pattern is strictly linear-time DFA/NFA safe (`MCP-4`).
///
/// `jsonschema 0.29` delegates `pattern` / `patternProperties` to `fancy_regex::Regex`, which
/// runs on Rust's linear-time `regex` engine (`RegexImpl::Wrap`) whenever `!info.hard` and
/// drops into a backtracking VM (`RegexImpl::Fancy`) ONLY when backtracking-dependent
/// constructs are present (lookaround, backreferences, atomic groups, possessive quantifiers,
/// `\K`, `\G`, `\b`/`\B`/`\<`/`\>`, conditionals) or when `(?#...)` comment injection splits
/// syntax in `fancy_regex::optional_whitespace()`. Rejecting all backtracking-VM constructs,
/// `(?#...)` comments, all digit backreferences (including `\01`), nested character-class
/// desyncs, excessive `{m,n}` repeats, AND pre-compiling with `regex::RegexBuilder` under a
/// strict 256 KiB NFA/DFA size cap guarantees linear-time execution with zero ReDoS.
pub fn validate_linear_regex_pattern(pattern: &str) -> Result<(), String> {
    if pattern.len() > MAX_SCHEMA_PATTERN_BYTES {
        return Err(format!(
            "regex pattern exceeds maximum length of {MAX_SCHEMA_PATTERN_BYTES} bytes"
        ));
    }
    let bytes = pattern.as_bytes();
    let mut i = 0usize;
    let mut class_depth = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            let Some(&next) = bytes.get(i + 1) else {
                return Err("regex pattern has trailing escape".to_string());
            };
            if class_depth == 0 {
                // Reject ALL digit escapes `\0`..`\9` (fancy-regex parses leading-zero
                // numbered backreferences such as `\01` as `Expr::Backref(1)`).
                if next.is_ascii_digit() {
                    return Err(
                        "regex numeric escapes / backreferences are disallowed (linear-time regex policy)"
                            .to_string(),
                    );
                }
                if matches!(next, b'k' | b'g' | b'K' | b'G' | b'b' | b'B' | b'<' | b'>') {
                    return Err(format!(
                        "regex escape `\\{}` is disallowed (linear-time regex policy)",
                        next as char
                    ));
                }
            }
            i += 2;
            continue;
        }
        if b == b'[' {
            class_depth += 1;
            i += 1;
            // Match `fancy_regex::parse_class`: only at the outermost class (`class_depth == 1`)
            // is a leading `^` negation or leading `]` treated as a literal rather than closing.
            if class_depth == 1 {
                if bytes.get(i) == Some(&b'^') {
                    i += 1;
                }
                if bytes.get(i) == Some(&b']') {
                    i += 1;
                }
            }
            continue;
        }
        if b == b']' && class_depth > 0 {
            class_depth -= 1;
            i += 1;
            continue;
        }
        if class_depth == 0 {
            if b == b'(' && bytes.get(i + 1) == Some(&b'?') {
                let tail = &pattern[i + 2..];
                // Reject `(?#...)` comments unconditionally: `fancy_regex::optional_whitespace`
                // strips comments even when `(?x)` is off, allowing `((?#)?=a)` / `a{(?#)999999}`
                // / `(a+(?#)+)+` to bypass syntax scanners and enter the backtracking VM.
                if tail.starts_with('#') {
                    return Err(
                        "regex inline comments `(?#...)` are disallowed (linear-time regex policy)"
                            .to_string(),
                    );
                }
                if tail.starts_with('=')
                    || tail.starts_with('!')
                    || tail.starts_with("<=")
                    || tail.starts_with("<!")
                {
                    return Err(
                        "regex lookaround assertions are disallowed (linear-time regex policy)"
                            .to_string(),
                    );
                }
                if tail.starts_with('>') {
                    return Err(
                        "regex atomic groups `(?>...)` are disallowed (linear-time regex policy)"
                            .to_string(),
                    );
                }
                if tail.starts_with('(') {
                    return Err(
                        "regex conditional expressions `(?(` are disallowed (linear-time regex policy)"
                            .to_string(),
                    );
                }
                if tail.starts_with("P=") {
                    return Err(
                        "regex named backreferences `(?P=...)` are disallowed (linear-time regex policy)"
                            .to_string(),
                    );
                }
                // Fail-closed whitelist on `(?` extensions: allow only non-capturing `(?:`,
                // named capture `(?<name>` / `(?P<name>`, or strictly linear inline flags
                // `(?[imsUuR-]+[:)]` (rejecting `(?x)` and any unknown/comment extension).
                if !tail.starts_with(':') && !tail.starts_with('<') && !tail.starts_with("P<") {
                    let mut closed = false;
                    for fb in tail.bytes() {
                        if fb == b':' || fb == b')' {
                            closed = true;
                            break;
                        }
                        if fb == b'x' {
                            return Err(
                                "regex ignore-whitespace flag `(?x)` is disallowed (linear-time regex policy)"
                                    .to_string(),
                            );
                        }
                        if !matches!(fb, b'i' | b'm' | b's' | b'U' | b'u' | b'R' | b'-') {
                            return Err(
                                "unsupported regex group extension `(?...)` (linear-time regex policy)"
                                    .to_string(),
                            );
                        }
                    }
                    if !closed {
                        return Err(
                            "unterminated regex inline flag group (linear-time regex policy)"
                                .to_string(),
                        );
                    }
                }
            }
            // Reject possessive quantifiers (`*+`, `++`, `?+`, `{m,n}+`), which `fancy-regex`
            // compiles as backtracking `AtomicGroup` nodes.
            if matches!(b, b'*' | b'+' | b'?') && bytes.get(i + 1) == Some(&b'+') {
                return Err(
                    "regex possessive quantifiers are disallowed (linear-time regex policy)"
                        .to_string(),
                );
            }
            if b == b'{' {
                if let Some(close_rel) = pattern[i + 1..].find('}') {
                    let inner = &pattern[i + 1..i + 1 + close_rel];
                    let is_quantifier = !inner.is_empty()
                        && inner
                            .bytes()
                            .all(|c| c.is_ascii_digit() || c == b',' || c == b' ');
                    if is_quantifier {
                        for part in inner.split(',') {
                            let trimmed = part.trim();
                            if !trimmed.is_empty() {
                                let count = trimmed.parse::<usize>().map_err(|_| {
                                    "regex quantifier repeat count overflow".to_string()
                                })?;
                                if count > MAX_SCHEMA_REGEX_REPEAT {
                                    return Err(format!(
                                        "regex quantifier repeat count {count} exceeds maximum {MAX_SCHEMA_REGEX_REPEAT}"
                                    ));
                                }
                            }
                        }
                        let after_close = i + 1 + close_rel + 1;
                        if bytes.get(after_close) == Some(&b'+') {
                            return Err(
                                "regex possessive quantifiers `{m,n}+` are disallowed (linear-time regex policy)"
                                    .to_string(),
                            );
                        }
                    }
                }
            }
        }
        i += 1;
    }
    // Final mechanical guarantee: pattern MUST compile in Rust's strictly linear-time `regex`
    // engine within a bounded 256 KiB NFA/DFA budget (rejects any exotic backtracking syntax
    // and stacked quantifier NFA blowups such as `((((a{256}){256}){256}){256})`).
    regex::RegexBuilder::new(pattern)
        .size_limit(MAX_SCHEMA_REGEX_COMPILED_BYTES)
        .dfa_size_limit(MAX_SCHEMA_REGEX_COMPILED_BYTES)
        .build()
        .map_err(|e| format!("regex pattern rejected by linear-time engine / size cap: {e}"))?;
    Ok(())
}

fn unescape_json_pointer_segment(raw: &str, pointer: &str) -> Result<String, String> {
    if !raw.contains('~') {
        return Ok(raw.to_string());
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '~' {
            match chars.next() {
                Some('0') => out.push('~'),
                Some('1') => out.push('/'),
                _ => {
                    return Err(format!(
                        "invalid JSON Pointer escape sequence in local JSON Schema $ref `{pointer}`"
                    ));
                }
            }
        } else {
            out.push(c);
        }
    }
    Ok(out)
}

fn resolve_local_json_pointer<'a>(
    root: &'a serde_json::Value,
    pointer: &str,
) -> Result<&'a serde_json::Value, String> {
    let Some(rest) = pointer.strip_prefix('#') else {
        return Err(format!(
            "external JSON Schema $ref `{pointer}` is disabled in offline mode"
        ));
    };
    if rest.contains('%') {
        return Err(format!(
            "percent-encoded local JSON Schema $ref `{pointer}` is disallowed"
        ));
    }
    if rest.is_empty() {
        return Ok(root);
    }
    let Some(path) = rest.strip_prefix('/') else {
        return Err(format!("invalid local JSON Schema $ref `{pointer}`"));
    };
    let mut cur = root;
    for raw_seg in path.split('/') {
        let seg = unescape_json_pointer_segment(raw_seg, pointer)?;
        match cur {
            serde_json::Value::Object(map) => {
                cur = map
                    .get(&seg)
                    .ok_or_else(|| format!("unresolvable local JSON Schema $ref `{pointer}`"))?;
            }
            serde_json::Value::Array(arr) => {
                // RFC 6901 §4 canonical array index: "0" or non-zero-prefixed ASCII digits.
                let canonical_index = seg == "0"
                    || (!seg.is_empty()
                        && !seg.starts_with('0')
                        && seg.bytes().all(|b| b.is_ascii_digit()));
                if !canonical_index {
                    return Err(format!(
                        "invalid array index in JSON Schema $ref `{pointer}`"
                    ));
                }
                let idx = seg
                    .parse::<usize>()
                    .map_err(|_| format!("invalid array index in JSON Schema $ref `{pointer}`"))?;
                cur = arr
                    .get(idx)
                    .ok_or_else(|| format!("unresolvable local JSON Schema $ref `{pointer}`"))?;
            }
            _ => {
                return Err(format!("unresolvable local JSON Schema $ref `{pointer}`"));
            }
        }
    }
    Ok(cur)
}

fn is_legacy_json_schema_draft(root: &serde_json::Value) -> bool {
    root.as_object()
        .and_then(|map| map.get("$schema"))
        .and_then(|v| v.as_str())
        .is_some_and(|s| {
            let lower = s.to_ascii_lowercase();
            lower.contains("draft-04") || lower.contains("draft-03")
        })
}

fn walk_schema_ast(
    root: &serde_json::Value,
    node: &serde_json::Value,
    depth: usize,
    is_legacy_draft: bool,
    nodes: &mut usize,
    regex_count: &mut usize,
    has_refs: &mut bool,
) -> Result<(), String> {
    if depth > MAX_SCHEMA_DEPTH {
        return Err(format!(
            "JSON schema exceeds maximum nesting depth of {MAX_SCHEMA_DEPTH}"
        ));
    }
    *nodes = nodes.saturating_add(1);
    if *nodes > MAX_SCHEMA_NODES {
        return Err(format!(
            "JSON schema exceeds maximum AST node budget of {MAX_SCHEMA_NODES}"
        ));
    }
    match node {
        serde_json::Value::Object(map) => {
            if map.contains_key("$dynamicRef") || map.contains_key("$recursiveRef") {
                return Err(
                    "dynamic/recursive JSON Schema $ref keywords are disallowed".to_string()
                );
            }
            // Reject embedded subschema resource re-scoping (`$id` / `$schema` at depth > 0, or
            // Draft-04/03 `id` at depth > 0) so `#/...` JSON Pointers always resolve strictly
            // against the document root in both our AST auditor and `jsonschema`.
            if depth > 0
                && (matches!(map.get("$id"), Some(serde_json::Value::String(_)))
                    || matches!(map.get("$schema"), Some(serde_json::Value::String(_)))
                    || (is_legacy_draft
                        && matches!(map.get("id"), Some(serde_json::Value::String(_)))))
            {
                return Err(
                    "embedded subschema $id/$schema resource re-scoping is disallowed".to_string(),
                );
            }
            if let Some(serde_json::Value::String(pat)) = map.get("pattern") {
                *regex_count = regex_count.saturating_add(1);
                if *regex_count > MAX_SCHEMA_REGEX_COUNT {
                    return Err(format!(
                        "JSON schema exceeds maximum regex count of {MAX_SCHEMA_REGEX_COUNT}"
                    ));
                }
                validate_linear_regex_pattern(pat)?;
            }
            if let Some(serde_json::Value::Object(pp_map)) = map.get("patternProperties") {
                for pat in pp_map.keys() {
                    *regex_count = regex_count.saturating_add(1);
                    if *regex_count > MAX_SCHEMA_REGEX_COUNT {
                        return Err(format!(
                            "JSON schema exceeds maximum regex count of {MAX_SCHEMA_REGEX_COUNT}"
                        ));
                    }
                    validate_linear_regex_pattern(pat)?;
                }
            }
            if let Some(serde_json::Value::String(ref_str)) = map.get("$ref") {
                let _ = resolve_local_json_pointer(root, ref_str)?;
                *has_refs = true;
            }
            for v in map.values() {
                walk_schema_ast(
                    root,
                    v,
                    depth + 1,
                    is_legacy_draft,
                    nodes,
                    regex_count,
                    has_refs,
                )?;
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                walk_schema_ast(
                    root,
                    item,
                    depth + 1,
                    is_legacy_draft,
                    nodes,
                    regex_count,
                    has_refs,
                )?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[derive(Clone, Copy, Debug)]
struct ExpandedNodeCost {
    expanded_nodes: usize,
    ref_expansions: usize,
    expanded_depth: usize,
}

/// Exact memoized DP over the resolved local JSON Pointer `$ref` graph (`EG-1`).
///
/// Keyed by immutable node pointer identity (`std::ptr::from_ref(node)`) so every vertex in the
/// schema (<= `MAX_SCHEMA_NODES`) is evaluated at most once in `O(|V| + |E|)` time while
/// computing exact saturating expanded node cost, `$ref` expansion multiplicity, expanded depth,
/// and active-stack cycle detection.
fn compute_expanded_cost<'a>(
    root: &'a serde_json::Value,
    node: &'a serde_json::Value,
    visiting: &mut std::collections::HashSet<*const serde_json::Value>,
    memo: &mut HashMap<*const serde_json::Value, ExpandedNodeCost>,
) -> Result<ExpandedNodeCost, String> {
    let key = std::ptr::from_ref(node);
    if let Some(&cached) = memo.get(&key) {
        return Ok(cached);
    }
    if !visiting.insert(key) {
        return Err("cyclic local JSON Schema $ref detected".to_string());
    }

    let mut expanded_nodes: usize = 1;
    let mut ref_expansions: usize = 0;
    let mut expanded_depth: usize = 0;

    match node {
        serde_json::Value::Object(map) => {
            if let Some(serde_json::Value::String(ref_str)) = map.get("$ref") {
                let target = resolve_local_json_pointer(root, ref_str)?;
                let target_key = std::ptr::from_ref(target);
                if visiting.contains(&target_key) {
                    return Err(format!(
                        "cyclic local JSON Schema $ref detected (`{ref_str}`)"
                    ));
                }
                let target_cost = compute_expanded_cost(root, target, visiting, memo)?;
                expanded_nodes = expanded_nodes
                    .saturating_add(1)
                    .saturating_add(target_cost.expanded_nodes);
                ref_expansions = ref_expansions
                    .saturating_add(1)
                    .saturating_add(target_cost.ref_expansions);
                expanded_depth = expanded_depth.max(target_cost.expanded_depth.saturating_add(1));
            }
            for (k, v) in map {
                if k == "$ref" && v.is_string() {
                    continue;
                }
                let child_cost = compute_expanded_cost(root, v, visiting, memo)?;
                expanded_nodes = expanded_nodes.saturating_add(child_cost.expanded_nodes);
                ref_expansions = ref_expansions.saturating_add(child_cost.ref_expansions);
                expanded_depth = expanded_depth.max(child_cost.expanded_depth.saturating_add(1));
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                let child_cost = compute_expanded_cost(root, item, visiting, memo)?;
                expanded_nodes = expanded_nodes.saturating_add(child_cost.expanded_nodes);
                ref_expansions = ref_expansions.saturating_add(child_cost.ref_expansions);
                expanded_depth = expanded_depth.max(child_cost.expanded_depth.saturating_add(1));
            }
        }
        _ => {}
    }

    visiting.remove(&key);

    if expanded_nodes > MAX_SCHEMA_EXPANDED_NODES {
        return Err(format!(
            "SchemaBudgetExceeded: JSON schema expanded $ref DAG exceeds maximum expanded node budget of {MAX_SCHEMA_EXPANDED_NODES} (computed {expanded_nodes})"
        ));
    }
    if ref_expansions > MAX_SCHEMA_REF_EXPANSIONS {
        return Err(format!(
            "SchemaBudgetExceeded: JSON schema expanded $ref DAG exceeds maximum $ref expansion budget of {MAX_SCHEMA_REF_EXPANSIONS} (computed {ref_expansions})"
        ));
    }
    if expanded_depth > MAX_SCHEMA_EXPANDED_DEPTH {
        return Err(format!(
            "SchemaBudgetExceeded: JSON schema expanded $ref depth exceeds maximum depth of {MAX_SCHEMA_EXPANDED_DEPTH} (computed {expanded_depth})"
        ));
    }

    let cost = ExpandedNodeCost {
        expanded_nodes,
        ref_expansions,
        expanded_depth,
    };
    memo.insert(key, cost);
    Ok(cost)
}

/// Pre-compilation JSON Schema AST budget & acyclic local `$ref` DAG validator (`MCP-4`, `EG-1`):
/// - Max raw nesting depth `16` and max raw AST nodes `512`
/// - Exact memoized DP over resolved local `#/...` `$ref` DAGs enforcing:
///   - Zero `$ref` cycles (active-stack detection across all AST + `$ref` edges)
///   - Max expanded node weight `1024` (`MAX_SCHEMA_EXPANDED_NODES`)
///   - Max `$ref` expansion multiplicity `128` (`MAX_SCHEMA_REF_EXPANSIONS`)
///   - Max expanded depth `32` (`MAX_SCHEMA_EXPANDED_DEPTH`)
/// - Max regex patterns (`pattern` + `patternProperties`) `16`, each `<= 256` bytes and
///   linear-time DFA/NFA safe
/// - Disallows external/unresolvable/percent-encoded `$ref`, `$dynamicRef`, `$recursiveRef`,
///   and embedded subschema `$id`/`$schema` re-scoping
pub fn validate_schema_ast_budget(schema: &serde_json::Value) -> Result<(), String> {
    let mut nodes = 0usize;
    let mut regex_count = 0usize;
    let mut has_refs = false;
    let is_legacy_draft = is_legacy_json_schema_draft(schema);
    walk_schema_ast(
        schema,
        schema,
        0,
        is_legacy_draft,
        &mut nodes,
        &mut regex_count,
        &mut has_refs,
    )?;

    if !has_refs {
        return Ok(());
    }

    let mut visiting = std::collections::HashSet::with_capacity(nodes.min(MAX_SCHEMA_NODES));
    let mut memo = HashMap::with_capacity(nodes.min(MAX_SCHEMA_NODES));
    let _ = compute_expanded_cost(schema, schema, &mut visiting, &mut memo)?;
    Ok(())
}

/// Offline-only JSON Schema `$ref` retriever that refuses ALL external network/file loads.
struct OfflineOnlyRetriever;

impl Retrieve for OfflineOnlyRetriever {
    fn retrieve(
        &self,
        uri: &Uri<String>,
    ) -> Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
        Err(format!("external JSON Schema $ref {uri} is disabled in offline mode").into())
    }
}

struct CachedSchemaEntry {
    validator: Arc<Validator>,
    last_accessed: Instant,
}

/// Bounded in-memory LRU cache of compiled offline-only `jsonschema::Validator` instances
/// keyed by `sha256(schema_json)`, paired with a bounded CPU semaphore for `spawn_blocking`
/// compilation and validation (`MCP-4`).
#[derive(Debug)]
pub(crate) struct SchemaValidatorCache {
    max_entries: usize,
    entries: std::sync::Mutex<HashMap<[u8; 32], CachedSchemaEntry>>,
    cpu_permits: Arc<Semaphore>,
    exec_timeout: Duration,
    exec_timeout_count: AtomicU64,
}

impl std::fmt::Debug for CachedSchemaEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CachedSchemaEntry")
            .field("last_accessed", &self.last_accessed)
            .finish()
    }
}

impl SchemaValidatorCache {
    pub(crate) fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            entries: std::sync::Mutex::new(HashMap::new()),
            cpu_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_SCHEMA_CPU_TASKS)),
            exec_timeout: SCHEMA_CPU_EXEC_TIMEOUT,
            exec_timeout_count: AtomicU64::new(0),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_exec_timeout(mut self, timeout: Duration) -> Self {
        self.exec_timeout = timeout;
        self
    }

    #[cfg(test)]
    pub(crate) fn exec_timeout_count(&self) -> u64 {
        self.exec_timeout_count.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn available_cpu_permits(&self) -> usize {
        self.cpu_permits.available_permits()
    }

    pub(crate) fn get_or_compile(
        &self,
        schema: &serde_json::Value,
    ) -> Result<Arc<Validator>, String> {
        validate_schema_ast_budget(schema)?;

        let canonical = serde_json::to_vec(schema)
            .map_err(|e| format!("failed to serialize JSON schema: {e}"))?;
        let digest = Sha256::digest(&canonical);
        let mut key = [0u8; 32];
        key.copy_from_slice(&digest);

        let now = Instant::now();
        {
            let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = guard.get_mut(&key) {
                entry.last_accessed = now;
                return Ok(Arc::clone(&entry.validator));
            }
        }

        let compiled = jsonschema::options()
            .with_retriever(OfflineOnlyRetriever)
            .build(schema)
            .map_err(|e| format!("invalid JSON schema: {e}"))?;
        let validator = Arc::new(compiled);

        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() >= self.max_entries && !guard.contains_key(&key) {
            if let Some(lru_key) = guard
                .iter()
                .min_by_key(|(_, v)| v.last_accessed)
                .map(|(k, _)| *k)
            {
                guard.remove(&lru_key);
            }
        }
        guard.insert(
            key,
            CachedSchemaEntry {
                validator: Arc::clone(&validator),
                last_accessed: now,
            },
        );
        Ok(validator)
    }

    /// Execute a CPU-bound schema task inside the semaphore-bounded `spawn_blocking` pool under a
    /// hard wall-clock timeout (`SCHEMA_CPU_EXEC_TIMEOUT`, `EG-1`).
    ///
    /// Keeps the semaphore permit owned inside the blocking closure so a timed-out blocking task
    /// cannot release its slot early and allow unbounded extra blocking threads beyond
    /// `MAX_CONCURRENT_SCHEMA_CPU_TASKS`.
    pub(crate) async fn run_blocking_cpu_task<T, F>(
        self: &Arc<Self>,
        phase: &'static str,
        task: F,
    ) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        let permit = tokio::time::timeout(
            SCHEMA_CPU_PERMIT_TIMEOUT,
            Arc::clone(&self.cpu_permits).acquire_owned(),
        )
        .await
        .map_err(|_| "schema validation worker pool busy".to_string())?
        .map_err(|_| "schema validation worker pool closed".to_string())?;

        let exec_timeout = self.exec_timeout;
        let join = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            task()
        });

        match tokio::time::timeout(exec_timeout, join).await {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(e)) => Err(format!("schema {phase} task failed: {e}")),
            Err(_) => {
                let count = self.exec_timeout_count.fetch_add(1, Ordering::Relaxed) + 1;
                tracing::error!(
                    metric = "egress_schema_cpu_exec_timeout_total",
                    phase,
                    timeout_ms = exec_timeout.as_millis() as u64,
                    timeout_count = count,
                    "schema CPU spawn_blocking task exceeded hard wall-clock timeout"
                );
                Err(format!(
                    "schema {phase} execution timed out after {}ms",
                    exec_timeout.as_millis()
                ))
            }
        }
    }

    /// Compile (or fetch cached) JSON Schema validator inside a semaphore-bounded,
    /// wall-clock-timed `tokio::task::spawn_blocking` pool so CPU-bound schema compilation never
    /// blocks Tokio async worker threads or hangs callers (`MCP-4`, `EG-1`).
    pub(crate) async fn get_or_compile_async(
        self: &Arc<Self>,
        schema: serde_json::Value,
    ) -> Result<Arc<Validator>, String> {
        validate_schema_ast_budget(&schema)?;
        let canonical = serde_json::to_vec(&schema)
            .map_err(|e| format!("failed to serialize JSON schema: {e}"))?;
        let digest = Sha256::digest(&canonical);
        let mut key = [0u8; 32];
        key.copy_from_slice(&digest);

        let now = Instant::now();
        {
            let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = guard.get_mut(&key) {
                entry.last_accessed = now;
                return Ok(Arc::clone(&entry.validator));
            }
        }

        let cache = Arc::clone(self);
        self.run_blocking_cpu_task("compilation", move || cache.get_or_compile(&schema))
            .await?
    }

    /// Validate a JSON instance against a compiled `Validator` inside the semaphore-bounded,
    /// wall-clock-timed `tokio::task::spawn_blocking` pool (`MCP-4`, `EG-1`).
    pub(crate) async fn validate_async(
        self: &Arc<Self>,
        validator: Arc<Validator>,
        value: serde_json::Value,
    ) -> Result<Option<String>, String> {
        self.run_blocking_cpu_task("validation", move || {
            summarize_schema_errors(&validator, &value)
        })
        .await
    }
}

/// Disjoint per-vendor concurrency bulkhead pool (`4` permits per 3P vendor, never shared with 1P).
#[derive(Debug)]
pub(crate) struct VendorBulkheadPool {
    per_vendor_slots: usize,
    max_vendors: usize,
    bulkheads: std::sync::Mutex<HashMap<String, Arc<Semaphore>>>,
}

impl VendorBulkheadPool {
    pub(crate) fn new(per_vendor_slots: usize, max_vendors: usize) -> Self {
        Self {
            per_vendor_slots: per_vendor_slots.max(1),
            max_vendors: max_vendors.max(1),
            bulkheads: std::sync::Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn get_or_create(&self, vendor_id: &str) -> Arc<Semaphore> {
        let mut guard = self.bulkheads.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(sem) = guard.get(vendor_id) {
            return Arc::clone(sem);
        }
        // Evict idle vendor entries if map reaches bound so unbounded vendor_ids cannot OOM memory.
        if guard.len() >= self.max_vendors {
            let idle_key = guard
                .iter()
                .find(|(_, sem)| sem.available_permits() == self.per_vendor_slots)
                .map(|(k, _)| k.clone());
            if let Some(k) = idle_key {
                guard.remove(&k);
            }
        }
        let sem = Arc::new(Semaphore::new(self.per_vendor_slots));
        guard.insert(vendor_id.to_string(), Arc::clone(&sem));
        sem
    }
}

#[derive(Debug, Clone)]
struct McpIdempotencyEntry {
    request_hash: [u8; 32],
    vendor_id: String,
    tool_name: String,
    result_json: String,
    bytes_read: usize,
    inserted_at: Instant,
    last_accessed: Instant,
}

impl McpIdempotencyEntry {
    fn to_replay_response(&self) -> Option<EgressMcpCallResponse> {
        let result = RawValue::from_string(self.result_json.clone()).ok()?;
        // Idempotent replay MUST report $0 cost/fee/vendor_net (matching 1P external_fetch
        // in router.rs) so retries never double-bill the buyer or double-accrue the vendor.
        Some(EgressMcpCallResponse {
            vendor_id: self.vendor_id.clone(),
            tool_name: self.tool_name.clone(),
            result,
            bytes_read: self.bytes_read,
            actual_cost_micro_usdc: 0,
            protocol_fee_micro_usdc: 0,
            vendor_net_micro_usdc: 0,
            latency_ms: 0,
            idempotent_replay: true,
        })
    }
}

#[derive(Debug, Clone)]
pub(crate) enum McpIdempotencyInFlightOutcome {
    Completed(EgressMcpCallResponse),
    Failed,
}

#[derive(Debug)]
enum McpIdempotencySlot {
    InFlight {
        leader_id: u64,
        request_hash: [u8; 32],
        rx: tokio::sync::watch::Receiver<Option<McpIdempotencyInFlightOutcome>>,
    },
    Completed(McpIdempotencyEntry),
}

pub(crate) enum McpIdempotencyAcquire {
    Hit(EgressMcpCallResponse),
    Conflict,
    InFlight(tokio::sync::watch::Receiver<Option<McpIdempotencyInFlightOutcome>>),
    Leader(McpIdempotencyLeaderGuard),
}

type McpIdempotencyKey = (String, String, String, String);

/// RAII guard for an in-flight 3P MCP idempotency leader slot.
/// Dropping without calling [`Self::complete`] removes the `InFlight` slot (only if the same
/// `leader_id` still occupies it) and broadcasts `Failed` so waiting followers never hang.
pub(crate) struct McpIdempotencyLeaderGuard {
    cache: Arc<McpIdempotencyCache>,
    key: McpIdempotencyKey,
    leader_id: u64,
    request_hash: [u8; 32],
    tx: Option<tokio::sync::watch::Sender<Option<McpIdempotencyInFlightOutcome>>>,
    completed: bool,
}

impl McpIdempotencyLeaderGuard {
    pub(crate) fn complete(mut self, result_json: String, bytes_read: usize) {
        self.completed = true;
        let tx = self.tx.take();
        let now = Instant::now();
        let entry = McpIdempotencyEntry {
            request_hash: self.request_hash,
            vendor_id: self.key.1.clone(),
            tool_name: self.key.2.clone(),
            result_json,
            bytes_read,
            inserted_at: now,
            last_accessed: now,
        };
        let replay = entry.to_replay_response();
        {
            let mut guard = self.cache.entries.lock().unwrap_or_else(|e| e.into_inner());
            if replay.is_some() {
                self.cache
                    .evict_completed_if_full(&mut guard, &self.key, now);
                guard.insert(self.key.clone(), McpIdempotencySlot::Completed(entry));
            } else {
                let is_same_leader = matches!(
                    guard.get(&self.key),
                    Some(McpIdempotencySlot::InFlight { leader_id, .. }) if *leader_id == self.leader_id
                );
                if is_same_leader {
                    guard.remove(&self.key);
                }
            }
        }
        if let Some(tx) = tx {
            let outcome = match replay {
                Some(r) => McpIdempotencyInFlightOutcome::Completed(r),
                None => McpIdempotencyInFlightOutcome::Failed,
            };
            let _ = tx.send(Some(outcome));
        }
    }
}

impl Drop for McpIdempotencyLeaderGuard {
    fn drop(&mut self) {
        if !self.completed {
            {
                let mut guard = self.cache.entries.lock().unwrap_or_else(|e| e.into_inner());
                let is_same_leader = matches!(
                    guard.get(&self.key),
                    Some(McpIdempotencySlot::InFlight { leader_id, .. }) if *leader_id == self.leader_id
                );
                if is_same_leader {
                    guard.remove(&self.key);
                }
            }
            if let Some(tx) = self.tx.take() {
                let _ = tx.send(Some(McpIdempotencyInFlightOutcome::Failed));
            }
        }
    }
}

/// Bounded 5-minute LRU/TTL idempotency cache with atomic in-flight coalescing for 3P MCP calls,
/// keyed by `(caller_scope, vendor_id, tool_name, idempotency_key)`.
#[derive(Debug)]
pub(crate) struct McpIdempotencyCache {
    max_entries: usize,
    ttl: Duration,
    next_leader_id: AtomicU64,
    entries: std::sync::Mutex<HashMap<McpIdempotencyKey, McpIdempotencySlot>>,
}

impl McpIdempotencyCache {
    pub(crate) fn new(max_entries: usize, ttl: Duration) -> Self {
        Self {
            max_entries: max_entries.max(1),
            ttl,
            next_leader_id: AtomicU64::new(1),
            entries: std::sync::Mutex::new(HashMap::new()),
        }
    }

    fn evict_completed_if_full(
        &self,
        guard: &mut HashMap<McpIdempotencyKey, McpIdempotencySlot>,
        incoming_key: &McpIdempotencyKey,
        now: Instant,
    ) {
        if guard.len() >= self.max_entries && !guard.contains_key(incoming_key) {
            guard.retain(|_, slot| match slot {
                McpIdempotencySlot::Completed(e) => {
                    now.saturating_duration_since(e.inserted_at) < self.ttl
                }
                McpIdempotencySlot::InFlight { .. } => true,
            });
        }
        if guard.len() >= self.max_entries && !guard.contains_key(incoming_key) {
            if let Some(lru_key) = guard
                .iter()
                .filter_map(|(k, slot)| match slot {
                    McpIdempotencySlot::Completed(e) if k != incoming_key => {
                        Some((k, e.last_accessed))
                    }
                    _ => None,
                })
                .min_by_key(|(_, ts)| *ts)
                .map(|(k, _)| k.clone())
            {
                guard.remove(&lru_key);
            }
        }
    }

    pub(crate) fn acquire(
        self: &Arc<Self>,
        caller: &str,
        vendor_id: &str,
        tool_name: &str,
        idem_key: &str,
        request_hash: [u8; 32],
    ) -> McpIdempotencyAcquire {
        let key = (
            caller.to_string(),
            vendor_id.to_string(),
            tool_name.to_string(),
            idem_key.to_string(),
        );
        let now = Instant::now();
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let mut remove_stale = false;
        if let Some(slot) = guard.get_mut(&key) {
            match slot {
                McpIdempotencySlot::Completed(entry) => {
                    if now.saturating_duration_since(entry.inserted_at) >= self.ttl {
                        remove_stale = true;
                    } else if entry.request_hash != request_hash {
                        return McpIdempotencyAcquire::Conflict;
                    } else {
                        entry.last_accessed = now;
                        if let Some(replay) = entry.to_replay_response() {
                            return McpIdempotencyAcquire::Hit(replay);
                        }
                        remove_stale = true;
                    }
                }
                McpIdempotencySlot::InFlight {
                    request_hash: existing_hash,
                    rx,
                    ..
                } => {
                    if *existing_hash != request_hash {
                        return McpIdempotencyAcquire::Conflict;
                    }
                    return McpIdempotencyAcquire::InFlight(rx.clone());
                }
            }
        }
        if remove_stale {
            guard.remove(&key);
        }

        self.evict_completed_if_full(&mut guard, &key, now);
        let leader_id = self.next_leader_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = tokio::sync::watch::channel(None);
        guard.insert(
            key.clone(),
            McpIdempotencySlot::InFlight {
                leader_id,
                request_hash,
                rx,
            },
        );
        McpIdempotencyAcquire::Leader(McpIdempotencyLeaderGuard {
            cache: Arc::clone(self),
            key,
            leader_id,
            request_hash,
            tx: Some(tx),
            completed: false,
        })
    }
}

/// Internal request envelope for `POST /v1/egress/mcp-call`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EgressMcpCallRequest {
    pub vendor_id: String,
    pub endpoint_url: String,
    pub tool_name: String,
    #[serde(default = "default_empty_object")]
    pub arguments: serde_json::Value,
    pub input_schema: serde_json::Value,
    pub output_schema: serde_json::Value,
    pub vendor_price_micro_usdc: u64,
    #[serde(default)]
    pub max_cost_micro_usdc: Option<u64>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub max_response_bytes: Option<usize>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub caller_id: Option<String>,
    /// Optional server-side vendor auth headers (never supplied directly by untrusted buyers).
    #[serde(default)]
    pub vendor_headers: BTreeMap<String, String>,
}

fn default_empty_object() -> serde_json::Value {
    serde_json::json!({})
}

/// Response envelope returned by `POST /v1/egress/mcp-call` on valid schema-checked 2xx output.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EgressMcpCallResponse {
    pub vendor_id: String,
    pub tool_name: String,
    pub result: Box<RawValue>,
    pub bytes_read: usize,
    pub actual_cost_micro_usdc: u64,
    pub protocol_fee_micro_usdc: u64,
    pub vendor_net_micro_usdc: u64,
    pub latency_ms: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub idempotent_replay: bool,
}

impl EgressMcpCallResponse {
    pub fn result_as_value(&self) -> Result<serde_json::Value, serde_json::Error> {
        serde_json::from_str(self.result.get())
    }
}

fn is_valid_vendor_or_tool_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.bytes().all(
            |b| matches!(b, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b':'),
        )
}

fn compute_mcp_request_hash(
    endpoint_url: &str,
    tool_name: &str,
    arguments_bytes: &[u8],
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(endpoint_url.as_bytes());
    hasher.update(b"\n");
    hasher.update(tool_name.as_bytes());
    hasher.update(b"\n");
    hasher.update(arguments_bytes);
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Server-side vendor auth headers explicitly permitted in `vendor_headers` even though
/// `safe_http_fetch::is_forbidden_caller_header` strips them from untrusted buyer requests.
const ALLOWED_VENDOR_AUTH_HEADERS: &[&str] = &["authorization", "x-api-key"];

/// Streamable HTTP MCP framing headers that `vendor_headers` must never override (`EG-2`).
const FORBIDDEN_VENDOR_FRAMING_HEADERS: &[&str] = &["content-type", "accept"];

/// Returns `true` if `name` is forbidden as a 3P `vendor_headers` key (`EG-2`).
///
/// Reuses `safe_http_fetch::is_forbidden_caller_header` to fail-closed against hop-by-hop,
/// framing, smuggling, proxy, metadata, session (`mcp-session-id`, `cookie`), compression
/// (`accept-encoding`), and internal platform headers, while explicitly permitting server-side
/// vendor auth headers (`authorization`, `x-api-key`) and additionally blocking MCP framing
/// overrides (`content-type`, `accept`).
pub(crate) fn is_forbidden_vendor_header(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    if ALLOWED_VENDOR_AUTH_HEADERS.contains(&lower.as_str()) {
        return false;
    }
    FORBIDDEN_VENDOR_FRAMING_HEADERS.contains(&lower.as_str())
        || safe_http_fetch::is_forbidden_caller_header(&lower)
}

pub(crate) fn build_3p_endpoint_policy(
    endpoint_url: &str,
    timeout: Duration,
    max_response_bytes: usize,
    vendor_headers: &BTreeMap<String, String>,
    #[cfg(test)] allow_loopback: bool,
) -> Result<ExternalProviderPolicy, (StatusCode, &'static str, String)> {
    let parsed = Url::parse(endpoint_url.trim()).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            "invalid_url",
            format!("invalid 3P MCP endpoint_url: {e}"),
        )
    })?;
    let host = parsed.host_str().ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            "invalid_url",
            "3P MCP endpoint_url missing host".to_string(),
        )
    })?;
    let mut policy = ExternalProviderPolicy::new(vec![host.to_string()])
        .with_max_request_bytes(MAX_3P_MCP_REQUEST_BYTES)
        .with_max_response_bytes(max_response_bytes)
        .with_timeout(timeout)
        .with_connect_timeout(Duration::from_secs(5).min(timeout))
        .with_max_redirects(0);

    #[cfg(test)]
    if allow_loopback {
        if let Some(port) = parsed.port_or_known_default() {
            policy = policy.with_allow_loopback_for_tests(port);
        }
    }

    if vendor_headers.len() > MAX_3P_VENDOR_HEADERS {
        return Err((
            StatusCode::BAD_REQUEST,
            "too_many_headers",
            format!("vendor_headers exceeds maximum of {MAX_3P_VENDOR_HEADERS}"),
        ));
    }
    let mut seen_vendor_headers: std::collections::HashSet<String> =
        std::collections::HashSet::with_capacity(vendor_headers.len());
    for (k, v) in vendor_headers {
        let k_trim = k.trim();
        let v_trim = v.trim();
        if k_trim.is_empty()
            || k.contains(['\r', '\n'])
            || v.contains(['\r', '\n'])
            || http::header::HeaderName::from_bytes(k_trim.as_bytes()).is_err()
            || http::header::HeaderValue::from_str(v_trim).is_err()
        {
            return Err((
                StatusCode::BAD_REQUEST,
                "invalid_header",
                format!("invalid vendor header {k:?}"),
            ));
        }
        if is_forbidden_vendor_header(k_trim) {
            return Err((
                StatusCode::BAD_REQUEST,
                "forbidden_header",
                format!("vendor header {k_trim:?} is forbidden"),
            ));
        }
        let lower = k_trim.to_ascii_lowercase();
        if !seen_vendor_headers.insert(lower) {
            return Err((
                StatusCode::BAD_REQUEST,
                "invalid_header",
                format!("duplicate vendor header {k_trim:?} is not allowed"),
            ));
        }
        policy = policy.with_injected_header(k_trim.to_string(), v_trim.to_string());
    }

    policy.validate().map_err(|err| match err {
        ExternalFetchError::SafeFetch(
            SafeFetchError::ForbiddenHost(_)
            | SafeFetchError::ForbiddenAddress(_)
            | SafeFetchError::NonHttpsScheme
            | SafeFetchError::IpLiteralDisallowed
            | SafeFetchError::DisallowedPort(_)
            | SafeFetchError::EmbeddedCredentials,
        ) => (
            StatusCode::FORBIDDEN,
            "egress_blocked",
            format!("3P MCP endpoint_url blocked by SSRF policy: {err}"),
        ),
        other => (
            StatusCode::BAD_REQUEST,
            "invalid_url",
            format!("invalid 3P MCP endpoint policy: {other}"),
        ),
    })?;

    Ok(policy)
}

fn summarize_schema_errors(validator: &Validator, value: &serde_json::Value) -> Option<String> {
    let mut errs = validator.iter_errors(value);
    let first = errs.next()?;
    let path = first.instance_path.to_string();
    if path.is_empty() {
        Some(first.to_string())
    } else {
        Some(format!("at `{path}`: {first}"))
    }
}

pub(crate) fn new_vendor_circuit_breakers() -> ProviderCircuitBreakers {
    ProviderCircuitBreakers::new(
        VENDOR_CIRCUIT_BREAKER_FAILURE_THRESHOLD,
        VENDOR_CIRCUIT_BREAKER_OPEN_DURATION,
    )
}

pub(crate) async fn egress_mcp_call_handler(
    State(state): State<EgressState>,
    headers: HeaderMap,
    payload: Result<Json<EgressMcpCallRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match payload {
        Ok(json) => json,
        Err(JsonRejection::BytesRejection(err)) => {
            return error_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                "request_too_large",
                format!("request payload rejected: {err}"),
                false,
            );
        }
        Err(err) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                format!("invalid JSON request body: {err}"),
                false,
            );
        }
    };

    let vendor_id = req.vendor_id.trim();
    if !is_valid_vendor_or_tool_id(vendor_id) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "vendor_id must be 1..=128 chars of [a-zA-Z0-9_.-:]",
            false,
        );
    }
    let tool_name = req.tool_name.trim();
    if !is_valid_vendor_or_tool_id(tool_name) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "tool_name must be 1..=128 chars of [a-zA-Z0-9_.-:]",
            false,
        );
    }
    if req.max_response_bytes == Some(0) || req.timeout_ms == Some(0) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "timeout_ms and max_response_bytes must be > 0 when set",
            false,
        );
    }

    // 1. Exact zero-dust 3P fee split & buyer cost cap check (pre-dispatch, $0 charge).
    let (protocol_fee_micro_usdc, vendor_net_micro_usdc) =
        match compute_3p_fee_split(req.vendor_price_micro_usdc) {
            Ok(split) => split,
            Err(msg) => {
                return error_response(StatusCode::BAD_REQUEST, "invalid_vendor_price", msg, false);
            }
        };
    if let Some(max_cost) = req.max_cost_micro_usdc {
        if req.vendor_price_micro_usdc > max_cost {
            return error_response(
                StatusCode::PAYMENT_REQUIRED,
                "cost_limit_exceeded",
                format!(
                    "3P MCP tool `{vendor_id}:{tool_name}` price {} micro-USDC exceeds max_cost_micro_usdc {max_cost}",
                    req.vendor_price_micro_usdc
                ),
                false,
            );
        }
    }

    let idempotency_key: Option<String> = match req.idempotency_key.as_deref() {
        None => None,
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty()
                || trimmed.len() > MAX_IDEMPOTENCY_KEY_BYTES
                || trimmed.chars().any(char::is_control)
            {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    format!(
                        "idempotency_key must be 1..={MAX_IDEMPOTENCY_KEY_BYTES} non-control characters"
                    ),
                    false,
                );
            }
            Some(trimmed.to_string())
        }
    };

    let caller_scope: String = match req
        .caller_id
        .as_deref()
        .or_else(|| headers.get("x-egress-caller").and_then(|v| v.to_str().ok()))
    {
        None => "default".to_string(),
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                "default".to_string()
            } else if trimmed.len() > MAX_CALLER_ID_BYTES || trimmed.chars().any(char::is_control) {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    format!("caller_id must be <= {MAX_CALLER_ID_BYTES} non-control characters"),
                    false,
                );
            } else {
                trimmed.to_string()
            }
        }
    };

    // 2. Compile & cache offline JSON Schemas (AST-budgeted + linear-time regex + bounded
    //    `spawn_blocking`) and validate buyer `arguments` BEFORE dispatch (`MCP-4`).
    //    Invalid buyer inputs return 400 with $0 charge and ZERO vendor circuit-breaker strikes.
    let input_validator = match state
        .schema_cache
        .get_or_compile_async(req.input_schema.clone())
        .await
    {
        Ok(v) => v,
        Err(msg) => {
            return error_response_with_dispatch(
                StatusCode::BAD_REQUEST,
                "invalid_input_schema",
                msg,
                false,
                false,
                Some(0),
            );
        }
    };
    let output_validator = match state
        .schema_cache
        .get_or_compile_async(req.output_schema.clone())
        .await
    {
        Ok(v) => v,
        Err(msg) => {
            return error_response_with_dispatch(
                StatusCode::BAD_REQUEST,
                "invalid_output_schema",
                msg,
                false,
                false,
                Some(0),
            );
        }
    };
    match state
        .schema_cache
        .validate_async(input_validator, req.arguments.clone())
        .await
    {
        Ok(Some(err_detail)) => {
            return error_response_with_dispatch(
                StatusCode::BAD_REQUEST,
                "invalid_arguments",
                format!("Input failed tool schema validation ({err_detail}). Charged $0.00."),
                false,
                false,
                Some(0),
            );
        }
        Ok(None) => {}
        Err(msg) => {
            return error_response_with_dispatch(
                StatusCode::SERVICE_UNAVAILABLE,
                "schema_validation_overloaded",
                msg,
                true,
                false,
                Some(0),
            );
        }
    }

    // 3. Validate SSRF-pinned endpoint policy (HTTPS-only, zero redirects, internal hosts denied).
    let timeout_ms = req
        .timeout_ms
        .unwrap_or(MAX_3P_MCP_TIMEOUT_MS)
        .clamp(MIN_TIMEOUT_MS, MAX_3P_MCP_TIMEOUT_MS);
    let max_resp_bytes = req
        .max_response_bytes
        .unwrap_or(MAX_3P_MCP_RESPONSE_BYTES)
        .min(MAX_3P_MCP_RESPONSE_BYTES);
    let policy = match build_3p_endpoint_policy(
        &req.endpoint_url,
        Duration::from_millis(timeout_ms),
        max_resp_bytes,
        &req.vendor_headers,
        #[cfg(test)]
        state.allow_loopback_3p_for_tests,
    ) {
        Ok(p) => p,
        Err((status, code, msg)) => {
            return error_response_with_dispatch(status, code, msg, false, false, Some(0));
        }
    };

    // Collect non-empty vendor header values (and stripped Bearer tokens) so 3P
    // error details and tool result payloads can never echo vendor credentials (`F6.3`).
    let mut vendor_secrets: Vec<String> = Vec::with_capacity(req.vendor_headers.len() * 2);
    for raw_val in req.vendor_headers.values() {
        let trimmed = raw_val.trim();
        if !trimmed.is_empty() {
            vendor_secrets.push(trimmed.to_string());
            if let Some((scheme, rest)) = trimmed.split_once(char::is_whitespace) {
                if scheme.eq_ignore_ascii_case("bearer") {
                    let tok = rest.trim();
                    if !tok.is_empty() && tok != trimmed {
                        vendor_secrets.push(tok.to_string());
                    }
                }
            }
        }
    }

    // 4. Build JSON-RPC 2.0 `tools/call` payload & enforce 64 KiB body cap before network I/O.
    let rpc_body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": "1",
        "method": "tools/call",
        "params": {
            "name": tool_name,
            "arguments": req.arguments,
        }
    });
    let rpc_bytes = match serde_json::to_vec(&rpc_body) {
        Ok(b) => b,
        Err(e) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_body",
                format!("failed to serialize MCP tools/call payload: {e}"),
                false,
            );
        }
    };
    if rpc_bytes.len() > MAX_3P_MCP_REQUEST_BYTES {
        return error_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request_too_large",
            format!(
                "MCP tools/call payload ({} bytes) exceeds limit of {MAX_3P_MCP_REQUEST_BYTES} bytes",
                rpc_bytes.len()
            ),
            false,
        );
    }

    // 5. Idempotency lookup & atomic in-flight coalescing (5-min LRU scoped per
    //    caller/vendor/tool/key) BEFORE upstream dispatch.
    let request_hash = idempotency_key
        .as_ref()
        .map(|_| compute_mcp_request_hash(req.endpoint_url.trim(), tool_name, &rpc_bytes));
    let mut idempotency_guard: Option<McpIdempotencyLeaderGuard> = None;
    if let (Some(ref idem_key), Some(hash)) = (&idempotency_key, request_hash) {
        match state.mcp_idempotency_cache.acquire(
            &caller_scope,
            vendor_id,
            tool_name,
            idem_key,
            hash,
        ) {
            McpIdempotencyAcquire::Hit(cached) => {
                return (StatusCode::OK, Json(cached)).into_response();
            }
            McpIdempotencyAcquire::Conflict => {
                return error_response(
                    StatusCode::CONFLICT,
                    "idempotency_conflict",
                    "idempotency_key was already used with a different 3P MCP request payload",
                    false,
                );
            }
            McpIdempotencyAcquire::InFlight(mut rx) => {
                let waited = rx
                    .wait_for(|v| v.is_some())
                    .await
                    .ok()
                    .and_then(|v| v.clone());
                let outcome = waited.or_else(|| rx.borrow().clone());
                return match outcome {
                    Some(McpIdempotencyInFlightOutcome::Completed(cached)) => {
                        (StatusCode::OK, Json(cached)).into_response()
                    }
                    Some(McpIdempotencyInFlightOutcome::Failed) | None => {
                        error_response_with_dispatch(
                            StatusCode::SERVICE_UNAVAILABLE,
                            "idempotency_leader_failed",
                            "in-flight idempotent 3P MCP leader request did not complete; safe to retry",
                            true,
                            false,
                            Some(0),
                        )
                    }
                };
            }
            McpIdempotencyAcquire::Leader(guard) => {
                idempotency_guard = Some(guard);
            }
        }
    }

    // 6. Disjoint 3P per-vendor circuit breaker (3 consecutive faults -> 30s open).
    if let Err(remaining) = state.vendor_circuit_breakers.check_allowed(vendor_id) {
        return error_response_with_dispatch(
            StatusCode::SERVICE_UNAVAILABLE,
            "vendor_circuit_open",
            format!(
                "3P MCP vendor {vendor_id:?} circuit breaker is open ({}s remaining)",
                remaining.as_secs().max(1)
            ),
            true,
            false,
            Some(0),
        );
    }

    // 7. Disjoint 4-slot per-vendor concurrency bulkhead (never shares slots with 1P egress).
    let bulkhead = state.vendor_bulkheads.get_or_create(vendor_id);
    let Ok(_vendor_permit) = bulkhead.try_acquire_owned() else {
        return error_response_with_dispatch(
            StatusCode::SERVICE_UNAVAILABLE,
            "vendor_overloaded",
            format!("3P MCP vendor {vendor_id:?} concurrency limit reached (4 slots)"),
            true,
            false,
            Some(0),
        );
    };

    // 8. Dispatch Streamable HTTP JSON-RPC 2.0 `tools/call` (`Accept: application/json, text/event-stream`).
    let started = Instant::now();
    let outbound_dispatched = AtomicBool::new(false);
    let mcp_resp = match safe_post_mcp_json_or_single_sse_tracked(
        req.endpoint_url.trim(),
        &policy,
        &[],
        &rpc_bytes,
        Some(EGRESS_USER_AGENT),
        &outbound_dispatched,
    )
    .await
    {
        Ok(resp) => resp,
        Err(err) => {
            let dispatched = outbound_dispatched.load(Ordering::Acquire);
            if dispatched {
                state.vendor_circuit_breakers.record_failure(vendor_id);
            }
            return match err {
                McpFetchError::UnsupportedContentType(ct) => error_response_with_dispatch(
                    StatusCode::BAD_GATEWAY,
                    "invalid_mcp_content_type",
                    format!(
                        "3P MCP vendor returned unsupported Content-Type {ct:?} (expected application/json or single-frame text/event-stream); $0 charged"
                    ),
                    false,
                    dispatched,
                    Some(0),
                ),
                McpFetchError::MultiEventSse => error_response_with_dispatch(
                    StatusCode::BAD_GATEWAY,
                    "multi_event_sse_rejected",
                    "3P MCP vendor returned a multi-event SSE stream (stateless calls require JSON or a single JSON-RPC SSE frame); $0 charged",
                    false,
                    dispatched,
                    Some(0),
                ),
                McpFetchError::EmptySse => error_response_with_dispatch(
                    StatusCode::BAD_GATEWAY,
                    "empty_mcp_sse",
                    "3P MCP vendor closed text/event-stream without a JSON-RPC data frame; $0 charged",
                    true,
                    dispatched,
                    Some(0),
                ),
                McpFetchError::Fetch(ExternalFetchError::SafeFetch(SafeFetchError::HttpClient(
                    ref msg,
                ))) if msg.to_ascii_lowercase().contains("timeout")
                    || msg.to_ascii_lowercase().contains("timed out")
                    || msg.to_ascii_lowercase().contains("deadline") =>
                {
                    error_response_with_dispatch(
                        StatusCode::GATEWAY_TIMEOUT,
                        "vendor_timeout",
                        format!("3P MCP vendor {vendor_id:?} timed out; $0 charged"),
                        idempotency_key.is_some(),
                        dispatched,
                        Some(0),
                    )
                }
                McpFetchError::Fetch(ExternalFetchError::SafeFetch(
                    SafeFetchError::ForbiddenHost(_)
                    | SafeFetchError::ForbiddenAddress(_)
                    | SafeFetchError::NonHttpsScheme
                    | SafeFetchError::IpLiteralDisallowed
                    | SafeFetchError::DisallowedPort(_)
                    | SafeFetchError::EmbeddedCredentials,
                )) => error_response_with_dispatch(
                    StatusCode::FORBIDDEN,
                    "egress_blocked",
                    crate::router::redact_secrets_str(
                        &format!("3P MCP target blocked by SSRF policy: {err}"),
                        &vendor_secrets,
                    ),
                    false,
                    dispatched,
                    Some(0),
                ),
                other => error_response_with_dispatch(
                    StatusCode::BAD_GATEWAY,
                    "vendor_transport_error",
                    crate::router::redact_secrets_str(
                        &format!("3P MCP vendor {vendor_id:?} transport failed ({other}); $0 charged"),
                        &vendor_secrets,
                    ),
                    true,
                    dispatched,
                    Some(0),
                ),
            };
        }
    };

    // 9. Reject any non-2xx HTTP status with $0 buyer charge & $0 vendor payout.
    if !(200..300).contains(&mcp_resp.status) {
        state.vendor_circuit_breakers.record_failure(vendor_id);
        let (out_status, code, retryable) = if mcp_resp.status == 429 {
            (StatusCode::TOO_MANY_REQUESTS, "vendor_rate_limited", true)
        } else {
            (
                StatusCode::BAD_GATEWAY,
                "vendor_http_error",
                mcp_resp.status >= 500,
            )
        };
        return error_response_with_dispatch(
            out_status,
            code,
            format!(
                "3P MCP vendor {vendor_id:?} returned HTTP {}; $0 charged",
                mcp_resp.status
            ),
            retryable,
            true,
            Some(0),
        );
    }

    // 10. Parse JSON-RPC 2.0 response envelope, reject JSON-RPC error or `result.isError == true`,
    //     and validate output against `req.output_schema`.
    let bytes_read = mcp_resp.body.len();
    let rpc_json: serde_json::Value = match serde_json::from_slice(&mcp_resp.body) {
        Ok(v) => v,
        Err(e) => {
            state.vendor_circuit_breakers.record_failure(vendor_id);
            let framing = match mcp_resp.mode {
                McpStreamBodyMode::Json => "JSON",
                McpStreamBodyMode::SingleSseEvent => "SSE data frame",
            };
            return error_response_with_dispatch(
                StatusCode::BAD_GATEWAY,
                "invalid_mcp_json",
                crate::router::redact_secrets_str(
                    &format!(
                        "3P MCP vendor {vendor_id:?} returned invalid {framing} ({e}); $0 charged"
                    ),
                    &vendor_secrets,
                ),
                false,
                true,
                Some(0),
            );
        }
    };

    if rpc_json.get("jsonrpc").and_then(|v| v.as_str()) != Some("2.0") {
        state.vendor_circuit_breakers.record_failure(vendor_id);
        return error_response_with_dispatch(
            StatusCode::BAD_GATEWAY,
            "invalid_mcp_response",
            "3P MCP vendor response missing jsonrpc=\"2.0\"; $0 charged",
            false,
            true,
            Some(0),
        );
    }

    if let Some(rpc_err) = rpc_json.get("error") {
        if !rpc_err.is_null() {
            state.vendor_circuit_breakers.record_failure(vendor_id);
            return error_response_with_dispatch(
                StatusCode::BAD_GATEWAY,
                "vendor_rpc_error",
                format!("3P MCP vendor {vendor_id:?} returned a JSON-RPC error; $0 charged"),
                false,
                true,
                Some(0),
            );
        }
    }

    let Some(result_val) = rpc_json.get("result") else {
        state.vendor_circuit_breakers.record_failure(vendor_id);
        return error_response_with_dispatch(
            StatusCode::BAD_GATEWAY,
            "invalid_mcp_response",
            "3P MCP vendor response missing `result` field; $0 charged",
            false,
            true,
            Some(0),
        );
    };

    if result_val.get("isError").and_then(|v| v.as_bool()) == Some(true) {
        state.vendor_circuit_breakers.record_failure(vendor_id);
        return error_response_with_dispatch(
            StatusCode::BAD_GATEWAY,
            "vendor_tool_error",
            format!("3P MCP tool `{vendor_id}:{tool_name}` reported isError=true; $0 charged"),
            false,
            true,
            Some(0),
        );
    }

    // Validate `result.structuredContent` when present, else validate `result` directly
    // inside the bounded `spawn_blocking` worker pool (`MCP-4`).
    let schema_target = result_val
        .get("structuredContent")
        .unwrap_or(result_val)
        .clone();
    match state
        .schema_cache
        .validate_async(output_validator, schema_target)
        .await
    {
        Ok(Some(err_detail)) => {
            state.vendor_circuit_breakers.record_failure(vendor_id);
            return error_response_with_dispatch(
                StatusCode::BAD_GATEWAY,
                "output_schema_violation",
                crate::router::redact_secrets_str(
                    &format!(
                        "3P MCP tool `{vendor_id}:{tool_name}` output failed output_schema validation ({err_detail}); $0 charged"
                    ),
                    &vendor_secrets,
                ),
                false,
                true,
                Some(0),
            );
        }
        Ok(None) => {}
        Err(msg) => {
            return error_response_with_dispatch(
                StatusCode::SERVICE_UNAVAILABLE,
                "schema_validation_overloaded",
                msg,
                true,
                true,
                Some(0),
            );
        }
    }

    state.vendor_circuit_breakers.record_success(vendor_id);

    let mut sanitized_result = result_val.clone();
    if !vendor_secrets.is_empty() {
        redact_json_value_secrets(&mut sanitized_result, &vendor_secrets);
    }
    let result_json = match serde_json::to_string(&sanitized_result) {
        Ok(s) => {
            if vendor_secrets.is_empty() {
                s
            } else {
                let redacted_bytes =
                    crate::router::redact_secrets_bytes(s.clone().into_bytes(), &vendor_secrets);
                match String::from_utf8(redacted_bytes) {
                    Ok(candidate)
                        if serde_json::from_str::<serde_json::Value>(&candidate).is_ok() =>
                    {
                        candidate
                    }
                    _ => s,
                }
            }
        }
        Err(e) => {
            return error_response_with_dispatch(
                StatusCode::INTERNAL_SERVER_ERROR,
                "serialization_error",
                format!("failed to serialize validated MCP result: {e}"),
                false,
                true,
                Some(0),
            );
        }
    };
    let raw_result = match RawValue::from_string(result_json.clone()) {
        Ok(r) => r,
        Err(e) => {
            return error_response_with_dispatch(
                StatusCode::INTERNAL_SERVER_ERROR,
                "serialization_error",
                format!("failed to wrap validated MCP result: {e}"),
                false,
                true,
                Some(0),
            );
        }
    };

    let latency_ms = started.elapsed().as_millis() as u64;
    if let Some(guard) = idempotency_guard.take() {
        guard.complete(result_json, bytes_read);
    }

    (
        StatusCode::OK,
        Json(EgressMcpCallResponse {
            vendor_id: vendor_id.to_string(),
            tool_name: tool_name.to_string(),
            result: raw_result,
            bytes_read,
            actual_cost_micro_usdc: req.vendor_price_micro_usdc,
            protocol_fee_micro_usdc,
            vendor_net_micro_usdc,
            latency_ms,
            idempotent_replay: false,
        }),
    )
        .into_response()
}

fn redact_json_value_secrets(val: &mut serde_json::Value, secrets: &[String]) {
    match val {
        serde_json::Value::String(s) => {
            let redacted = crate::router::redact_secrets_str(s, secrets);
            if redacted != *s {
                *s = redacted;
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                redact_json_value_secrets(item, secrets);
            }
        }
        serde_json::Value::Object(map) => {
            let orig = std::mem::take(map);
            for (k, mut v) in orig {
                let rk = crate::router::redact_secrets_str(&k, secrets);
                redact_json_value_secrets(&mut v, secrets);
                map.insert(rk, v);
            }
        }
        _ => {}
    }
}
