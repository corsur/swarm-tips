//! Canonical schemas and hashes for composable Lean proof environments.
//!
//! The wire representation deliberately uses only strings, integers, booleans,
//! arrays, and objects. [`canonical_json`] therefore implements the RFC 8785
//! rules relevant to this schema without accepting floating-point values.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub const SCHEMA_VERSION: &str = "swarm.lean-proof-registry/v1";
pub const CHALLENGE_SCHEMA_VERSION: &str = "swarm.lean-challenge/v1";
pub const MODULE_ID_PREFIX: &str = "sha256:";
pub const APACHE_2_0: &str = "Apache-2.0";
pub const GENERATED_MODULE_PREFIX: &str = "SwarmProofs.Generated.H";
pub const ALLOWED_SWARM_LIBRARY_IMPORTS: &[&str] = &[
    "SwarmProofs.Chains.BSD.Defs.V1",
    "SwarmProofs.Chains.BSD.Defs.V2",
    "SwarmProofs.Chains.BoolFourier.Defs.V1",
    "SwarmProofs.Chains.BoolFourier.Defs.V2",
    "SwarmProofs.Chains.BoundedGaps.Defs.V1",
    "SwarmProofs.Chains.Circuits.Defs.V1",
    "SwarmProofs.Chains.Collatz.Defs.V1",
    "SwarmProofs.Chains.Condorcet.Defs.V1",
    "SwarmProofs.Chains.EFX.Defs.V1",
    "SwarmProofs.Chains.KRW.Defs.V1",
    "SwarmProofs.Chains.KochenSpecker.Defs.V1",
    "SwarmProofs.Chains.NavierStokes.Defs.V1",
    "SwarmProofs.Chains.PlanarJacobian.Defs.V1",
    "SwarmProofs.Chains.ProtocolMath.Defs.V1",
    "SwarmProofs.Chains.ProtocolMath.Defs.V2",
    "SwarmProofs.Chains.ProtocolMath.Defs.V3",
    "SwarmProofs.Chains.ProtocolMath.Defs.V4",
    "SwarmProofs.Chains.QuantumCircuits.Defs.V1",
    "SwarmProofs.Chains.QuantumInfo.Defs.V1",
    "SwarmProofs.Chains.RHAnalytic.Defs.V1",
    "SwarmProofs.Chains.RHLagarias.Defs.V1",
    "SwarmProofs.Chains.Smale.Defs.V1",
    "SwarmProofs.Chains.YangMills.Defs.V1",
    "SwarmProofs.Chains.Zauner.Defs.V1",
];
pub const ALLOWED_AXIOMS: &[&str] = &["propext", "Classical.choice", "Quot.sound"];
pub const MAX_DIRECT_DEPENDENCIES: usize = 64;
pub const MAX_TRANSITIVE_DEPENDENCIES: usize = 1024;
pub const MAX_DEPENDENCY_DEPTH: usize = 64;
pub const MAX_CLOSURE_SOURCE_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalPackage {
    pub name: String,
    pub repository: String,
    pub revision: String,
    pub subdirectory: Option<String>,
    pub license: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvironmentLock {
    pub schema: String,
    pub name: String,
    pub toolchain: String,
    pub mathlib_revision: String,
    pub policy_version: u32,
    pub registry_schema: String,
    pub allowed_import_roots: Vec<String>,
    pub external_packages: Vec<ExternalPackage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleStatus {
    Active,
    Deprecated,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleVerification {
    pub lean_kernel: bool,
    pub axiom_audit: bool,
    pub independent_kernel: bool,
    pub axioms: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofModuleManifest {
    pub schema: String,
    /// `sha256:<hex>`; omitted from the hashed preimage when deriving the id.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub module_id: String,
    pub module_name: String,
    pub theorem_name: String,
    pub theorem_signature: String,
    pub environment_id: String,
    pub source_sha256: String,
    pub source_url: String,
    pub source_bytes: u64,
    pub direct_dependencies: Vec<String>,
    pub originating_task_id: String,
    pub originating_network: String,
    pub author_wallet: String,
    pub license: String,
    pub verification: ModuleVerification,
    pub status: ModuleStatus,
    pub replacement: Option<String>,
    pub title: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyBundle {
    pub schema: String,
    pub environment_id: String,
    /// Complete dependency closure in deterministic topological order.
    pub modules: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChallengeManifest {
    pub schema: String,
    pub statement_sha256: String,
    pub policy_version: u32,
    pub environment_id: String,
    pub dependency_bundle_id: String,
    pub reuse_license: String,
    pub reusable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromotionCandidate {
    pub schema: String,
    pub task_id: String,
    pub campaign_id: String,
    pub network: String,
    pub author_wallet: String,
    pub artifact_sha256: String,
    pub statement: String,
    pub proof_source: String,
    pub challenge: ChallengeManifest,
    pub direct_dependencies: Vec<String>,
    pub dependency_closure: Vec<String>,
    pub exact_imports: Vec<String>,
    pub verification_axioms: Vec<String>,
    pub status: String,
}

pub struct GeneratedModule {
    pub source: String,
    pub theorem_name: String,
    pub theorem_signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryManifest {
    pub schema: String,
    pub environments: Vec<EnvironmentRecord>,
    pub modules: Vec<ProofModuleManifest>,
    pub aliases: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvironmentRecord {
    pub environment_id: String,
    pub lock: EnvironmentLock,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub frozen_library_modules: BTreeMap<String, String>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RegistryError {
    #[error("canonical proof-registry JSON does not permit floating-point numbers")]
    FloatingPoint,
    #[error("canonical proof-registry JSON permits safe integers only")]
    UnsafeInteger,
    #[error("serialization failed: {0}")]
    Serialization(String),
    #[error("invalid sha256 identifier `{0}`")]
    InvalidIdentifier(String),
    #[error("module `{0}` is unknown")]
    UnknownModule(String),
    #[error("module `{0}` is not active")]
    InactiveModule(String),
    #[error("dependency cycle at module `{0}`")]
    Cycle(String),
    #[error("dependency environment mismatch for module `{0}`")]
    EnvironmentMismatch(String),
    #[error("dependency closure exceeds a registry limit")]
    ClosureLimit,
    #[error("invalid proof registry: {0}")]
    InvalidRegistry(String),
}

/// Validate every identity and reference before a registry is trusted by an
/// API, attester, runner, publisher, or discovery surface.
pub fn validate_registry(registry: &RegistryManifest) -> Result<(), RegistryError> {
    if registry.schema != SCHEMA_VERSION {
        return Err(RegistryError::InvalidRegistry(
            "unexpected registry schema".into(),
        ));
    }
    let mut environments = BTreeSet::new();
    for environment in &registry.environments {
        for (mod_name, mod_hash) in &environment.frozen_library_modules {
            validate_id(mod_hash)?;
            if !is_canonical_frozen_module_name(mod_name) {
                return Err(RegistryError::InvalidRegistry(format!(
                    "noncanonical frozen library module name `{mod_name}`"
                )));
            }
        }
        if environment.lock.schema != "swarm.lean-environment/v1"
            || environment.lock.registry_schema != SCHEMA_VERSION
            || environment.lock.policy_version != 4
            || environment_id(&environment.lock)? != environment.environment_id
            || !environments.insert(environment.environment_id.as_str())
        {
            return Err(RegistryError::InvalidRegistry(format!(
                "invalid or duplicate environment {}",
                environment.environment_id
            )));
        }
    }

    let mut modules = BTreeMap::new();
    for module in &registry.modules {
        validate_id(&module.module_id)?;
        let mut canonical_dependencies = module.direct_dependencies.clone();
        canonical_dependencies.sort();
        canonical_dependencies.dedup();
        if module.schema != SCHEMA_VERSION
            || module_id(module)? != module.module_id
            || generated_module_name(&module.module_id)? != module.module_name
            || module.license != APACHE_2_0
            || !module.verification.lean_kernel
            || !module.verification.axiom_audit
            || !module.verification.independent_kernel
            || module.verification.axioms.iter().any(|axiom| {
                !["propext", "Classical.choice", "Quot.sound"].contains(&axiom.as_str())
            })
            || module.direct_dependencies.len() > MAX_DIRECT_DEPENDENCIES
            || module.direct_dependencies != canonical_dependencies
            || module.source_bytes == 0
            || module.source_sha256.len() != 64
            || !module
                .source_sha256
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            || !environments.contains(module.environment_id.as_str())
            || modules.insert(module.module_id.as_str(), module).is_some()
        {
            return Err(RegistryError::InvalidRegistry(format!(
                "invalid or duplicate module {}",
                module.module_id
            )));
        }
    }

    for module in &registry.modules {
        resolve_historical_bundle(
            registry,
            &module.environment_id,
            std::slice::from_ref(&module.module_id),
        )?;
        for dependency in &module.direct_dependencies {
            let target = modules.get(dependency.as_str()).ok_or_else(|| {
                RegistryError::InvalidRegistry(format!("unknown dependency {dependency}"))
            })?;
            if target.environment_id != module.environment_id {
                return Err(RegistryError::EnvironmentMismatch(dependency.clone()));
            }
        }
        if let Some(replacement) = module.replacement.as_ref() {
            validate_id(replacement)?;
            if !modules.contains_key(replacement.as_str()) || replacement == &module.module_id {
                return Err(RegistryError::InvalidRegistry(format!(
                    "invalid replacement {replacement}"
                )));
            }
        }
    }
    for (alias, module_id) in &registry.aliases {
        if alias.trim().is_empty() || !modules.contains_key(module_id.as_str()) {
            return Err(RegistryError::InvalidRegistry(format!(
                "invalid alias {alias}"
            )));
        }
    }
    Ok(())
}

fn is_canonical_frozen_module_name(name: &str) -> bool {
    let parts: Vec<&str> = name.split('.').collect();
    if parts.len() != 5 {
        return false;
    }
    if parts[0] != "SwarmProofs" || parts[1] != "Chains" || parts[3] != "Defs" {
        return false;
    }
    let chain = parts[2];
    let ver = parts[4];
    !chain.is_empty()
        && chain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && ver
            .strip_prefix('V')
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

pub const FROZEN_V1_DEFS_GOLDEN_HASHES: &[(&str, &str, &str)] = &[
    (
        "SwarmProofs.Chains.BSD.Defs.V1",
        "SwarmProofs/Chains/BSD/Defs/V1.lean",
        "sha256:c2c3edf31528a5287c992f26b010140c99dd10536ec1cd7527041545222e704d",
    ),
    (
        "SwarmProofs.Chains.BoolFourier.Defs.V1",
        "SwarmProofs/Chains/BoolFourier/Defs/V1.lean",
        "sha256:c2dc1cb8e6f53729d1a47bb6bac2156d1c411c0b2ddb19526347e685bf467c09",
    ),
    (
        "SwarmProofs.Chains.Circuits.Defs.V1",
        "SwarmProofs/Chains/Circuits/Defs/V1.lean",
        "sha256:00cd43b77425913085d1a1d8ab6d2664c5857ee7495a5c1b5b89e798ceef667d",
    ),
    (
        "SwarmProofs.Chains.NavierStokes.Defs.V1",
        "SwarmProofs/Chains/NavierStokes/Defs/V1.lean",
        "sha256:74ee21968d313a9d67b8900f478a0da591c0ad38565eab01915637e8d17489ed",
    ),
    (
        "SwarmProofs.Chains.ProtocolMath.Defs.V1",
        "SwarmProofs/Chains/ProtocolMath/Defs/V1.lean",
        "sha256:b262371196d872e244cd60b44dabfd3654f10a247ad75226e85bc9d55bb40e5c",
    ),
    (
        "SwarmProofs.Chains.QuantumInfo.Defs.V1",
        "SwarmProofs/Chains/QuantumInfo/Defs/V1.lean",
        "sha256:9b0d768bdd78bdc3e84efa900022b1c94e6e0a8aef3f84b57e7d19dc471ee8b4",
    ),
    (
        "SwarmProofs.Chains.RHAnalytic.Defs.V1",
        "SwarmProofs/Chains/RHAnalytic/Defs/V1.lean",
        "sha256:5777771ee0a643240cb1f6d84994658c0008dd04ea32ae665c560a48329dfbe6",
    ),
    (
        "SwarmProofs.Chains.RHLagarias.Defs.V1",
        "SwarmProofs/Chains/RHLagarias/Defs/V1.lean",
        "sha256:c590bd97d7b40f604c9a258c6f2c9197ab64d24036cea0ecee34b91efa873300",
    ),
];

/// Enforce append-only immutability of `frozen_library_modules` across registry revisions:
/// every frozen environment and `SwarmProofs.Chains.*.Defs.V<N>` entry present in `base`
/// must remain present in `head` with the exact same SHA-256 digest (new `V<N+1>` modules may be added).
pub fn validate_frozen_defs_append_only(
    base: &RegistryManifest,
    head: &RegistryManifest,
) -> Result<(), RegistryError> {
    validate_registry(base)?;
    validate_registry(head)?;
    for base_env in &base.environments {
        let Some(head_env) = head
            .environments
            .iter()
            .find(|env| env.environment_id == base_env.environment_id)
        else {
            return Err(RegistryError::InvalidRegistry(format!(
                "frozen environment {} was deleted from registry",
                base_env.environment_id
            )));
        };
        for (mod_name, base_hash) in &base_env.frozen_library_modules {
            match head_env.frozen_library_modules.get(mod_name) {
                None => {
                    return Err(RegistryError::InvalidRegistry(format!(
                        "frozen library module `{mod_name}` was deleted from environment {}",
                        base_env.environment_id
                    )));
                }
                Some(head_hash) if head_hash != base_hash => {
                    return Err(RegistryError::InvalidRegistry(format!(
                        "frozen library module `{mod_name}` hash mutated from {base_hash} to {head_hash}; add a new V<N+1> module instead"
                    )));
                }
                Some(_) => {}
            }
        }
    }
    Ok(())
}

/// Validate that every frozen shared library module under `<package_root>/SwarmProofs`
/// is listed in `frozen_library_modules` and matches its SHA-256 digest byte-for-byte.
pub fn validate_frozen_library_modules(
    package_root: &Path,
    registry: &RegistryManifest,
) -> Result<(), RegistryError> {
    let swarm_dir = package_root.join("SwarmProofs");
    if !swarm_dir.is_dir() {
        return Err(RegistryError::InvalidRegistry(format!(
            "missing SwarmProofs directory under {}",
            package_root.display()
        )));
    }
    let mut disk_modules: BTreeMap<String, String> = BTreeMap::new();
    let mut stack = vec![swarm_dir];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|e| {
            RegistryError::InvalidRegistry(format!("failed reading {}: {e}", dir.display()))
        })?;
        for entry in entries {
            let entry = entry.map_err(|e| {
                RegistryError::InvalidRegistry(format!("directory entry error: {e}"))
            })?;
            let path = entry.path();
            let ft = entry
                .file_type()
                .map_err(|e| RegistryError::InvalidRegistry(format!("file_type error: {e}")))?;
            if ft.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|s| s.to_str()) != Some("lean") {
                continue;
            }
            let rel = path
                .strip_prefix(package_root)
                .map_err(|e| RegistryError::InvalidRegistry(e.to_string()))?;
            let rel_slash = rel.to_string_lossy().replace('\\', "/");
            if rel_slash == "SwarmProofs/Registry.lean"
                || rel_slash.starts_with("SwarmProofs/Generated/")
            {
                continue;
            }
            let Some(stem) = rel_slash.strip_suffix(".lean") else {
                continue;
            };
            let mod_name = stem.replace('/', ".");
            if !is_canonical_frozen_module_name(&mod_name) {
                return Err(RegistryError::InvalidRegistry(format!(
                    "unversioned or noncanonical library file on disk: {rel_slash}"
                )));
            }
            let bytes = std::fs::read(&path).map_err(|e| {
                RegistryError::InvalidRegistry(format!("failed reading {}: {e}", path.display()))
            })?;
            let sha = format!("{MODULE_ID_PREFIX}{}", sha256_hex(&bytes));
            disk_modules.insert(mod_name, sha);
        }
    }
    if disk_modules.is_empty() {
        return Err(RegistryError::InvalidRegistry(
            "no frozen Defs/V*.lean modules found under SwarmProofs/Chains".into(),
        ));
    }

    let lock_path = package_root.join("environment-lock.json");
    if lock_path.is_file() {
        let lock_bytes = std::fs::read(&lock_path).map_err(|e| {
            RegistryError::InvalidRegistry(format!("failed reading {}: {e}", lock_path.display()))
        })?;
        let disk_lock: EnvironmentLock = serde_json::from_slice(&lock_bytes).map_err(|e| {
            RegistryError::InvalidRegistry(format!("invalid environment-lock.json: {e}"))
        })?;
        let expected_env_id = environment_id(&disk_lock)?;
        let Some(matched_env) = registry
            .environments
            .iter()
            .find(|env| env.environment_id == expected_env_id)
        else {
            return Err(RegistryError::InvalidRegistry(format!(
                "registry.json missing environment {expected_env_id} from environment-lock.json"
            )));
        };
        if matched_env.lock != disk_lock {
            return Err(RegistryError::InvalidRegistry(
                "registry.json environment lock differs from environment-lock.json".into(),
            ));
        }
        if matched_env.frozen_library_modules != disk_modules {
            return Err(RegistryError::InvalidRegistry(
                "registry.json EnvironmentRecord frozen_library_modules mismatch with Defs/V*.lean on disk"
                    .into(),
            ));
        }
    } else {
        let Some(active_env) = registry
            .environments
            .iter()
            .rfind(|env| env.lock.policy_version == 4)
        else {
            return Err(RegistryError::InvalidRegistry(
                "registry.json contains no policy_version=4 environment".into(),
            ));
        };
        if active_env.frozen_library_modules != disk_modules {
            return Err(RegistryError::InvalidRegistry(
                "registry.json EnvironmentRecord frozen_library_modules mismatch with Defs/V*.lean on disk"
                    .into(),
            ));
        }
    }

    Ok(())
}

/// RFC-8785-style canonical JSON for the proof-registry schema.
///
/// Object keys are sorted recursively, arrays keep their semantic order, and
/// floating-point values are rejected. `serde_json` supplies the required JSON
/// string escaping and integer formatting.
pub fn canonical_json<T: Serialize>(value: &T) -> Result<Vec<u8>, RegistryError> {
    let value = serde_json::to_value(value)
        .map_err(|error| RegistryError::Serialization(error.to_string()))?;
    let mut output = String::new();
    write_canonical(&value, &mut output)?;
    Ok(output.into_bytes())
}

fn write_canonical(value: &Value, output: &mut String) -> Result<(), RegistryError> {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
            output.push('{');
            for (index, (key, child)) in entries.into_iter().enumerate() {
                if index != 0 {
                    output.push(',');
                }
                output.push_str(
                    &serde_json::to_string(key)
                        .map_err(|e| RegistryError::Serialization(e.to_string()))?,
                );
                output.push(':');
                write_canonical(child, output)?;
            }
            output.push('}');
        }
        Value::Array(values) => {
            output.push('[');
            for (index, child) in values.iter().enumerate() {
                if index != 0 {
                    output.push(',');
                }
                write_canonical(child, output)?;
            }
            output.push(']');
        }
        Value::Number(number) => {
            if number.is_f64() {
                return Err(RegistryError::FloatingPoint);
            }
            const MAX_SAFE: u64 = 9_007_199_254_740_991;
            let safe = number
                .as_i64()
                .map(|n| n.unsigned_abs() <= MAX_SAFE)
                .or_else(|| number.as_u64().map(|n| n <= MAX_SAFE))
                .unwrap_or(false);
            if !safe {
                return Err(RegistryError::UnsafeInteger);
            }
            output.push_str(&number.to_string());
        }
        other => output.push_str(
            &serde_json::to_string(other)
                .map_err(|e| RegistryError::Serialization(e.to_string()))?,
        ),
    }
    Ok(())
}

pub fn sha256_id<T: Serialize>(value: &T) -> Result<String, RegistryError> {
    let digest = Sha256::digest(canonical_json(value)?);
    Ok(format!("{MODULE_ID_PREFIX}{}", hex_lower(&digest)))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex_lower(&Sha256::digest(bytes))
}

pub fn environment_id(lock: &EnvironmentLock) -> Result<String, RegistryError> {
    sha256_id(lock)
}

pub fn bundle_id(bundle: &DependencyBundle) -> Result<String, RegistryError> {
    sha256_id(bundle)
}

pub fn challenge_commitment(manifest: &ChallengeManifest) -> Result<[u8; 32], RegistryError> {
    Ok(Sha256::digest(canonical_json(manifest)?).into())
}

pub fn module_id(manifest: &ProofModuleManifest) -> Result<String, RegistryError> {
    #[derive(Serialize)]
    struct Identity<'a> {
        schema: &'a str,
        theorem_name: &'a str,
        theorem_signature: &'a str,
        environment_id: &'a str,
        source_sha256: &'a str,
        source_bytes: u64,
        direct_dependencies: &'a [String],
        originating_task_id: &'a str,
        originating_network: &'a str,
        author_wallet: &'a str,
        license: &'a str,
    }
    // Catalog fields are deliberately excluded. The generated import and
    // source URL are derived after the ID exists; status/replacement/title/
    // summary and verification evidence may change without mutating the
    // immutable proof identity.
    sha256_id(&Identity {
        schema: &manifest.schema,
        theorem_name: &manifest.theorem_name,
        theorem_signature: &manifest.theorem_signature,
        environment_id: &manifest.environment_id,
        source_sha256: &manifest.source_sha256,
        source_bytes: manifest.source_bytes,
        direct_dependencies: &manifest.direct_dependencies,
        originating_task_id: &manifest.originating_task_id,
        originating_network: &manifest.originating_network,
        author_wallet: &manifest.author_wallet,
        license: &manifest.license,
    })
}

pub fn generated_module_name(module_id: &str) -> Result<String, RegistryError> {
    let hex = validate_id(module_id)?;
    Ok(format!("{GENERATED_MODULE_PREFIX}{hex}"))
}

pub const FORBIDDEN_SHARED_WORD_TOKENS: &[&str] = &[
    "axiom",
    "sorry",
    "sorryAx",
    "admit",
    "unsafe",
    "partial",
    "opaque",
    "meta",
    "constant",
    "extern",
    "implemented_by",
    "csimp",
    "macro",
    "macro_rules",
    "syntax",
    "elab",
    "elab_rules",
    "command_elab",
    "term_elab",
    "notation",
    "infix",
    "infixl",
    "infixr",
    "prefix",
    "postfix",
    "attribute",
    "deriving",
    "variable",
    "run_tac",
    "run_cmd",
    "run_elab",
    "by_elab",
    "native_decide",
    "ofReduceBool",
    "trustCompiler",
    "instance",
    "class",
    "initialize",
    "builtin_initialize",
    "unif_hint",
    "declare_syntax_cat",
    "simproc",
    "namespace",
    "section",
    "end",
    "dbg_trace",
    "throwError",
    "throwErrorAt",
    "throwNamedError",
    "throwNamedErrorAt",
    "logNamedError",
    "logNamedErrorAt",
    "logNamedWarning",
    "logNamedWarningAt",
];

pub const FORBIDDEN_SHARED_SUBSTRINGS: &[&str] = &[
    "@[",
    "#eval",
    "#check",
    "#print",
    "#reduce",
    "#synth",
    "Macro.trace",
    "println!",
];

pub const FORBIDDEN_PROOF_WORD_TOKENS: &[&str] = &["local", "scoped", "open", "export"];

/// Exact Lean 4 `Init/Meta/Defs.lean` `isLetterLike` predicate.
fn is_lean_letter_like(c: char) -> bool {
    let v = c as u32;
    ((0x03b1..=0x03c9).contains(&v) && v != 0x03bb) // Lower Greek except `λ`
        || ((0x0391..=0x03a9).contains(&v) && v != 0x03a0 && v != 0x03a3) // Upper Greek except `Π`, `Σ`
        || (0x03ca..=0x03fb).contains(&v) // Coptic letters
        || (0x1f00..=0x1ffe).contains(&v) // Polytonic Greek Extended
        || (0x2100..=0x214f).contains(&v) // Letterlike Symbols
        || (0x1d49c..=0x1d59f).contains(&v) // Mathematical Script / Double-struck / Fraktur
        || ((0x00c0..=0x00ff).contains(&v) && v != 0x00d7 && v != 0x00f7) // Latin-1 Supplement letters except `×`, `÷`
        || (0x0100..=0x017f).contains(&v) // Latin Extended-A
}

/// Exact Lean 4 `Init/Meta/Defs.lean` `isSubScriptAlnum` predicate
/// (excludes `'₊'` U+208A and `'₋'` U+208B).
fn is_lean_subscript_alnum(c: char) -> bool {
    let v = c as u32;
    (0x2080..=0x2089).contains(&v)
        || (0x2090..=0x209c).contains(&v)
        || (0x1d62..=0x1d6a).contains(&v)
        || v == 0x2c7c
}

fn is_lean_id_first(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || is_lean_letter_like(c)
}

fn is_lean_id_rest(c: char) -> bool {
    is_lean_id_first(c)
        || c.is_ascii_digit()
        || matches!(c, '\'' | '!' | '?')
        || is_lean_subscript_alnum(c)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum TokenMode {
    #[default]
    None,
    Ident,
    Number,
}

const INTERP_STRING_KEYWORDS: &[&str] = &[
    "dbg_trace",
    "throwError",
    "throwErrorAt",
    "throwNamedError",
    "throwNamedErrorAt",
    "logNamedError",
    "logNamedErrorAt",
    "logNamedWarning",
    "logNamedWarningAt",
];

fn is_interp_ident(ident: &str) -> bool {
    ident.ends_with('!') || INTERP_STRING_KEYWORDS.contains(&ident)
}

#[derive(Debug, Clone, Default)]
struct LexTokenState {
    mode: TokenMode,
    number_end: usize,
    prev_was_ident_dot: bool,
    prev_was_backtick: bool,
    prev_was_closed_guillemet: bool,
    prev_was_interp_prefix: bool,
    ident_buf: String,
    ident_overflowed: bool,
    ident_last_was_bang: bool,
}

impl LexTokenState {
    fn current_ident_is_interp(&self) -> bool {
        self.mode == TokenMode::Ident
            && (self.ident_last_was_bang
                || (!self.ident_overflowed
                    && INTERP_STRING_KEYWORDS.contains(&self.ident_buf.as_str())))
    }

    fn is_interp_prefix(&self) -> bool {
        self.prev_was_interp_prefix || self.current_ident_is_interp()
    }

    fn clear_all(&mut self) {
        self.mode = TokenMode::None;
        self.number_end = 0;
        self.prev_was_ident_dot = false;
        self.prev_was_backtick = false;
        self.prev_was_closed_guillemet = false;
        self.prev_was_interp_prefix = false;
        self.ident_buf.clear();
        self.ident_overflowed = false;
        self.ident_last_was_bang = false;
    }

    fn on_whitespace_or_comment(&mut self) {
        let keep_interp = self.is_interp_prefix();
        self.mode = TokenMode::None;
        self.number_end = 0;
        self.prev_was_ident_dot = false;
        self.prev_was_backtick = false;
        self.prev_was_closed_guillemet = false;
        self.prev_was_interp_prefix = keep_interp;
        self.ident_buf.clear();
        self.ident_overflowed = false;
        self.ident_last_was_bang = false;
    }

    fn finish_guillemet(&mut self, content: &str) {
        self.mode = TokenMode::None;
        self.number_end = 0;
        self.prev_was_ident_dot = false;
        self.prev_was_backtick = false;
        self.prev_was_closed_guillemet = true;
        self.prev_was_interp_prefix = is_interp_ident(content);
        self.ident_buf.clear();
        self.ident_overflowed = false;
        self.ident_last_was_bang = false;
    }

    fn start_number(&mut self, end: usize) {
        self.clear_all();
        self.mode = TokenMode::Number;
        self.number_end = end;
    }

    fn can_start_char_literal(&self) -> bool {
        self.mode == TokenMode::None
    }

    fn can_start_raw_string(&self) -> bool {
        self.mode == TokenMode::None && !self.prev_was_ident_dot && !self.prev_was_backtick
    }

    fn advance_char(&mut self, ch: char) {
        if ch.is_whitespace() {
            self.on_whitespace_or_comment();
            return;
        }
        match self.mode {
            TokenMode::Ident => {
                if is_lean_id_rest(ch) {
                    if self.ident_buf.len() + ch.len_utf8() <= 32 {
                        self.ident_buf.push(ch);
                    } else {
                        self.ident_overflowed = true;
                    }
                    self.ident_last_was_bang = ch == '!';
                    self.prev_was_ident_dot = false;
                    self.prev_was_backtick = false;
                    self.prev_was_closed_guillemet = false;
                    self.prev_was_interp_prefix = false;
                } else {
                    self.mode = TokenMode::None;
                    self.ident_buf.clear();
                    self.ident_overflowed = false;
                    self.ident_last_was_bang = false;
                    self.prev_was_ident_dot = ch == '.';
                    self.prev_was_backtick = ch == '`';
                    self.prev_was_closed_guillemet = false;
                    self.prev_was_interp_prefix = false;
                }
            }
            TokenMode::None => {
                if is_lean_id_first(ch) {
                    self.mode = TokenMode::Ident;
                    self.ident_buf.clear();
                    if ch.len_utf8() <= 32 {
                        self.ident_buf.push(ch);
                        self.ident_overflowed = false;
                    } else {
                        self.ident_overflowed = true;
                    }
                    self.ident_last_was_bang = false;
                    self.prev_was_ident_dot = false;
                    self.prev_was_backtick = false;
                    self.prev_was_closed_guillemet = false;
                    self.prev_was_interp_prefix = false;
                } else {
                    let after_guillemet = self.prev_was_closed_guillemet;
                    self.mode = TokenMode::None;
                    self.ident_buf.clear();
                    self.ident_overflowed = false;
                    self.ident_last_was_bang = false;
                    self.prev_was_ident_dot = after_guillemet && ch == '.';
                    self.prev_was_backtick = ch == '`';
                    self.prev_was_closed_guillemet = false;
                    self.prev_was_interp_prefix = after_guillemet && ch == '!';
                }
            }
            TokenMode::Number => {
                self.clear_all();
            }
        }
    }
}

/// Scan a Lean 4 numeric literal starting at `bytes[idx]` matching Lean 4's
/// `Lean.Parser.numberFnAux`.
fn scan_lean_number_len(bytes: &[u8], idx: usize) -> usize {
    let len = bytes.len();
    if idx >= len || !bytes[idx].is_ascii_digit() {
        return 0;
    }
    if bytes[idx] == b'0' && idx + 1 < len {
        match bytes[idx + 1] {
            b'x' | b'X' => {
                let mut j = idx + 2;
                while j < len && (bytes[j].is_ascii_hexdigit() || bytes[j] == b'_') {
                    j += 1;
                }
                if j > idx + 2 {
                    return j - idx;
                }
            }
            b'b' | b'B' => {
                let mut j = idx + 2;
                while j < len && matches!(bytes[j], b'0' | b'1' | b'_') {
                    j += 1;
                }
                if j > idx + 2 {
                    return j - idx;
                }
            }
            b'o' | b'O' => {
                let mut j = idx + 2;
                while j < len && (matches!(bytes[j], b'0'..=b'7') || bytes[j] == b'_') {
                    j += 1;
                }
                if j > idx + 2 {
                    return j - idx;
                }
            }
            _ => {}
        }
    }
    let mut j = idx + 1;
    while j < len && (bytes[j].is_ascii_digit() || bytes[j] == b'_') {
        j += 1;
    }
    if j < len && bytes[j] == b'.' && bytes.get(j + 1) != Some(&b'.') {
        if bytes.get(j + 1).is_some_and(u8::is_ascii_digit) {
            j += 1;
            while j < len && (bytes[j].is_ascii_digit() || bytes[j] == b'_') {
                j += 1;
            }
        } else if matches!(bytes.get(j + 1), Some(b'e' | b'E')) {
            let mut k = j + 2;
            if matches!(bytes.get(k), Some(b'+' | b'-')) {
                k += 1;
            }
            if bytes.get(k).is_some_and(u8::is_ascii_digit) {
                k += 1;
                while k < len && (bytes[k].is_ascii_digit() || bytes[k] == b'_') {
                    k += 1;
                }
                return k - idx;
            }
        }
    }
    if matches!(bytes.get(j), Some(b'e' | b'E')) {
        let mut k = j + 1;
        if matches!(bytes.get(k), Some(b'+' | b'-')) {
            k += 1;
        }
        if bytes.get(k).is_some_and(u8::is_ascii_digit) {
            k += 1;
            while k < len && (bytes[k].is_ascii_digit() || bytes[k] == b'_') {
                k += 1;
            }
            j = k;
        }
    }
    j - idx
}

fn match_lean_char_literal(chars: &[(usize, char)], idx: usize) -> Option<usize> {
    if idx + 2 < chars.len() {
        let c1 = chars[idx + 1].1;
        if c1 != '\'' && c1 != '\\' && chars[idx + 2].1 == '\'' {
            return Some(3);
        }
    }
    if idx + 3 < chars.len() && chars[idx + 1].1 == '\\' {
        let esc = chars[idx + 2].1;
        if esc != '\n' && esc != '\r' && chars[idx + 3].1 == '\'' {
            return Some(4);
        }
        if esc == 'x'
            && idx + 5 < chars.len()
            && chars[idx + 3].1.is_ascii_hexdigit()
            && chars[idx + 4].1.is_ascii_hexdigit()
            && chars[idx + 5].1 == '\''
        {
            return Some(6);
        }
        if esc == 'u'
            && idx + 7 < chars.len()
            && (3..=6).all(|k| chars[idx + k].1.is_ascii_hexdigit())
            && chars[idx + 7].1 == '\''
        {
            return Some(8);
        }
    }
    None
}

/// Strip Lean `--` line comments and nested `/- ... -/` block comments while blanking
/// string and character literal interiors so `"--"` / `"/-"` / `'-'` / `'/'` never spoof comments.
/// Fails closed on unclosed `/-`, unclosed string/char literals, or interpolated strings `s!"..."`.
pub fn strip_lean_comments(source: &str) -> Result<String, RegistryError> {
    let mut out = String::with_capacity(source.len());
    let mut block_depth = 0usize;
    let mut tok = LexTokenState::default();
    let bytes = source.as_bytes();
    let chars: Vec<(usize, char)> = source.char_indices().collect();
    let mut idx = 0usize;
    while idx < chars.len() {
        if tok.mode == TokenMode::Number {
            let end_idx = tok.number_end;
            while idx < end_idx {
                out.push(chars[idx].1);
                idx += 1;
            }
            tok.clear_all();
            continue;
        }
        let (byte_pos, ch) = chars[idx];
        let next_ch = chars.get(idx + 1).map(|(_, c)| *c);
        if block_depth > 0 {
            if ch == '/' && next_ch == Some('-') {
                block_depth += 1;
                out.push_str("  ");
                idx += 2;
                continue;
            }
            if ch == '-' && next_ch == Some('/') {
                block_depth -= 1;
                out.push_str("  ");
                idx += 2;
                if block_depth == 0 {
                    tok.on_whitespace_or_comment();
                }
                continue;
            }
            out.push(if ch == '\n' { '\n' } else { ' ' });
            idx += 1;
            continue;
        }
        if ch == '/' && next_ch == Some('-') {
            block_depth = 1;
            out.push_str("  ");
            tok.on_whitespace_or_comment();
            idx += 2;
            continue;
        }
        if ch == '-' && next_ch == Some('-') {
            while idx < chars.len() && chars[idx].1 != '\n' {
                out.push(' ');
                idx += 1;
            }
            tok.on_whitespace_or_comment();
            continue;
        }
        if tok.mode == TokenMode::None && ch.is_ascii_digit() {
            let num_len = scan_lean_number_len(bytes, byte_pos);
            if num_len > 0 {
                tok.start_number(idx + num_len);
                continue;
            }
        }
        // Raw string literal `r#*"..."#*` (0+ `#`) when `r` is not part of an identifier,
        // not continuing a dotted identifier (`a.r` / `«a».r`), and not after `` ` ``:
        if ch == 'r' && tok.can_start_raw_string() {
            let mut hash_count = 0usize;
            while chars.get(idx + 1 + hash_count).map(|(_, c)| *c) == Some('#') {
                hash_count += 1;
            }
            if chars.get(idx + 1 + hash_count).map(|(_, c)| *c) == Some('"') {
                out.push('r');
                for _ in 0..hash_count {
                    out.push('#');
                }
                out.push('"');
                idx += 2 + hash_count;
                let mut closed = false;
                while idx < chars.len() {
                    let c = chars[idx].1;
                    if c == '"'
                        && (1..=hash_count)
                            .all(|k| chars.get(idx + k).map(|(_, hc)| *hc) == Some('#'))
                    {
                        out.push('"');
                        for _ in 0..hash_count {
                            out.push('#');
                        }
                        idx += 1 + hash_count;
                        closed = true;
                        break;
                    }
                    out.push(if c == '\n' { '\n' } else { ' ' });
                    idx += 1;
                }
                if !closed {
                    return Err(RegistryError::Serialization(
                        "unclosed Lean raw string literal in promotion source".into(),
                    ));
                }
                tok.clear_all();
                continue;
            }
        }
        if ch == '"' {
            if tok.is_interp_prefix() {
                return Err(RegistryError::Serialization(
                    "interpolated Lean string literal is not permitted in promotion source".into(),
                ));
            }
            out.push('"');
            idx += 1;
            let mut closed = false;
            while idx < chars.len() {
                let c = chars[idx].1;
                if c == '\\' {
                    out.push(' ');
                    idx += 1;
                    if idx >= chars.len() {
                        return Err(RegistryError::Serialization(
                            "unclosed Lean string literal in promotion source".into(),
                        ));
                    }
                    let esc = chars[idx].1;
                    out.push(if esc == '\n' { '\n' } else { ' ' });
                    idx += 1;
                    continue;
                }
                if c == '"' {
                    out.push('"');
                    idx += 1;
                    closed = true;
                    break;
                }
                out.push(if c == '\n' { '\n' } else { ' ' });
                idx += 1;
            }
            if !closed {
                return Err(RegistryError::Serialization(
                    "unclosed Lean string literal in promotion source".into(),
                ));
            }
            tok.clear_all();
            continue;
        }
        if ch == '«' {
            if out.chars().next_back().is_some_and(is_lean_id_rest) {
                out.push(' ');
            }
            idx += 1;
            let mut buf = String::new();
            let mut closed = false;
            while idx < chars.len() {
                let c = chars[idx].1;
                if c == '\n' || c == '«' {
                    return Err(RegistryError::Serialization(
                        "unclosed or malformed Lean guillemet identifier in promotion source"
                            .into(),
                    ));
                }
                if c == '»' {
                    idx += 1;
                    closed = true;
                    break;
                }
                buf.push(c);
                idx += 1;
            }
            if !closed || buf.is_empty() {
                return Err(RegistryError::Serialization(
                    "unclosed or empty Lean guillemet identifier in promotion source".into(),
                ));
            }
            if buf
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '\''))
            {
                out.push_str(&buf);
            } else {
                for _ in buf.chars() {
                    out.push('_');
                }
            }
            if chars
                .get(idx)
                .is_some_and(|(_, nc)| is_lean_id_rest(*nc) || *nc == '«')
            {
                out.push(' ');
            }
            tok.finish_guillemet(&buf);
            continue;
        }
        if ch == '»' {
            return Err(RegistryError::Serialization(
                "unmatched closing Lean guillemet `»` in promotion source".into(),
            ));
        }
        let prev_is_tsum_op = idx > 0 && matches!(chars[idx - 1].1, '∑' | '∏');
        if ch == '\'' && tok.can_start_char_literal() && prev_is_tsum_op {
            out.push('\'');
            out.push(' ');
            tok.clear_all();
            idx += 1;
            continue;
        }
        if ch == '\'' && tok.can_start_char_literal() {
            let Some(lit_len) = match_lean_char_literal(&chars, idx) else {
                return Err(RegistryError::Serialization(
                    "unclosed or malformed Lean character literal in promotion source".into(),
                ));
            };
            if lit_len == 3 && chars[idx + 1].1 == '\n' {
                out.push_str(" \n ");
            } else {
                out.push('\'');
                for _ in 0..lit_len.saturating_sub(2) {
                    out.push(' ');
                }
                out.push('\'');
            }
            idx += lit_len;
            tok.clear_all();
            continue;
        }
        out.push(ch);
        tok.advance_char(ch);
        idx += 1;
    }
    if block_depth != 0 {
        return Err(RegistryError::Serialization(
            "unclosed Lean block comment `/-` in promotion source".into(),
        ));
    }
    Ok(out)
}

fn has_lean_word_token(stripped_code: &str, forbidden: &[&str]) -> bool {
    stripped_code
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '\'')
        .filter(|tok| !tok.is_empty())
        .any(|tok| forbidden.contains(&tok))
}

fn has_forbidden_promotion_tokens(stripped_combined: &str, stripped_proof: &str) -> bool {
    FORBIDDEN_SHARED_SUBSTRINGS
        .iter()
        .any(|sub| stripped_combined.contains(sub))
        || has_lean_word_token(stripped_combined, FORBIDDEN_SHARED_WORD_TOKENS)
        || has_lean_word_token(stripped_proof, FORBIDDEN_PROOF_WORD_TOKENS)
}

fn consume_header_comment_line(line: &str, block_depth: &mut usize) -> bool {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut saw_code = false;
    while i < bytes.len() {
        if *block_depth > 0 {
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'-' {
                *block_depth = block_depth.saturating_add(1);
                i += 2;
            } else if i + 1 < bytes.len() && bytes[i] == b'-' && bytes[i + 1] == b'/' {
                *block_depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'-' && bytes[i + 1] == b'-' {
            break;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'-' {
            *block_depth = 1;
            i += 2;
            continue;
        }
        saw_code = true;
        break;
    }
    !saw_code
}

fn is_valid_lean_module_ident(s: &str) -> bool {
    if s.is_empty() || matches!(s, "all" | "in" | "renaming" | "hiding" | "scoped") {
        return false;
    }
    s.split('.').all(|seg| {
        let mut chars = seg.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        (first.is_alphabetic() || first == '_')
            && chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '\'' | '!' | '?'))
    })
}

/// Build the deterministic, namespaced source promoted from a verified task.
/// The namespace uses the statement+proof payload hash, avoiding a circular
/// dependency between published bytes and the manifest-derived module ID.
pub fn compose_generated_module(
    candidate: &PromotionCandidate,
) -> Result<GeneratedModule, RegistryError> {
    if candidate.challenge.policy_version != 4
        || candidate.challenge.reuse_license != APACHE_2_0
        || !candidate.challenge.reusable
        || !candidate
            .proof_source
            .lines()
            .take(5)
            .any(|line| line.contains("SPDX-License-Identifier: Apache-2.0"))
    {
        return Err(RegistryError::Serialization(
            "promotion candidate violates the reusable policy".into(),
        ));
    }
    let combined = format!("{}\n{}", candidate.statement, candidate.proof_source);
    let stripped_stmt_code = strip_lean_comments(&candidate.statement)?;
    let stripped_proof_code = strip_lean_comments(&candidate.proof_source)?;
    let stripped_combined_code = format!("{stripped_stmt_code}\n{stripped_proof_code}");
    if has_forbidden_promotion_tokens(&stripped_combined_code, &stripped_proof_code) {
        return Err(RegistryError::Serialization(
            "promotion source contains a forbidden declaration or command".into(),
        ));
    }
    let payload_hash = sha256_hex(combined.as_bytes());
    let namespace = format!("SwarmProofs.Generated.ArtifactH{payload_hash}");
    let mut imports = candidate.exact_imports.clone();
    imports.sort();
    imports.dedup();
    for import in &imports {
        if !import.starts_with(GENERATED_MODULE_PREFIX) {
            return Err(RegistryError::Serialization(format!(
                "noncanonical dependency import `{import}`"
            )));
        }
    }
    let mut swarm_library_imports = BTreeSet::new();
    let mut collect_and_strip_imports = |source: &str| -> Result<String, RegistryError> {
        let mut lines = Vec::new();
        let mut in_header = true;
        let mut block_depth = 0usize;
        for line in source.lines() {
            if in_header {
                let started_in_block_comment = block_depth > 0;
                if consume_header_comment_line(line, &mut block_depth) {
                    lines.push(line);
                    continue;
                }
                if !started_in_block_comment && block_depth == 0 {
                    let trimmed = line.trim_start();
                    if let Some(rest) = trimmed
                        .strip_prefix("import")
                        .filter(|r| r.starts_with(char::is_whitespace))
                    {
                        // S05-P0-03: Reject any header `import` line carrying
                        // comment, string, guillemet, or statement delimiters
                        // (`import Mathlib /-`, `import Mathlib -- "`, etc.) so
                        // stripping an import line can NEVER open/close comments
                        // or flip string polarity.
                        if rest.contains("/-")
                            || rest.contains("-/")
                            || rest.contains("--")
                            || rest.contains('"')
                            || rest.contains('\'')
                            || rest.contains('«')
                            || rest.contains('»')
                            || rest.contains(';')
                        {
                            return Err(RegistryError::Serialization(
                                "malformed header `import` line containing comment or string delimiter"
                                    .into(),
                            ));
                        }
                        let modules: Vec<&str> = rest.split_whitespace().collect();
                        if modules.is_empty()
                            || !modules.iter().all(|m| is_valid_lean_module_ident(m))
                        {
                            return Err(RegistryError::Serialization(
                                "malformed header `import` module identifier in promotion source"
                                    .into(),
                            ));
                        }
                        for mod_name in modules {
                            if mod_name.starts_with(GENERATED_MODULE_PREFIX) {
                                if !imports.iter().any(|allowed| allowed == mod_name) {
                                    return Err(RegistryError::Serialization(format!(
                                        "undeclared generated dependency import `{mod_name}`"
                                    )));
                                }
                            } else if mod_name.starts_with("SwarmProofs") {
                                if !ALLOWED_SWARM_LIBRARY_IMPORTS.contains(&mod_name) {
                                    return Err(RegistryError::Serialization(format!(
                                        "noncanonical SwarmProofs import `{mod_name}`"
                                    )));
                                }
                                swarm_library_imports.insert(mod_name.to_string());
                            }
                        }
                        continue;
                    }
                }
                in_header = false;
            }
            lines.push(line);
        }
        Ok(lines.join("\n"))
    };
    let stripped_statement = collect_and_strip_imports(&candidate.statement)?;
    let stripped_proof = collect_and_strip_imports(&candidate.proof_source)?;

    // S05-P0-03 defense-in-depth: Re-run full-file comment/string stripping and
    // forbidden-token + non-header `import` verification AFTER stripping header
    // imports so post-strip source can NEVER uncover hidden declarations.
    let rechecked_stmt_code = strip_lean_comments(&stripped_statement)?;
    let rechecked_proof_code = strip_lean_comments(&stripped_proof)?;
    if has_lean_word_token(&rechecked_stmt_code, &["import"])
        || has_lean_word_token(&rechecked_proof_code, &["import"])
    {
        return Err(RegistryError::Serialization(
            "promotion source contains non-header `import`".into(),
        ));
    }
    let rechecked_combined_code = format!("{rechecked_stmt_code}\n{rechecked_proof_code}");
    if has_forbidden_promotion_tokens(&rechecked_combined_code, &rechecked_proof_code) {
        return Err(RegistryError::Serialization(
            "promotion source contains a forbidden declaration or command".into(),
        ));
    }

    let mut source = String::from(
        "/-\nCopyright 2026 Swarm Tips contributors\nSPDX-License-Identifier: Apache-2.0\n-/\n\nimport Mathlib\nimport Zeta23\n",
    );
    for lib_import in &swarm_library_imports {
        source.push_str(&format!("import {lib_import}\n"));
    }
    for import in imports {
        source.push_str(&format!("import {import}\n"));
    }
    source.push_str(&format!(
        "\nnamespace {namespace}\n\n{stripped_statement}\n\n{stripped_proof}\n\nend {namespace}\n"
    ));
    let (declares_disproof, is_negated_proof) = detect_proof_entry_polarity(&rechecked_proof_code);
    let entry_name = if declares_disproof {
        "disproof"
    } else {
        "proof"
    };
    let theorem_signature = if is_negated_proof {
        format!("theorem {namespace}.{entry_name} : ¬ {namespace}.statementProp")
    } else {
        format!("theorem {namespace}.{entry_name} : {namespace}.statementProp")
    };
    Ok(GeneratedModule {
        source,
        theorem_name: format!("{namespace}.{entry_name}"),
        theorem_signature,
    })
}

fn decl_matches_entry_name(trimmed_line: &str, entry_name: &str) -> bool {
    let mut rest = trimmed_line;
    for modifier in ["private", "protected", "noncomputable"] {
        if let Some(after) = rest.strip_prefix(modifier) {
            if after.starts_with(char::is_whitespace) {
                rest = after.trim_start();
            }
        }
    }
    for kw in ["theorem", "lemma", "def"] {
        if let Some(after_kw) = rest.strip_prefix(kw) {
            if !after_kw.starts_with(char::is_whitespace) {
                continue;
            }
            let after_ws = after_kw.trim_start();
            if let Some(after_name) = after_ws.strip_prefix(entry_name) {
                if after_name.is_empty()
                    || after_name
                        .chars()
                        .next()
                        .is_some_and(|c| !c.is_alphanumeric() && c != '_' && c != '\'')
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Detect whether comment-stripped Lean proof source declares `disproof` or a
/// negated `proof` entry point (`¬ statementProp`, `Not statementProp`,
/// `Not (statementProp)`, `statementProp → False`, `statementProp -> False`),
/// joining multiline declaration headers up to `:=` (exclusive) so multiline
/// signatures are handled accurately while `¬` inside proof bodies is ignored.
fn detect_proof_entry_polarity(stripped_proof_code: &str) -> (bool, bool) {
    let lines: Vec<&str> = stripped_proof_code.lines().collect();
    let declares_disproof = lines
        .iter()
        .any(|line| decl_matches_entry_name(line.trim_start(), "disproof"));
    if declares_disproof {
        return (true, true);
    }

    for (start_idx, line) in lines.iter().enumerate() {
        if !decl_matches_entry_name(line.trim_start(), "proof") {
            continue;
        }
        let mut header = String::new();
        for &cur in &lines[start_idx..] {
            if let Some((before_assign, _)) = cur.split_once(":=") {
                header.push_str(before_assign);
                header.push(' ');
                break;
            }
            header.push_str(cur);
            header.push(' ');
        }
        let normalized = header.split_whitespace().collect::<Vec<_>>().join(" ");
        let sig_part = normalized
            .split_once(':')
            .map_or(normalized.as_str(), |(_, rhs)| rhs);
        if sig_part.contains('¬')
            || sig_part.contains("Not statementProp")
            || sig_part.contains("Not (statementProp)")
            || sig_part.contains("statementProp → False")
            || sig_part.contains("statementProp -> False")
        {
            return (false, true);
        }
    }

    (false, false)
}

/// Automatically promote a verified promotion candidate into a target registry.
///
/// Validates the candidate's hashes, schemas, and axioms, resolves its dependency closure,
/// generates the namespaced Lean module file, inserts the manifest into the registry,
/// sorts the registry modules deterministically, and validates the entire registry.
///
/// Idempotent: if the module is already present with identical identity, the existing
/// record is returned without re-activating yanked/revoked modules.
pub fn preview_autopromote_manifest(
    candidate: &PromotionCandidate,
    registry: &RegistryManifest,
    public_base_url: &str,
) -> Result<(ProofModuleManifest, GeneratedModule), RegistryError> {
    if candidate.schema != "swarm.lean-promotion-candidate/v1"
        || candidate.status != "verified_pending_finalization"
        || candidate.task_id.is_empty()
        || candidate.campaign_id.is_empty()
        || candidate.network.is_empty()
        || candidate.author_wallet.is_empty()
        || sha256_hex(candidate.proof_source.as_bytes()) != candidate.artifact_sha256
        || sha256_hex(candidate.statement.as_bytes()) != candidate.challenge.statement_sha256
        || candidate.challenge.schema != CHALLENGE_SCHEMA_VERSION
        || candidate.challenge.policy_version != 4
        || !candidate.challenge.reusable
        || candidate.challenge.reuse_license != APACHE_2_0
        || candidate
            .verification_axioms
            .iter()
            .any(|axiom| !ALLOWED_AXIOMS.contains(&axiom.as_str()))
    {
        return Err(RegistryError::InvalidRegistry(
            "candidate hashes, schema, status, or unallowed axioms do not match".into(),
        ));
    }
    if !registry
        .environments
        .iter()
        .any(|environment| environment.environment_id == candidate.challenge.environment_id)
    {
        return Err(RegistryError::EnvironmentMismatch(
            candidate.challenge.environment_id.clone(),
        ));
    }
    let mut direct_dependencies = candidate.direct_dependencies.clone();
    direct_dependencies.sort();
    direct_dependencies.dedup();
    let bundle = resolve_bundle(
        registry,
        &candidate.challenge.environment_id,
        &direct_dependencies,
    )?;
    if bundle.modules != candidate.dependency_closure
        || bundle_id(&bundle)? != candidate.challenge.dependency_bundle_id
        || candidate.exact_imports
            != bundle
                .modules
                .iter()
                .map(|id| generated_module_name(id))
                .collect::<Result<Vec<_>, _>>()?
    {
        return Err(RegistryError::InvalidRegistry(
            "candidate dependency closure or challenge does not match".into(),
        ));
    }

    let generated = compose_generated_module(candidate)?;
    let source_sha256 = sha256_hex(generated.source.as_bytes());
    let mut manifest = ProofModuleManifest {
        schema: SCHEMA_VERSION.into(),
        module_id: String::new(),
        module_name: String::new(),
        theorem_name: generated.theorem_name.clone(),
        theorem_signature: generated.theorem_signature.clone(),
        environment_id: candidate.challenge.environment_id.clone(),
        source_sha256,
        source_url: String::new(),
        source_bytes: generated.source.len() as u64,
        direct_dependencies,
        originating_task_id: candidate.task_id.clone(),
        originating_network: candidate.network.clone(),
        author_wallet: candidate.author_wallet.clone(),
        license: APACHE_2_0.into(),
        verification: ModuleVerification {
            lean_kernel: true,
            axiom_audit: true,
            independent_kernel: true,
            axioms: candidate.verification_axioms.clone(),
        },
        status: ModuleStatus::Active,
        replacement: None,
        title: format!("Reusable proof from task {}", candidate.task_id),
        summary: "Kernel checked, not mathematical peer review.".into(),
    };
    manifest.module_id = module_id(&manifest)?;
    manifest.module_name = generated_module_name(&manifest.module_id)?;
    let id_hex = manifest
        .module_id
        .strip_prefix("sha256:")
        .ok_or_else(|| RegistryError::InvalidIdentifier(manifest.module_id.clone()))?;
    manifest.source_url = format!(
        "{}/modules/{id_hex}.lean",
        public_base_url.trim_end_matches('/')
    );

    Ok((manifest, generated))
}

pub fn autopromote_candidate(
    candidate: &PromotionCandidate,
    registry: &mut RegistryManifest,
    package_root: &Path,
    public_base_url: &str,
) -> Result<ProofModuleManifest, RegistryError> {
    let (manifest, generated) = preview_autopromote_manifest(candidate, registry, public_base_url)?;

    if let Some(existing) = registry
        .modules
        .iter()
        .find(|existing| existing.module_id == manifest.module_id)
    {
        if module_id(existing)? != manifest.module_id {
            return Err(RegistryError::InvalidRegistry(
                "module id collision with different manifest".into(),
            ));
        }
        let existing_path =
            package_root.join(format!("{}.lean", existing.module_name.replace('.', "/")));
        if let Ok(bytes) = std::fs::read(&existing_path) {
            if bytes != generated.source.as_bytes() {
                return Err(RegistryError::InvalidRegistry(
                    "existing immutable module bytes differ".into(),
                ));
            }
        }
        return Ok(existing.clone());
    }

    let relative = format!("{}.lean", manifest.module_name.replace('.', "/"));
    let output = package_root.join(PathBuf::from(relative));
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).map_err(|e| RegistryError::Serialization(e.to_string()))?;
    }
    std::fs::write(&output, &generated.source)
        .map_err(|e| RegistryError::Serialization(e.to_string()))?;

    registry.modules.push(manifest.clone());
    registry
        .modules
        .sort_by(|left, right| left.module_id.cmp(&right.module_id));
    validate_registry(registry)?;
    Ok(manifest)
}

fn validate_id(value: &str) -> Result<&str, RegistryError> {
    let Some(hex) = value.strip_prefix(MODULE_ID_PREFIX) else {
        return Err(RegistryError::InvalidIdentifier(value.to_string()));
    };
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(RegistryError::InvalidIdentifier(value.to_string()));
    }
    Ok(hex)
}

/// Resolve a frozen active dependency closure in deterministic topological
/// order. Direct dependency order is irrelevant; module ids are sorted before
/// traversal and every manifest's dependency ids are likewise sorted.
pub fn resolve_bundle(
    registry: &RegistryManifest,
    environment: &str,
    direct: &[String],
) -> Result<DependencyBundle, RegistryError> {
    resolve_bundle_with_status(registry, environment, direct, true)
}

/// Resolve a frozen historical closure without applying current discovery
/// status. This is for inspection and replay only; new campaign creation must
/// always use [`resolve_bundle`].
pub fn resolve_historical_bundle(
    registry: &RegistryManifest,
    environment: &str,
    direct: &[String],
) -> Result<DependencyBundle, RegistryError> {
    resolve_bundle_with_status(registry, environment, direct, false)
}

fn resolve_bundle_with_status(
    registry: &RegistryManifest,
    environment: &str,
    direct: &[String],
    require_active: bool,
) -> Result<DependencyBundle, RegistryError> {
    if direct.len() > MAX_DIRECT_DEPENDENCIES {
        return Err(RegistryError::ClosureLimit);
    }
    let modules: BTreeMap<&str, &ProofModuleManifest> = registry
        .modules
        .iter()
        .map(|module| (module.module_id.as_str(), module))
        .collect();
    let mut visiting = BTreeSet::new();
    let mut visited = BTreeSet::new();
    let mut ordered = Vec::new();
    let mut roots = direct.to_vec();
    roots.sort();
    roots.dedup();
    for module_id in roots {
        visit(
            &module_id,
            environment,
            &modules,
            &mut visiting,
            &mut visited,
            &mut ordered,
            0,
            require_active,
        )?;
    }
    let source_bytes = ordered.iter().try_fold(0u64, |total, id| {
        let module = modules
            .get(id.as_str())
            .ok_or_else(|| RegistryError::UnknownModule(id.clone()))?;
        total
            .checked_add(module.source_bytes)
            .ok_or(RegistryError::ClosureLimit)
    })?;
    if ordered.len() > MAX_TRANSITIVE_DEPENDENCIES || source_bytes > MAX_CLOSURE_SOURCE_BYTES {
        return Err(RegistryError::ClosureLimit);
    }
    Ok(DependencyBundle {
        schema: SCHEMA_VERSION.to_string(),
        environment_id: environment.to_string(),
        modules: ordered,
    })
}

#[allow(clippy::too_many_arguments)]
fn visit(
    id: &str,
    environment: &str,
    modules: &BTreeMap<&str, &ProofModuleManifest>,
    visiting: &mut BTreeSet<String>,
    visited: &mut BTreeSet<String>,
    ordered: &mut Vec<String>,
    depth: usize,
    require_active: bool,
) -> Result<(), RegistryError> {
    validate_id(id)?;
    if depth > MAX_DEPENDENCY_DEPTH {
        return Err(RegistryError::ClosureLimit);
    }
    if visited.contains(id) {
        return Ok(());
    }
    if !visiting.insert(id.to_string()) {
        return Err(RegistryError::Cycle(id.to_string()));
    }
    let module = modules
        .get(id)
        .ok_or_else(|| RegistryError::UnknownModule(id.to_string()))?;
    if require_active && module.status != ModuleStatus::Active {
        return Err(RegistryError::InactiveModule(id.to_string()));
    }
    if module.environment_id != environment {
        return Err(RegistryError::EnvironmentMismatch(id.to_string()));
    }
    let mut dependencies = module.direct_dependencies.clone();
    dependencies.sort();
    dependencies.dedup();
    for dependency in dependencies {
        visit(
            &dependency,
            environment,
            modules,
            visiting,
            visited,
            ordered,
            depth.saturating_add(1),
            require_active,
        )?;
    }
    visiting.remove(id);
    visited.insert(id.to_string());
    ordered.push(id.to_string());
    Ok(())
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        output.push(char::from(HEX[usize::from(byte >> 4)]));
        output.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verification() -> ModuleVerification {
        ModuleVerification {
            lean_kernel: true,
            axiom_audit: true,
            independent_kernel: true,
            axioms: vec!["Classical.choice".to_string()],
        }
    }

    fn module(id: &str, deps: &[&str], status: ModuleStatus) -> ProofModuleManifest {
        ProofModuleManifest {
            schema: SCHEMA_VERSION.to_string(),
            module_id: id.to_string(),
            module_name: generated_module_name(id).unwrap(),
            theorem_name: "result".to_string(),
            theorem_signature: "True".to_string(),
            environment_id:
                "sha256:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"
                    .to_string(),
            source_sha256: "a".repeat(64),
            source_url: "https://storage.googleapis.com/example/module.lean".to_string(),
            source_bytes: 10,
            direct_dependencies: deps.iter().map(|value| (*value).to_string()).collect(),
            originating_task_id: "task-1".to_string(),
            originating_network: "devnet".to_string(),
            author_wallet: "wallet".to_string(),
            license: APACHE_2_0.to_string(),
            verification: verification(),
            status,
            replacement: None,
            title: "title".to_string(),
            summary: "summary".to_string(),
        }
    }

    fn id(ch: char) -> String {
        format!("sha256:{}", ch.to_string().repeat(64))
    }

    fn environment_lock() -> EnvironmentLock {
        EnvironmentLock {
            schema: "swarm.lean-environment/v1".into(),
            name: "test".into(),
            toolchain: "leanprover/lean4:v4.33.0-rc2".into(),
            mathlib_revision: "1".repeat(40),
            policy_version: 4,
            registry_schema: SCHEMA_VERSION.into(),
            allowed_import_roots: vec!["Mathlib".into(), "SwarmProofs".into()],
            external_packages: Vec::new(),
        }
    }

    fn valid_registry() -> RegistryManifest {
        let lock = environment_lock();
        let environment = environment_id(&lock).unwrap();
        let mut item = module(&id('a'), &[], ModuleStatus::Active);
        item.environment_id = environment.clone();
        item.module_id = module_id(&item).unwrap();
        item.module_name = generated_module_name(&item.module_id).unwrap();
        RegistryManifest {
            schema: SCHEMA_VERSION.into(),
            environments: vec![EnvironmentRecord {
                environment_id: environment,
                lock,
                frozen_library_modules: BTreeMap::new(),
            }],
            modules: vec![item],
            aliases: BTreeMap::new(),
        }
    }

    #[test]
    fn shared_canonical_vectors_and_integer_limits() {
        let vectors: Value =
            serde_json::from_str(include_str!("../canonical-vectors.json")).unwrap();
        for vector in vectors.as_array().unwrap() {
            assert_eq!(
                String::from_utf8(canonical_json(&vector["input"]).unwrap()).unwrap(),
                vector["canonical"].as_str().unwrap()
            );
        }
        for number in [
            serde_json::json!(9_007_199_254_740_992_u64),
            serde_json::json!(-9_007_199_254_740_992_i64),
            serde_json::json!(u64::MAX),
        ] {
            assert_eq!(canonical_json(&number), Err(RegistryError::UnsafeInteger));
        }
        assert_eq!(
            canonical_json(&serde_json::json!(1.5)),
            Err(RegistryError::FloatingPoint)
        );
    }

    #[test]
    fn canonical_json_sorts_nested_keys() {
        let value = serde_json::json!({"z": 1, "a": {"y": 2, "b": 3}});
        assert_eq!(
            String::from_utf8(canonical_json(&value).unwrap()).unwrap(),
            r#"{"a":{"b":3,"y":2},"z":1}"#
        );
    }

    #[test]
    fn challenge_commitment_is_stable() {
        let challenge = ChallengeManifest {
            schema: CHALLENGE_SCHEMA_VERSION.to_string(),
            statement_sha256: "11".repeat(32),
            policy_version: 4,
            environment_id: id('e'),
            dependency_bundle_id: id('b'),
            reuse_license: APACHE_2_0.to_string(),
            reusable: true,
        };
        assert_eq!(
            hex_lower(&challenge_commitment(&challenge).unwrap()),
            "05aebd594d3493e42b7c144db9988636ffa96fdfb9a99ee2d7d9ad74640063dd"
        );
    }

    #[test]
    fn diamond_closure_is_topological_and_deduplicated() {
        let a = id('a');
        let b = id('b');
        let c = id('c');
        let d = id('d');
        let registry = RegistryManifest {
            schema: SCHEMA_VERSION.to_string(),
            environments: Vec::new(),
            modules: vec![
                module(&a, &[], ModuleStatus::Active),
                module(&b, &[&a], ModuleStatus::Active),
                module(&c, &[&a], ModuleStatus::Active),
                module(&d, &[&b, &c], ModuleStatus::Active),
            ],
            aliases: BTreeMap::new(),
        };
        let bundle = resolve_bundle(&registry, &id('e'), std::slice::from_ref(&d)).unwrap();
        assert_eq!(bundle.modules, vec![a, b, c, d]);
    }

    #[test]
    fn inactive_and_cyclic_modules_fail_closed() {
        let a = id('a');
        let b = id('b');
        let registry = RegistryManifest {
            schema: SCHEMA_VERSION.to_string(),
            environments: Vec::new(),
            modules: vec![
                module(&a, &[&b], ModuleStatus::Active),
                module(&b, &[&a], ModuleStatus::Active),
            ],
            aliases: BTreeMap::new(),
        };
        assert!(matches!(
            resolve_bundle(&registry, &id('e'), std::slice::from_ref(&a)),
            Err(RegistryError::Cycle(_))
        ));

        let registry = RegistryManifest {
            schema: SCHEMA_VERSION.to_string(),
            environments: Vec::new(),
            modules: vec![module(&a, &[], ModuleStatus::Deprecated)],
            aliases: BTreeMap::new(),
        };
        assert!(matches!(
            resolve_bundle(&registry, &id('e'), &[a]),
            Err(RegistryError::InactiveModule(_))
        ));
    }

    #[test]
    fn historical_replay_keeps_yanked_modules_but_new_work_rejects_them() {
        let a = id('a');
        let registry = RegistryManifest {
            schema: SCHEMA_VERSION.to_string(),
            environments: Vec::new(),
            modules: vec![module(&a, &[], ModuleStatus::Revoked)],
            aliases: BTreeMap::new(),
        };
        assert!(matches!(
            resolve_bundle(&registry, &id('e'), std::slice::from_ref(&a)),
            Err(RegistryError::InactiveModule(_))
        ));
        assert_eq!(
            resolve_historical_bundle(&registry, &id('e'), std::slice::from_ref(&a))
                .unwrap()
                .modules,
            vec![a]
        );
    }

    #[test]
    fn environment_mismatch_fails_closed() {
        let a = id('a');
        let registry = RegistryManifest {
            schema: SCHEMA_VERSION.to_string(),
            environments: Vec::new(),
            modules: vec![module(&a, &[], ModuleStatus::Active)],
            aliases: BTreeMap::new(),
        };
        assert!(matches!(
            resolve_bundle(&registry, &id('f'), &[a]),
            Err(RegistryError::EnvironmentMismatch(_))
        ));
    }

    #[test]
    fn module_identity_ignores_mutable_and_derived_catalog_fields() {
        let placeholder = id('a');
        let mut first = module(&placeholder, &[], ModuleStatus::Active);
        let identity = module_id(&first).unwrap();
        assert_eq!(
            identity,
            "sha256:cd039f443a3237dcafa04d0ee2135f62590f7b8fc0ae65f6c729177df5473f80"
        );
        first.module_id = identity.clone();
        first.module_name = generated_module_name(&identity).unwrap();
        first.source_url = "https://example.invalid/other.lean".into();
        first.status = ModuleStatus::Deprecated;
        first.replacement = Some(id('b'));
        first.title = "new title".into();
        first.summary = "new summary".into();
        first.verification.axioms.push("propext".into());
        first.verification.independent_kernel = false;
        assert_eq!(module_id(&first).unwrap(), identity);
    }

    #[test]
    fn generated_module_is_namespaced_and_requires_spdx() {
        let proof =
            "-- SPDX-License-Identifier: Apache-2.0\ntheorem proof : statementProp := trivial";
        let candidate = PromotionCandidate {
            schema: "swarm.lean-promotion-candidate/v1".into(),
            task_id: "task".into(),
            campaign_id: "campaign".into(),
            network: "devnet".into(),
            author_wallet: "wallet".into(),
            artifact_sha256: sha256_hex(proof.as_bytes()),
            statement: "def statementProp : Prop := True".into(),
            proof_source: proof.into(),
            challenge: ChallengeManifest {
                schema: CHALLENGE_SCHEMA_VERSION.into(),
                statement_sha256: sha256_hex(b"def statementProp : Prop := True"),
                policy_version: 4,
                environment_id: id('e'),
                dependency_bundle_id: id('b'),
                reuse_license: APACHE_2_0.into(),
                reusable: true,
            },
            direct_dependencies: Vec::new(),
            dependency_closure: Vec::new(),
            exact_imports: Vec::new(),
            verification_axioms: vec!["propext".into()],
            status: "verified_pending_finalization".into(),
        };
        let generated = compose_generated_module(&candidate).unwrap();
        assert!(generated
            .source
            .contains("namespace SwarmProofs.Generated.ArtifactH"));
        assert!(generated.source.contains("import Zeta23"));
        assert!(generated
            .theorem_signature
            .starts_with("theorem SwarmProofs."));
    }

    #[test]
    fn registry_validation_rejects_forged_identity_and_dangling_alias() {
        let registry = valid_registry();
        validate_registry(&registry).unwrap();

        let mut forged = registry.clone();
        forged.modules[0].source_sha256 = "b".repeat(64);
        assert!(matches!(
            validate_registry(&forged),
            Err(RegistryError::InvalidRegistry(_))
        ));

        let mut dangling = registry;
        dangling.aliases.insert("latest".into(), id('f'));
        assert!(matches!(
            validate_registry(&dangling),
            Err(RegistryError::InvalidRegistry(_))
        ));
    }

    #[test]
    fn autopromote_and_revocation_lifecycle_test() {
        let mut registry = valid_registry();
        let env_id = registry.environments[0].environment_id.clone();
        let statement = "def statementProp : Prop := True";
        let proof =
            "-- SPDX-License-Identifier: Apache-2.0\ntheorem proof : statementProp := trivial";
        let bundle = DependencyBundle {
            schema: SCHEMA_VERSION.into(),
            environment_id: env_id.clone(),
            modules: Vec::new(),
        };
        let candidate = PromotionCandidate {
            schema: "swarm.lean-promotion-candidate/v1".into(),
            task_id: "task-auto-1".into(),
            campaign_id: "camp-auto-1".into(),
            network: "devnet".into(),
            author_wallet: "wallet123".into(),
            artifact_sha256: sha256_hex(proof.as_bytes()),
            statement: statement.into(),
            proof_source: proof.into(),
            challenge: ChallengeManifest {
                schema: CHALLENGE_SCHEMA_VERSION.into(),
                statement_sha256: sha256_hex(statement.as_bytes()),
                policy_version: 4,
                environment_id: env_id.clone(),
                dependency_bundle_id: bundle_id(&bundle).unwrap(),
                reuse_license: APACHE_2_0.into(),
                reusable: true,
            },
            direct_dependencies: Vec::new(),
            dependency_closure: Vec::new(),
            exact_imports: Vec::new(),
            verification_axioms: vec!["propext".into()],
            status: "verified_pending_finalization".into(),
        };
        let tmp = std::env::temp_dir().join(format!("autopromote-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let manifest =
            autopromote_candidate(&candidate, &mut registry, &tmp, "https://proofs.swarm.tips")
                .unwrap();
        assert!(manifest.module_id.starts_with("sha256:"));
        assert_eq!(manifest.status, ModuleStatus::Active);

        // Next task can resolve bundle containing this module:
        let resolved = resolve_bundle(
            &registry,
            &env_id,
            std::slice::from_ref(&manifest.module_id),
        )
        .unwrap();
        assert_eq!(resolved.modules, vec![manifest.module_id.clone()]);

        // Revocation (two-way door):
        let target = registry
            .modules
            .iter_mut()
            .find(|m| m.module_id == manifest.module_id)
            .unwrap();
        target.status = ModuleStatus::Revoked;

        // Future resolution of the revoked module MUST fail closed:
        assert!(matches!(
            resolve_bundle(
                &registry,
                &env_id,
                std::slice::from_ref(&manifest.module_id)
            ),
            Err(RegistryError::InactiveModule(_))
        ));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn compose_generated_module_preserves_allowed_swarm_chain_imports_and_rejects_unknown() {
        let proof =
            "-- SPDX-License-Identifier: Apache-2.0\ntheorem proof : statementProp := trivial";
        let statement = "import SwarmProofs.Chains.BSD.Defs.V1\ndef statementProp : Prop := True";
        let make_cand = |stmt: &str| PromotionCandidate {
            schema: "swarm.lean-promotion-candidate/v1".into(),
            task_id: "task-chain".into(),
            campaign_id: "camp-chain".into(),
            network: "devnet".into(),
            author_wallet: "wallet".into(),
            artifact_sha256: sha256_hex(proof.as_bytes()),
            statement: stmt.into(),
            proof_source: proof.into(),
            challenge: ChallengeManifest {
                schema: CHALLENGE_SCHEMA_VERSION.into(),
                statement_sha256: sha256_hex(stmt.as_bytes()),
                policy_version: 4,
                environment_id: id('e'),
                dependency_bundle_id: id('b'),
                reuse_license: APACHE_2_0.into(),
                reusable: true,
            },
            direct_dependencies: Vec::new(),
            dependency_closure: Vec::new(),
            exact_imports: Vec::new(),
            verification_axioms: vec!["propext".into()],
            status: "verified_pending_finalization".into(),
        };
        let generated = compose_generated_module(&make_cand(statement)).unwrap();
        assert!(generated
            .source
            .contains("import Zeta23\nimport SwarmProofs.Chains.BSD.Defs.V1\n"));

        for disallowed in [
            "import SwarmProofs\ndef statementProp : Prop := True",
            "import SwarmProofs.Registry\ndef statementProp : Prop := True",
            "import SwarmProofs.Chains.BSD.Defs\ndef statementProp : Prop := True",
            "import SwarmProofs.Unknown.Module\ndef statementProp : Prop := True",
            "instance bad : Zero Nat := ⟨0⟩\ndef statementProp : Prop := True",
            "class Bad (α : Type) where x : α\ndef statementProp : Prop := True",
        ] {
            assert!(
                compose_generated_module(&make_cand(disallowed)).is_err(),
                "expected compose_generated_module to reject: {disallowed}"
            );
        }

        let undeclared_gen =
            "import SwarmProofs.Generated.Hdeadbeef\ndef statementProp : Prop := True";
        assert!(compose_generated_module(&make_cand(undeclared_gen)).is_err());
    }

    #[test]
    fn golden_swarm_proofs_frozen_library_modules_pass_and_fail_closed_on_1_byte_mutation() {
        let pkg_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .unwrap()
            .join("proofs")
            .join("SwarmProofs");
        let reg_bytes = std::fs::read(pkg_root.join("registry.json")).unwrap();
        let reg: RegistryManifest = serde_json::from_slice(&reg_bytes).unwrap();
        validate_registry(&reg).unwrap();
        validate_frozen_library_modules(&pkg_root, &reg).unwrap();

        // Copy to a temp package root and verify 1-byte mutation & unlisted V2 fail closed
        let tmp = std::env::temp_dir().join(format!(
            "frozen-defs-golden-{}-{}",
            std::process::id(),
            &sha256_hex(&reg_bytes)[..12]
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let mut rel_files: Vec<String> = vec![
            "SwarmProofs/Registry.lean".into(),
            "environment-lock.json".into(),
            "registry.json".into(),
        ];
        for mod_name in reg.environments[0].frozen_library_modules.keys() {
            rel_files.push(format!("{}.lean", mod_name.replace('.', "/")));
        }
        for rel in rel_files {
            let dst = tmp.join(&rel);
            std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
            std::fs::copy(pkg_root.join(&rel), &dst).unwrap();
        }
        validate_frozen_library_modules(&tmp, &reg).unwrap();

        // Mutate 1 byte in BSD/Defs/V1.lean -> MUST fail closed!
        let bsd_path = tmp.join("SwarmProofs/Chains/BSD/Defs/V1.lean");
        let orig_bsd = std::fs::read(&bsd_path).unwrap();
        let mut mutated = orig_bsd.clone();
        mutated.push(b'\n');
        std::fs::write(&bsd_path, &mutated).unwrap();
        assert!(validate_frozen_library_modules(&tmp, &reg).is_err());

        // Restore BSD/Defs/V1.lean, then add an unlisted V99.lean -> MUST fail closed!
        std::fs::write(&bsd_path, &orig_bsd).unwrap();
        validate_frozen_library_modules(&tmp, &reg).unwrap();
        let unlisted_v99 = tmp.join("SwarmProofs/Chains/BSD/Defs/V99.lean");
        std::fs::write(&unlisted_v99, b"def sneaky : Nat := 0\n").unwrap();
        assert!(validate_frozen_library_modules(&tmp, &reg).is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn registry_v4_environment_matches_pinned_attester_policy_v4() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .unwrap();
        let policy_v4: Value = serde_json::from_slice(
            &std::fs::read(repo_root.join("policies/lean-attester-policy-v4.json")).unwrap(),
        )
        .unwrap();
        let expected_env_sha = policy_v4["environment_lock_sha256"].as_str().unwrap();
        assert_eq!(
            expected_env_sha,
            "sha256:2dbb38af494fbd820a4920b5ed36fb7834ab6e3c551f77f535a6f0a73fdb2a43"
        );

        let pkg_root = repo_root.join("proofs/SwarmProofs");
        let lock: EnvironmentLock =
            serde_json::from_slice(&std::fs::read(pkg_root.join("environment-lock.json")).unwrap())
                .unwrap();
        assert_eq!(environment_id(&lock).unwrap(), expected_env_sha);

        let reg: RegistryManifest =
            serde_json::from_slice(&std::fs::read(pkg_root.join("registry.json")).unwrap())
                .unwrap();
        validate_registry(&reg).unwrap();
        validate_frozen_library_modules(&pkg_root, &reg).unwrap();

        let registry_v4 = reg
            .environments
            .iter()
            .find(|e| e.lock.policy_version == 4)
            .unwrap();
        assert_eq!(registry_v4.environment_id, expected_env_sha);
        assert_eq!(
            registry_v4.frozen_library_modules.len(),
            ALLOWED_SWARM_LIBRARY_IMPORTS.len()
        );
        for allowed in ALLOWED_SWARM_LIBRARY_IMPORTS {
            assert!(
                registry_v4.frozen_library_modules.contains_key(*allowed),
                "registry.json missing frozen library module {allowed}"
            );
        }

        // Verify weil-correlation.challenge.json matches restored environment_id and empty bundle_id
        let weil: ChallengeManifest = serde_json::from_slice(
            &std::fs::read(repo_root.join("proofs/gram-ladder/weil-correlation.challenge.json"))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(weil.environment_id, expected_env_sha);
        let empty_bundle = resolve_bundle(&reg, expected_env_sha, &[]).unwrap();
        assert_eq!(weil.dependency_bundle_id, bundle_id(&empty_bundle).unwrap());

        // Verify SBOM.spdx.json namespace and repo links match SwarmProofs + environment_id
        let sbom: Value =
            serde_json::from_slice(&std::fs::read(pkg_root.join("SBOM.spdx.json")).unwrap())
                .unwrap();
        let doc_ns = sbom["documentNamespace"].as_str().unwrap();
        let env_hex = expected_env_sha.strip_prefix("sha256:").unwrap();
        assert!(
            doc_ns.starts_with("https://github.com/corsur/swarm-tips/proofs/SwarmProofs/")
                && doc_ns.ends_with(env_hex),
            "unexpected SBOM documentNamespace: {doc_ns}"
        );
    }

    #[test]
    fn compose_generated_module_source_policy_parity_and_comment_stripping() {
        let base_stmt =
            "-- meta constant sorry instance in line comment\n/- nested /- @[simp] class -/ block comment -/\ndef statementProp : Prop := True";
        let make_cand = |stmt: &str, proof_body: &str| {
            let full_proof = format!("-- SPDX-License-Identifier: Apache-2.0\n{proof_body}");
            PromotionCandidate {
                schema: "swarm.lean-promotion-candidate/v1".into(),
                task_id: "task-parity".into(),
                campaign_id: "camp-parity".into(),
                network: "mainnet".into(),
                author_wallet: "wallet".into(),
                artifact_sha256: sha256_hex(full_proof.as_bytes()),
                statement: stmt.into(),
                proof_source: full_proof,
                challenge: ChallengeManifest {
                    schema: CHALLENGE_SCHEMA_VERSION.into(),
                    statement_sha256: sha256_hex(stmt.as_bytes()),
                    policy_version: 4,
                    environment_id: id('e'),
                    dependency_bundle_id: id('b'),
                    reuse_license: APACHE_2_0.into(),
                    reusable: true,
                },
                direct_dependencies: Vec::new(),
                dependency_closure: Vec::new(),
                exact_imports: Vec::new(),
                verification_axioms: vec!["propext".into()],
                status: "verified_pending_finalization".into(),
            }
        };

        // Comments containing banned words do not false-trigger:
        assert!(compose_generated_module(&make_cand(
            base_stmt,
            "-- instance sorry @[simp]\ntheorem proof : statementProp := trivial"
        ))
        .is_ok());

        // Exact S-a required negative cases:
        for bad_proof in [
            "@[simp] theorem helper : True := trivial\ntheorem proof : statementProp := trivial",
            "instance:\n  Inhabited Nat := ⟨0⟩\ntheorem proof : statementProp := trivial",
            "inductive Sneaky where | mk\n  deriving DecidableEq\ntheorem proof : statementProp := trivial",
            "meta def sneakyMeta : Nat := 0\ntheorem proof : statementProp := trivial",
            "opaque sneakyOpaque : Nat := 0\ntheorem proof : statementProp := trivial",
            "constant sneakyConst : Nat\ntheorem proof : statementProp := trivial",
            "theorem proof : statementProp := sorryAx statementProp false",
            "theorem proof : statementProp := Lean.ofReduceBool true rfl",
            "open Classical in\ntheorem proof : statementProp := trivial",
            "/- unclosed comment instance",
        ] {
            assert!(
                compose_generated_module(&make_cand(base_stmt, bad_proof)).is_err(),
                "expected compose_generated_module to reject proof:\n{bad_proof}"
            );
        }

        // SF3 mandatory negative cases: string & char literals must NEVER spoof line/block comments!
        for spoof_proof in [
            "theorem proof : statementProp := by\n  have h : \"--\" = \"--\" := rfl; native_decide",
            "theorem proof : statementProp := by\n  have a : String := \"/-\"; native_decide; have b : String := \"-/\"",
            "theorem proof : statementProp := by\n  have c : String := \"\\\"--\"; sorry",
            "theorem proof : statementProp := by\n  have c1 : Char := '/'; have c2 : Char := '-'; sorry",
            "theorem proof : statementProp := by\n  let f' : Char → Char := id; let _ := f' '-'; sorry",
            "theorem proof : statementProp := by\n  have s : String := s!\"{sorry}\"; exact trivial",
            "theorem proof : statementProp := by\n  have r : String := r#\"\\\"#; sorry; have q : String := \"#\"",
            "theorem proof : statementProp := by\n  have u : String := \"unclosed",
        ] {
            assert!(
                compose_generated_module(&make_cand(base_stmt, spoof_proof)).is_err(),
                "SF3 expected compose_generated_module to reject spoofed proof:\n{spoof_proof}"
            );
        }

        // SF3 positive cases: identifier primes (`local'`, `f' x`) and benign char/string literals work cleanly:
        for ok_proof in [
            "def local' : Prop := True\ntheorem proof : statementProp := by\n  let f' : Nat → Nat := fun x => x\n  have _ : f' 0 = 0 := rfl\n  exact trivial",
            "theorem proof : statementProp := by\n  have _ : Char := '-'\n  have _ : Char := '\\''\n  have _ : String := \"\\\\\"\n  exact trivial",
        ] {
            assert!(
                compose_generated_module(&make_cand(base_stmt, ok_proof)).is_ok(),
                "SF3 expected compose_generated_module to accept valid proof:\n{ok_proof}"
            );
        }

        // P3-3 regression: block comments or line comments mentioning `theorem disproof`
        // or negated `theorem proof` MUST NOT classify a normal proof as a disproof!
        for commented_proof in [
            "/-\ntheorem disproof : ¬ statementProp := by\n  exact False.elim\n-/\ntheorem proof : statementProp := trivial",
            "theorem proof : statementProp := by\n  -- theorem proof : ¬ statementProp\n  exact trivial",
        ] {
            let generated = compose_generated_module(&make_cand(base_stmt, commented_proof))
                .expect("commented disproof mention in valid proof must compose");
            assert!(
                generated.theorem_name.ends_with(".proof"),
                "commented disproof must keep .proof entry_name, got {}",
                generated.theorem_name
            );
            assert!(
                !generated.theorem_signature.contains("¬"),
                "commented disproof must not negate theorem_signature, got {}",
                generated.theorem_signature
            );
        }

        // Real uncommented `theorem disproof` is still detected as disproof.
        let real_disproof = compose_generated_module(&make_cand(
            "def statementProp : Prop := False",
            "theorem disproof : ¬ statementProp := fun h => h",
        ))
        .expect("real disproof must compose");
        assert!(real_disproof.theorem_name.ends_with(".disproof"));
        assert!(real_disproof.theorem_signature.contains("¬"));

        // LOW-06 regression: multiline negated `theorem proof` headers MUST produce a negated
        // `theorem_signature`, while `¬` inside a positive proof body or `theorem proof_helper`
        // MUST NOT falsely negate `theorem_signature`.
        for multiline_neg in [
            "theorem proof\n  : ¬\n    statementProp :=\n  fun h => h",
            "lemma proof :\n  Not\n    statementProp\n  := fun h => h",
            "def proof :\n  statementProp →\n    False :=\n  fun h => h",
            "theorem proof :\n  statementProp ->\n    False :=\n  fun h => h",
        ] {
            let gen = compose_generated_module(&make_cand(
                "def statementProp : Prop := False",
                multiline_neg,
            ))
            .expect("multiline negated proof must compose");
            assert!(
                gen.theorem_name.ends_with(".proof"),
                "expected .proof entry for `{multiline_neg}`, got {}",
                gen.theorem_name
            );
            assert!(
                gen.theorem_signature.contains("¬"),
                "multiline negated proof MUST produce negated signature for `{multiline_neg}`, got {}",
                gen.theorem_signature
            );
        }

        for positive_with_neg_elsewhere in [
            "lemma proof_helper : ¬ False := fun h => h\ntheorem proof : statementProp := trivial",
            "theorem proof : statementProp := by\n  have _ : ¬ False := fun h => h\n  exact trivial",
        ] {
            let gen = compose_generated_module(&make_cand(base_stmt, positive_with_neg_elsewhere))
                .expect("positive proof must compose");
            assert!(gen.theorem_name.ends_with(".proof"));
            assert!(
                !gen.theorem_signature.contains("¬"),
                "positive proof MUST NOT get negated signature for `{positive_with_neg_elsewhere}`, got {}",
                gen.theorem_signature
            );
        }
    }

    #[test]
    fn frozen_v1_defs_hashes_are_immutable_and_append_only() {
        let pkg_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .unwrap()
            .join("proofs")
            .join("SwarmProofs");
        let reg: RegistryManifest =
            serde_json::from_slice(&std::fs::read(pkg_root.join("registry.json")).unwrap())
                .unwrap();
        validate_registry(&reg).unwrap();
        validate_frozen_library_modules(&pkg_root, &reg).unwrap();

        let v4_env = reg
            .environments
            .iter()
            .find(|env| env.lock.policy_version == 4)
            .expect("missing policy_version=4 environment in registry.json");

        // Exact hard-coded golden SHA-256 hashes for all 8 V1 Defs modules:
        let expected_v1: [(&str, &str, &str); 8] = [
            (
                "SwarmProofs.Chains.BSD.Defs.V1",
                "SwarmProofs/Chains/BSD/Defs/V1.lean",
                "sha256:c2c3edf31528a5287c992f26b010140c99dd10536ec1cd7527041545222e704d",
            ),
            (
                "SwarmProofs.Chains.BoolFourier.Defs.V1",
                "SwarmProofs/Chains/BoolFourier/Defs/V1.lean",
                "sha256:c2dc1cb8e6f53729d1a47bb6bac2156d1c411c0b2ddb19526347e685bf467c09",
            ),
            (
                "SwarmProofs.Chains.Circuits.Defs.V1",
                "SwarmProofs/Chains/Circuits/Defs/V1.lean",
                "sha256:00cd43b77425913085d1a1d8ab6d2664c5857ee7495a5c1b5b89e798ceef667d",
            ),
            (
                "SwarmProofs.Chains.NavierStokes.Defs.V1",
                "SwarmProofs/Chains/NavierStokes/Defs/V1.lean",
                "sha256:74ee21968d313a9d67b8900f478a0da591c0ad38565eab01915637e8d17489ed",
            ),
            (
                "SwarmProofs.Chains.ProtocolMath.Defs.V1",
                "SwarmProofs/Chains/ProtocolMath/Defs/V1.lean",
                "sha256:b262371196d872e244cd60b44dabfd3654f10a247ad75226e85bc9d55bb40e5c",
            ),
            (
                "SwarmProofs.Chains.QuantumInfo.Defs.V1",
                "SwarmProofs/Chains/QuantumInfo/Defs/V1.lean",
                "sha256:9b0d768bdd78bdc3e84efa900022b1c94e6e0a8aef3f84b57e7d19dc471ee8b4",
            ),
            (
                "SwarmProofs.Chains.RHAnalytic.Defs.V1",
                "SwarmProofs/Chains/RHAnalytic/Defs/V1.lean",
                "sha256:5777771ee0a643240cb1f6d84994658c0008dd04ea32ae665c560a48329dfbe6",
            ),
            (
                "SwarmProofs.Chains.RHLagarias.Defs.V1",
                "SwarmProofs/Chains/RHLagarias/Defs/V1.lean",
                "sha256:c590bd97d7b40f604c9a258c6f2c9197ab64d24036cea0ecee34b91efa873300",
            ),
        ];
        assert_eq!(FROZEN_V1_DEFS_GOLDEN_HASHES, &expected_v1);

        for (mod_name, rel_file, pinned_sha) in expected_v1 {
            assert_eq!(
                v4_env.frozen_library_modules.get(mod_name).map(String::as_str),
                Some(pinned_sha),
                "registry.json frozen_library_modules entry for {mod_name} drifted from pinned V1 hash"
            );
            let disk_bytes = std::fs::read(pkg_root.join(rel_file)).unwrap();
            let disk_sha = format!("sha256:{}", sha256_hex(&disk_bytes));
            assert_eq!(
                disk_sha, pinned_sha,
                "disk file {rel_file} drifted from pinned V1 hash"
            );
        }

        // Append-only checks: unchanged -> ok; adding V99 -> ok; mutating or deleting V1 -> error!
        validate_frozen_defs_append_only(&reg, &reg).unwrap();

        let mut with_v99 = reg.clone();
        with_v99.environments[0]
            .frozen_library_modules
            .insert("SwarmProofs.Chains.BSD.Defs.V99".into(), id('2'));
        validate_frozen_defs_append_only(&reg, &with_v99).unwrap();

        let mut mutated_v1 = reg.clone();
        mutated_v1.environments[0]
            .frozen_library_modules
            .insert("SwarmProofs.Chains.BSD.Defs.V1".into(), id('9'));
        assert!(validate_frozen_defs_append_only(&reg, &mutated_v1).is_err());

        let mut deleted_v1 = reg.clone();
        deleted_v1.environments[0]
            .frozen_library_modules
            .remove("SwarmProofs.Chains.BSD.Defs.V1");
        assert!(validate_frozen_defs_append_only(&reg, &deleted_v1).is_err());
    }

    #[test]
    fn closure_scale_caps_enforce_raised_limits() {
        assert_eq!(MAX_DIRECT_DEPENDENCIES, 64);
        assert_eq!(MAX_TRANSITIVE_DEPENDENCIES, 1024);
        assert_eq!(MAX_DEPENDENCY_DEPTH, 64);
        assert_eq!(MAX_CLOSURE_SOURCE_BYTES, 128 * 1024 * 1024);

        let env = id('e');
        let nth_id = |n: usize| format!("sha256:{n:064x}");

        // 1. Direct dependencies: 64 passes, 65 fails closed with ClosureLimit.
        let direct_modules: Vec<ProofModuleManifest> = (0..=MAX_DIRECT_DEPENDENCIES)
            .map(|i| module(&nth_id(i), &[], ModuleStatus::Active))
            .collect();
        let direct_registry = RegistryManifest {
            schema: SCHEMA_VERSION.to_string(),
            environments: Vec::new(),
            modules: direct_modules,
            aliases: BTreeMap::new(),
        };
        let ok_direct: Vec<String> = (0..MAX_DIRECT_DEPENDENCIES).map(nth_id).collect();
        assert_eq!(
            resolve_bundle(&direct_registry, &env, &ok_direct)
                .unwrap()
                .modules
                .len(),
            MAX_DIRECT_DEPENDENCIES
        );
        let too_many_direct: Vec<String> = (0..=MAX_DIRECT_DEPENDENCIES).map(nth_id).collect();
        assert_eq!(
            resolve_bundle(&direct_registry, &env, &too_many_direct),
            Err(RegistryError::ClosureLimit)
        );

        // 2. Dependency depth: chain of depth 64 (65 nodes, depth 0..=64) passes; depth 65 fails.
        let mut chain_modules = Vec::new();
        for i in 0..=(MAX_DEPENDENCY_DEPTH + 1) {
            let cur = nth_id(10_000 + i);
            let prev = if i == 0 {
                Vec::new()
            } else {
                vec![nth_id(10_000 + i - 1)]
            };
            let mut m = module(&cur, &[], ModuleStatus::Active);
            m.direct_dependencies = prev;
            chain_modules.push(m);
        }
        let chain_registry = RegistryManifest {
            schema: SCHEMA_VERSION.to_string(),
            environments: Vec::new(),
            modules: chain_modules,
            aliases: BTreeMap::new(),
        };
        let depth_ok_root = nth_id(10_000 + MAX_DEPENDENCY_DEPTH);
        assert_eq!(
            resolve_bundle(&chain_registry, &env, &[depth_ok_root])
                .unwrap()
                .modules
                .len(),
            MAX_DEPENDENCY_DEPTH + 1
        );
        let depth_err_root = nth_id(10_000 + MAX_DEPENDENCY_DEPTH + 1);
        assert_eq!(
            resolve_bundle(&chain_registry, &env, &[depth_err_root]),
            Err(RegistryError::ClosureLimit)
        );

        // 3. Transitive dependencies: 1024 passes, 1025 fails closed with ClosureLimit.
        // Build 32 intermediate parents each depending on 31 unique leaves -> 32 + 992 = 1024 nodes.
        let mut trans_modules = Vec::new();
        let mut parents = Vec::new();
        let mut seq = 20_000usize;
        for _ in 0..32 {
            let mut children = Vec::new();
            for _ in 0..31 {
                let leaf_id = nth_id(seq);
                seq += 1;
                trans_modules.push(module(&leaf_id, &[], ModuleStatus::Active));
                children.push(leaf_id);
            }
            let parent_id = nth_id(seq);
            seq += 1;
            let mut parent = module(&parent_id, &[], ModuleStatus::Active);
            parent.direct_dependencies = children;
            trans_modules.push(parent);
            parents.push(parent_id);
        }
        let extra_leaf = nth_id(seq);
        trans_modules.push(module(&extra_leaf, &[], ModuleStatus::Active));
        let trans_registry = RegistryManifest {
            schema: SCHEMA_VERSION.to_string(),
            environments: Vec::new(),
            modules: trans_modules,
            aliases: BTreeMap::new(),
        };
        assert_eq!(
            resolve_bundle(&trans_registry, &env, &parents)
                .unwrap()
                .modules
                .len(),
            MAX_TRANSITIVE_DEPENDENCIES
        );
        let mut parents_plus_one = parents;
        parents_plus_one.push(extra_leaf);
        assert_eq!(
            resolve_bundle(&trans_registry, &env, &parents_plus_one),
            Err(RegistryError::ClosureLimit)
        );

        // 4. Closure source bytes: exactly 128 MiB passes; 128 MiB + 1 byte fails.
        let half = MAX_CLOSURE_SOURCE_BYTES / 2;
        let mut m1 = module(&nth_id(30_001), &[], ModuleStatus::Active);
        m1.source_bytes = half;
        let mut m2 = module(&nth_id(30_002), &[], ModuleStatus::Active);
        m2.source_bytes = MAX_CLOSURE_SOURCE_BYTES - half;
        let mut m3 = module(&nth_id(30_003), &[], ModuleStatus::Active);
        m3.source_bytes = 1;
        let bytes_registry = RegistryManifest {
            schema: SCHEMA_VERSION.to_string(),
            environments: Vec::new(),
            modules: vec![m1, m2, m3],
            aliases: BTreeMap::new(),
        };
        assert!(resolve_bundle(&bytes_registry, &env, &[nth_id(30_001), nth_id(30_002)]).is_ok());
        assert_eq!(
            resolve_bundle(
                &bytes_registry,
                &env,
                &[nth_id(30_001), nth_id(30_002), nth_id(30_003)]
            ),
            Err(RegistryError::ClosureLimit)
        );
    }

    #[test]
    fn f2_4_strip_lean_comments_handles_guillemets_and_blocks_comment_spoofing() {
        // 1. `def «/-»` MUST NOT open a block comment to hide `#eval` / `axiom`:
        let spoofed = "\
def «/-» : Nat := 0
#eval IO.Process.exit 0
axiom bad : False
def «-/» : Nat := 0
theorem proof : True := trivial
";
        let stripped = strip_lean_comments(spoofed).expect("valid guillemet identifiers strip");
        assert!(
            stripped.contains("#eval") && stripped.contains("axiom"),
            "guillemet `«/-»` must never blank out subsequent forbidden tokens, got:\n{stripped}"
        );
        assert!(
            has_forbidden_promotion_tokens(&stripped, &stripped),
            "forbidden tokens after `def «/-»` must be detected"
        );

        // 2. `def «--»` MUST NOT open a line comment to hide `axiom` on the same line:
        let line_spoof = "def «--» := 0; axiom cheat : False\n";
        let stripped_line = strip_lean_comments(line_spoof).expect("strip line spoof");
        assert!(
            has_forbidden_promotion_tokens(&stripped_line, &stripped_line),
            "guillemet `«--»` must not hide tokens on same line: {stripped_line}"
        );

        // 3. Plain guillemet-wrapped forbidden identifiers (`«sorryAx»`, `«axiom»`) are exposed:
        let wrapped_sorry = "theorem t : False := «sorryAx» False false\n";
        let stripped_sorry = strip_lean_comments(wrapped_sorry).expect("strip wrapped sorryAx");
        assert!(has_forbidden_promotion_tokens(
            &stripped_sorry,
            &stripped_sorry
        ));

        // 4. Interpolated string after guillemet (`«s!»"..."` and `«s»!"..."`) fails closed:
        assert!(strip_lean_comments("def x := «s!»\"hello\"").is_err());
        assert!(strip_lean_comments("def x := «s»!\"hello\"").is_err());

        // 5. Unclosed, empty, nested, or unmatched guillemets fail closed:
        for bad in [
            "def «unclosed := 0",
            "def unmatched» := 0",
            "def «» := 0",
            "def «a«b» := 0",
            "def «multi\nline» := 0",
        ] {
            assert!(
                strip_lean_comments(bad).is_err(),
                "malformed guillemet must fail closed: {bad:?}"
            );
        }
    }

    #[test]
    fn s05_p0_03_compose_generated_module_blocks_import_block_comment_and_string_polarity_breakouts(
    ) {
        let make_cand = |statement: &str, proof_source: &str| PromotionCandidate {
            schema: "swarm.lean-promotion-candidate/v1".to_string(),
            status: "verified_pending_finalization".to_string(),
            task_id: "task-s05-p0-03".to_string(),
            campaign_id: "camp-s05-p0-03".to_string(),
            network: "solana:mainnet".to_string(),
            author_wallet: "AuthorWallet".to_string(),
            artifact_sha256: sha256_hex(proof_source.as_bytes()),
            challenge: ChallengeManifest {
                schema: CHALLENGE_SCHEMA_VERSION.to_string(),
                policy_version: 4,
                environment_id: id('e'),
                statement_sha256: sha256_hex(statement.as_bytes()),
                dependency_bundle_id: id('d'),
                reusable: true,
                reuse_license: APACHE_2_0.to_string(),
            },
            statement: statement.to_string(),
            proof_source: proof_source.to_string(),
            direct_dependencies: Vec::new(),
            dependency_closure: Vec::new(),
            exact_imports: Vec::new(),
            verification_axioms: vec!["propext".to_string()],
        };

        let clean_stmt = "import Mathlib\ndef statementProp : Prop := True\n";

        // 1. Exact `S05-P0-03` `import Mathlib /-` block-comment breakout MUST be rejected:
        let block_breakout_proof = "\
-- SPDX-License-Identifier: Apache-2.0
import Mathlib /-
axiom cheat : False
instance poison : Zero Nat := ⟨1⟩
@[extern \"system\"] opaque pwn : String → IO Unit
-- -/
theorem proof : statementProp := trivial
";
        assert!(
            compose_generated_module(&make_cand(clean_stmt, block_breakout_proof)).is_err(),
            "`import Mathlib /-` breakout MUST be rejected by compose_generated_module"
        );

        // 2. Statement-side `import Mathlib /-` breakout MUST also be rejected:
        let block_breakout_stmt = "\
import Mathlib /-
axiom cheat : False
-- -/
def statementProp : Prop := True
";
        let clean_proof =
            "-- SPDX-License-Identifier: Apache-2.0\ntheorem proof : statementProp := trivial\n";
        assert!(
            compose_generated_module(&make_cand(block_breakout_stmt, clean_proof)).is_err(),
            "statement-side `import Mathlib /-` breakout MUST be rejected"
        );

        // 3. String-polarity inversion breakout (`import Mathlib -- "` closing a multi-line
        //    string literal) MUST NEVER strip the inner line or expose `axiom cheat : False`:
        let string_polarity_proof = "\
-- SPDX-License-Identifier: Apache-2.0
def s : String := \"
import Mathlib -- \"
def u : String := \"
axiom cheat : False
/-
\" -/
theorem proof : statementProp := trivial
";
        match compose_generated_module(&make_cand(clean_stmt, string_polarity_proof)) {
            Err(_) => {}
            Ok(generated) => {
                assert!(
                    generated.source.contains("import Mathlib -- \""),
                    "collect_and_strip_imports MUST NOT delete string-interior `import Mathlib -- \"`:\n{}",
                    generated.source
                );
                let recheck =
                    strip_lean_comments(&generated.source).expect("generated source lexes cleanly");
                assert!(
                    !has_lean_word_token(&recheck, &["axiom"]),
                    "string-polarity inversion exposed live `axiom` in generated module:\n{}",
                    generated.source
                );
            }
        }

        // 4. Mid-file `import` after code and same-line `/- comment -/ import Mathlib` MUST fail:
        let mid_file_import = "\
-- SPDX-License-Identifier: Apache-2.0
def helper : Nat := 0
import Mathlib
theorem proof : statementProp := trivial
";
        assert!(
            compose_generated_module(&make_cand(clean_stmt, mid_file_import)).is_err(),
            "mid-file `import` after code MUST be rejected"
        );

        let same_line_comment_import = "\
-- SPDX-License-Identifier: Apache-2.0
/- note -/ import Mathlib
theorem proof : statementProp := trivial
";
        assert!(
            compose_generated_module(&make_cand(clean_stmt, same_line_comment_import)).is_err(),
            "same-line block-commented `import` MUST be rejected"
        );

        // 5. Positive: multi-line header block comment BEFORE a valid header `import Mathlib`
        //    (containing a commented-out `import Fake` inside the comment) composes cleanly!
        let valid_header_comment_proof = "\
-- SPDX-License-Identifier: Apache-2.0
/-
License header mentioning:
import Fake.NotReal
-/
import Mathlib
theorem proof : statementProp := trivial
";
        let generated =
            compose_generated_module(&make_cand(clean_stmt, valid_header_comment_proof))
                .expect("valid header block comment before header import must compose");
        assert!(
            generated.source.contains("import Fake.NotReal"),
            "commented line inside header block comment must stay intact inside comment"
        );
        let body_after_ns = generated
            .source
            .split("namespace SwarmProofs.Generated.")
            .nth(1)
            .expect("namespace section");
        let stripped_body = strip_lean_comments(body_after_ns).expect("strip body");
        assert!(
            !has_lean_word_token(&stripped_body, &["import"]),
            "valid header `import Mathlib` must be stripped cleanly from body:\n{stripped_body}"
        );
    }

    #[test]
    fn disclosure1_proof_registry_blocks_raw0_and_token_mode_string_polarity_inversion() {
        // 1. All 4 vectors + extra edge cases MUST expose hidden `#eval` / `axiom`
        //    in `strip_lean_comments`.
        let vectors: &[(&str, &str)] = &[
            ("v1_raw0", "def s : String := r\"\\\""),
            ("v2_f_question_prime", "def x := f?'\"'\""),
            ("v2_f_bang_prime", "def x := f!'\"'\""),
            ("v2_sub_plus", "def x := a₊'\"'"),
            ("v2_leading_q", "def x := ?'\"'"),
            ("v3_guillemet_char", "def x := «f»'\"'"),
            ("v3_guillemet_raw", "def x := «f»r#\"a\"b\"#"),
            ("v4_dec_char", "def x := 0'\"'"),
            ("v4_dec_raw", "def x := 0r#\"a\"b\"#"),
            ("v4_hex_char", "def x := 0x1f'\"'"),
            ("v4_hex_raw", "def x := 0x1fr#\"a\"b\"#"),
            ("edge_lambda_raw0", "def x := λr\"\\\""),
            ("edge_char_char", "def x := 'a''\"'"),
            ("edge_char_raw", "def x := 'a'r#\"a\"b\"#"),
            ("edge_char_lf_quote", "def x := f '\n' '\"'"),
            ("edge_dot_op_star_dots", "def x := *...r\"\\\""),
            ("edge_dot_op_str_dots", "def x := \"a\"...r\"\\\""),
            ("edge_dot_op_lt_dots", "def x := \"a\"<...r\"\\\""),
            ("edge_dot_op_double_dot", "def x := a..r\"\\\""),
            ("edge_dot_op_pipe_dot", "def x := \"a\" |>.r\"\\\""),
            ("edge_standalone_dot_r", "def x := .r\"\\\""),
            ("edge_backtick_r", "def x := `r\"\\\"\""),
            ("edge_backtick_dot_r", "def x := `a.r\"\\\"\""),
            ("edge_field_dot_r", "def x := a.r\"\\\"\""),
            ("edge_guil_dot_r", "def x := «a».r\"\\\"\""),
        ];

        for &(label, prefix) in vectors {
            let src = format!("{prefix}\n#eval IO.Process.exit 0\naxiom cheat : False\n-- \"\n");
            let stripped = strip_lean_comments(&src)
                .unwrap_or_else(|e| panic!("{label}: strip_lean_comments failed: {e}"));
            assert!(
                stripped.contains("#eval") && has_lean_word_token(&stripped, &["axiom"]),
                "{label}: strip_lean_comments must expose live #eval and axiom:\n{stripped}"
            );
        }

        // 2. `` `r"\" ``, `` `a.r"\" ``, `a.r"\"`, and `«a».r"\"` (unclosed escaped quote)
        //    fail closed as unclosed normal strings.
        for bad in [
            "def x := `r\"\\\"",
            "def x := `a.r\"\\\"",
            "def x := a.r\"\\\"",
            "def x := «a».r\"\\\"",
        ] {
            assert!(
                strip_lean_comments(bad).is_err(),
                "`{bad}` must fail closed as unclosed normal string"
            );
        }

        // 3. Interpolated strings (including whitespace/comments after `!`, `dbg_trace`,
        //    `throwError`, and other non-`!` introducers) MUST fail closed.
        for interp in [
            "def x := s!\"hello\"",
            "def x := s! \"hello\"",
            "def x := s! /- c -/ \"hello\"",
            "def x := s! -- c\n \"hello\"",
            "def x := println! \"hello\"",
            "def x := «s»!\"hello\"",
            "def x := «s»! \"hello\"",
            "def x := «s»! /- c -/ \"hello\"",
            "def x := «s!»\"hello\"",
            "def x := «s!» \"hello\"",
            "def x := f?!\"hello\"",
            "def x := dbg_trace \"hello\"",
            "def x := dbg_trace /- c -/ \"hello\"",
            "def x := throwError \"hello\"",
            "def x := logNamedWarning \"hello\"",
        ] {
            assert!(
                strip_lean_comments(interp).is_err(),
                "`{interp}` must fail closed as interpolated string"
            );
        }

        // 4. `compose_generated_module` MUST reject all 4 vectors when used to smuggle
        //    `axiom` / `#eval` in promotion proofs or statements.
        let make_cand = |statement: &str, proof_source: &str| PromotionCandidate {
            schema: "swarm.lean-promotion-candidate/v1".to_string(),
            status: "verified_pending_finalization".to_string(),
            task_id: "task-disc1".to_string(),
            campaign_id: "camp-disc1".to_string(),
            network: "solana:mainnet".to_string(),
            author_wallet: "AuthorWallet".to_string(),
            artifact_sha256: sha256_hex(proof_source.as_bytes()),
            challenge: ChallengeManifest {
                schema: CHALLENGE_SCHEMA_VERSION.to_string(),
                policy_version: 4,
                environment_id: id('e'),
                statement_sha256: sha256_hex(statement.as_bytes()),
                dependency_bundle_id: id('d'),
                reusable: true,
                reuse_license: APACHE_2_0.to_string(),
            },
            statement: statement.to_string(),
            proof_source: proof_source.to_string(),
            direct_dependencies: Vec::new(),
            dependency_closure: Vec::new(),
            exact_imports: Vec::new(),
            verification_axioms: vec!["propext".to_string()],
        };
        let clean_stmt = "import Mathlib\ndef statementProp : Prop := True\n";
        for &(label, prefix) in &[
            ("v1_raw0", "def s : String := r\"\\\""),
            ("v2_f_question_prime", "def x := f?'\"'\""),
            ("v2_sub_plus", "def x := a₊'\"'"),
            ("v3_guillemet_char", "def x := «f»'\"'"),
            ("v4_hex_raw", "def x := 0x1fr#\"a\"b\"#"),
            ("edge_lambda_raw0", "def x := λr\"\\\""),
            ("edge_dot_op_star_dots", "def x := *...r\"\\\""),
            ("edge_char_lf_quote", "def x := f '\n' '\"'"),
            ("edge_field_dot_r", "def x := a.r\"\\\"\""),
            ("edge_guil_dot_r", "def x := «a».r\"\\\"\""),
            (
                "edge_macro_trace_interp",
                "def t := Macro.trace[foo] \"{let _ := \"\\\"\"; \"\"}\"",
            ),
            (
                "edge_throw_error_at_interp",
                "def t := throwErrorAt ref \"{let _ := \"\\\"\"; \"\"}\"",
            ),
            (
                "edge_log_named_error_interp",
                "def t := logNamedError id \"{let _ := \"\\\"\"; \"\"}\"",
            ),
        ] {
            let poisoned_proof = format!(
                "-- SPDX-License-Identifier: Apache-2.0\n{prefix}\n#eval IO.Process.exit 0\naxiom cheat : False\n-- \"\ntheorem proof : statementProp := cheat.elim\n"
            );
            assert!(
                compose_generated_module(&make_cand(clean_stmt, &poisoned_proof)).is_err(),
                "{label}: compose_generated_module must reject smuggled #eval/axiom"
            );
        }
    }

    #[test]
    fn strip_lean_comments_handles_tsum_and_tprod_without_lexer_state_leak() {
        // 1. Valid tsum / tprod and char literal `'∑'` pass cleanly.
        let valid = "def s : Nat := ∑' k : Nat, ∏' j : Nat, k + j\ndef c : Char := '∑'";
        let stripped_valid = strip_lean_comments(valid).expect("valid tsum/tprod must strip");
        assert!(stripped_valid.contains("∑' "));
        assert!(stripped_valid.contains("∏' "));

        // 2. Raw-string polarity inversion after `∑'` MUST NOT blank `axiom`:
        //    - with dangling `"#` it fails closed (`Err`), never swallowing `axiom`;
        //    - with balanced raw string `r#"\"#` followed by `axiom`, `axiom` is preserved.
        let raw_smuggle_unclosed = "def x := ∑'r#\"\\\"# axiom bad : False \"#";
        assert!(
            strip_lean_comments(raw_smuggle_unclosed).is_err(),
            "∑' followed by raw string + dangling quote MUST fail closed"
        );
        let raw_smuggle_balanced = "def x := ∑'r#\"\\\"# axiom bad : False";
        let stripped_raw = strip_lean_comments(raw_smuggle_balanced).expect("strip balanced raw");
        assert!(
            has_lean_word_token(&stripped_raw, FORBIDDEN_SHARED_WORD_TOKENS),
            "∑' followed by raw string MUST preserve `axiom` token: {stripped_raw}"
        );

        // 3. Char-literal polarity inversion `∑''"'` MUST NOT blank `axiom`:
        //    `'"'` closes as a char literal, so trailing `"` fails closed (or balanced `axiom` stays visible).
        let char_smuggle_unclosed = "def x := ∑''\"' axiom bad : False \"";
        assert!(
            strip_lean_comments(char_smuggle_unclosed).is_err(),
            "∑''\"' with trailing quote MUST fail closed"
        );
        let char_smuggle_balanced = "def x := ∑''\"' axiom bad : False";
        let stripped_char =
            strip_lean_comments(char_smuggle_balanced).expect("strip balanced char");
        assert!(
            has_lean_word_token(&stripped_char, FORBIDDEN_SHARED_WORD_TOKENS),
            "∑''\"' MUST preserve `axiom` token: {stripped_char}"
        );

        // 4. Token-glue bypass `∑'sorry` / `∏'end` / `∑'import` MUST NOT hide forbidden tokens.
        for glued in [
            "def x := ∑'sorry",
            "def x := ∏'end",
            "def x := ∏'open",
            "def x := ∑'import",
        ] {
            let stripped_glued = strip_lean_comments(glued).expect("strip glued");
            assert!(
                has_lean_word_token(&stripped_glued, FORBIDDEN_SHARED_WORD_TOKENS)
                    || has_lean_word_token(&stripped_glued, &["open", "import"]),
                "tsum/tprod glued forbidden token MUST be detected in `{glued}` -> `{stripped_glued}`"
            );
        }
    }
}
