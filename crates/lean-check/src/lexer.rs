use crate::types::{MAX_COLD_RFQ_IDENT_CHARS, MAX_COLD_RFQ_STATEMENT_BYTES};

/// Attribute names that MUST be rejected anywhere inside `@[...]` brackets
/// regardless of multi-attribute lists (`@[simp, linter]`), dotted qualifiers
/// (`@[simp, Lean.macro foo]`, `@[simp, _root_.Lean.init]`), newlines, inline
/// comments (`@[simp, /- c -/ init]`), or scope modifiers (`@[local linter]`)
/// (`LEAN-7` / `SW-2`).
pub(crate) const FORBIDDEN_ATTR_NAMES: &[(&str, &str)] = &[
    ("extern", "@[extern"),
    ("implemented_by", "@[implemented_by"),
    ("csimp", "@[csimp"),
    ("tactic", "@[tactic"),
    ("init", "@[init"),
    ("linter", "@[linter"),
    ("builtin_linter", "@[builtin_linter"),
    ("env_linter", "@[env_linter"),
    ("widget_module", "@[widget_module"),
    ("rpc_export", "@[rpc_export"),
    ("macro", "macro"),
    ("builtin_macro", "builtin_macro"),
    ("elab", "elab"),
    ("simproc", "simproc"),
    ("dsimproc", "dsimproc"),
    ("cbv_simproc", "cbv_simproc"),
    ("builtin_simproc", "builtin_simproc"),
    ("builtin_dsimproc", "builtin_dsimproc"),
    ("seval", "seval"),
    ("builtin_seval", "builtin_seval"),
    ("cbv_eval", "cbv_eval"),
    ("builtin_app_unexpander", "builtin_app_unexpander"),
    ("app_unexpander", "app_unexpander"),
    ("unexpander", "unexpander"),
    ("cmd_parser", "cmd_parser"),
    ("term_parser", "term_parser"),
    ("tactic_parser", "tactic_parser"),
    ("command_elab", "command_elab"),
    ("builtin_command_elab", "builtin_command_elab"),
    ("term_elab", "term_elab"),
    ("builtin_term_elab", "builtin_term_elab"),
    ("tactic_alt", "tactic_alt"),
    ("builtin_tactic", "builtin_tactic"),
    ("builtin_init", "builtin_init"),
    ("delab", "delab"),
    ("app_delab", "app_delab"),
    ("builtin_delab", "builtin_delab"),
    ("deriving_handler", "deriving_handler"),
    ("builtin_deriving_handler", "builtin_deriving_handler"),
];

/// Metaprogramming, attribute-registration, and environment-mutation escape
/// tokens shared between [`STATEMENT_FORBIDDEN`], [`PROOF_FORBIDDEN`],
/// [`PROOF_FORBIDDEN_TWO_STAGE`], and `spec_wall::FORBIDDEN_CATEGORY_GROUPS`
/// (`S05-P0-02` / `SW-2`).
pub(crate) const FORBIDDEN_META_ESCAPE_TOKENS: &[&str] = &[
    "@[tactic",
    "@[init",
    "@[linter",
    "@[builtin_linter",
    "@[env_linter",
    "@[widget_module",
    "@[rpc_export",
    "#eval",
    "#guard_msgs",
    "#guard",
    "run_cmd",
    "run_tac",
    "run_elab",
    "by_elab",
    "dbg_trace",
    "println!",
    "Macro.trace",
    "throwError",
    "throwErrorAt",
    "throwNamedError",
    "throwNamedErrorAt",
    "logNamedError",
    "logNamedErrorAt",
    "logNamedWarning",
    "logNamedWarningAt",
    "elab",
    "elab_rules",
    "macro",
    "builtin_macro",
    "macro_rules",
    "syntax",
    "declare_syntax_cat",
    "notation",
    "infix",
    "infixl",
    "infixr",
    "prefix",
    "postfix",
    "env_linter",
    "seval",
    "builtin_seval",
    "cbv_eval",
    "builtin_app_unexpander",
    "cmd_parser",
    "term_parser",
    "tactic_parser",
    "quotPrecheck",
    "simproc",
    "dsimproc",
    "cbv_simproc",
    "builtin_simproc",
    "builtin_dsimproc",
    "declare_aesop_rule_sets",
    "register_simp_attr",
    "attribute",
    "export",
    "initialize",
    "builtin_initialize",
    "builtin_init",
    "command_elab",
    "builtin_command_elab",
    "term_elab",
    "builtin_term_elab",
    "tactic",
    "tactic_alt",
    "builtin_tactic",
    "delab",
    "app_delab",
    "builtin_delab",
    "app_unexpander",
    "unexpander",
    "deriving_handler",
    "builtin_deriving_handler",
    "Lean.Elab",
    "Lean.Meta",
    "Lean.Core",
    "Lean.Parser",
    "Lean.Compiler",
    "Lean.Name",
    "Lean.Expr",
    "Lean.Environment",
    "Lean.MonadEnv",
    "Lean.getEnv",
    "Lean.modifyEnv",
    "Lean.setEnv",
    "Lean.addDecl",
    "Lean.addAndCompile",
    "Lean.mkEmptyEnvironment",
    "Lean.writeModule",
    "Lean.importModules",
    "Lean.KeyedDeclsAttribute",
    "Lean.PersistentEnvExtension",
    "Lean.registerEnvExtension",
    "Lean.registerSimplePersistentEnvExtension",
    "Lean.initSearchPath",
    "Lean.findSysroot",
    "setEnv",
    "modifyEnv",
    "addDecl",
    "addAndCompile",
    "mkEmptyEnvironment",
    "writeModule",
    "importModules",
    "registerEnvExtension",
    "registerSimplePersistentEnvExtension",
    "mkStr",
    "mkStr1",
    "mkStr2",
    "mkStr3",
    "mkStr4",
    "mkStr5",
    "mkStr6",
    "mkStr7",
    "mkStr8",
];

/// Host process, filesystem, environment, and network IO escape tokens shared
/// between [`STATEMENT_FORBIDDEN`], [`PROOF_FORBIDDEN`],
/// [`PROOF_FORBIDDEN_TWO_STAGE`], and `spec_wall::FORBIDDEN_CATEGORY_GROUPS`
/// (`S05-P0-02`).
pub(crate) const FORBIDDEN_HOST_IO_TOKENS: &[&str] = &[
    "System.Process",
    "System.FilePath",
    "IO.Process",
    "IO.FS",
    "IO.getEnv",
    "IO.currentDir",
    "IO.appPath",
    "IO.println",
    "IO.eprintln",
    "IO.print",
    "IO.eprint",
    "IO.getStdin",
    "IO.getStdout",
    "IO.getStderr",
    "IO.mkRef",
    "IO.asTask",
    "IO.Promise",
    "IO",
    "BaseIO",
    "EIO",
    "Std.Http",
    "Std.Net",
    "Std.Internal.UV",
];

/// Tokens rejected in the STATEMENT source (v1 conservatism): a statement that
/// smuggles axioms or meta-programs is a malformed campaign, not a failed proof.
pub const STATEMENT_FORBIDDEN: &[&str] = &[
    "@[extern",
    "@[implemented_by",
    "@[csimp",
    "@[tactic",
    "@[init",
    "@[linter",
    "@[builtin_linter",
    "@[env_linter",
    "@[widget_module",
    "@[rpc_export",
    "axiom",
    "sorry",
    "sorryAx",
    "admit",
    "native_decide",
    "ofReduceBool",
    "ofReduceNat",
    "reduceNat",
    "reduceBool",
    "trustCompiler",
    "debug.skipKernelTC",
    "skipKernelTC",
    "debug.proofAsSorry",
    "proofAsSorry",
    "debug.byAsSorry",
    "byAsSorry",
    "debug.terminalTacticsAsSorry",
    "terminalTacticsAsSorry",
    "compiler.extract_closed",
    "quotPrecheck",
    "#eval",
    "#guard_msgs",
    "#guard",
    "run_cmd",
    "run_tac",
    "run_elab",
    "by_elab",
    "dbg_trace",
    "println!",
    "Macro.trace",
    "throwError",
    "throwErrorAt",
    "throwNamedError",
    "throwNamedErrorAt",
    "logNamedError",
    "logNamedErrorAt",
    "logNamedWarning",
    "logNamedWarningAt",
    "elab",
    "elab_rules",
    "macro",
    "builtin_macro",
    "macro_rules",
    "syntax",
    "declare_syntax_cat",
    "notation",
    "infix",
    "infixl",
    "infixr",
    "prefix",
    "postfix",
    "env_linter",
    "seval",
    "builtin_seval",
    "cbv_eval",
    "builtin_app_unexpander",
    "cmd_parser",
    "term_parser",
    "tactic_parser",
    "simproc",
    "dsimproc",
    "cbv_simproc",
    "builtin_simproc",
    "builtin_dsimproc",
    "declare_aesop_rule_sets",
    "register_simp_attr",
    "attribute",
    "export",
    "unsafe",
    "unsafeBaseIO",
    "unsafeIO",
    "unsafeEIO",
    "partial",
    "opaque",
    "extern",
    "implemented_by",
    "csimp",
    "initialize",
    "builtin_initialize",
    "builtin_init",
    "command_elab",
    "builtin_command_elab",
    "term_elab",
    "builtin_term_elab",
    "tactic",
    "tactic_alt",
    "builtin_tactic",
    "delab",
    "app_delab",
    "builtin_delab",
    "app_unexpander",
    "unexpander",
    "deriving_handler",
    "builtin_deriving_handler",
    "System.Process",
    "System.FilePath",
    "IO.Process",
    "IO.FS",
    "IO.getEnv",
    "IO.currentDir",
    "IO.appPath",
    "IO.println",
    "IO.eprintln",
    "IO.print",
    "IO.eprint",
    "IO.getStdin",
    "IO.getStdout",
    "IO.getStderr",
    "IO.mkRef",
    "IO.asTask",
    "IO.Promise",
    "IO",
    "BaseIO",
    "EIO",
    "Std.Http",
    "Std.Net",
    "Std.Internal.UV",
    "Lean.Elab",
    "Lean.Meta",
    "Lean.Core",
    "Lean.Parser",
    "Lean.Compiler",
    "Lean.Name",
    "Lean.Expr",
    "Lean.Environment",
    "Lean.MonadEnv",
    "Lean.getEnv",
    "Lean.modifyEnv",
    "Lean.setEnv",
    "Lean.addDecl",
    "Lean.addAndCompile",
    "Lean.mkEmptyEnvironment",
    "Lean.writeModule",
    "Lean.importModules",
    "Lean.KeyedDeclsAttribute",
    "Lean.PersistentEnvExtension",
    "Lean.registerEnvExtension",
    "Lean.registerSimplePersistentEnvExtension",
    "Lean.initSearchPath",
    "Lean.findSysroot",
    "Lean.ofReduceBool",
    "Lean.ofReduceNat",
    "Lean.reduceNat",
    "Lean.reduceBool",
    "Lean.trustCompiler",
    "setEnv",
    "modifyEnv",
    "addDecl",
    "addAndCompile",
    "mkEmptyEnvironment",
    "writeModule",
    "importModules",
    "registerEnvExtension",
    "registerSimplePersistentEnvExtension",
    "mkStr",
    "mkStr1",
    "mkStr2",
    "mkStr3",
    "mkStr4",
    "mkStr5",
    "mkStr6",
    "mkStr7",
    "mkStr8",
];

/// Tokens rejected in the PROOF source. Rejects unsound axioms (`axiom`,
/// `constant`, `sorry`, `sorryAx`, `admit`, `native_decide`, `ofReduceBool`,
/// `ofReduceNat`, `reduceNat`, `reduceBool`, `trustCompiler`), FFI/runtime
/// overrides (`@[extern`, `@[implemented_by`, `@[csimp`, `unsafe`, `partial`,
/// `opaque`), elaboration/meta commands, notation overrides, section `variable`
/// injection, namespace shadowing, and host process/filesystem namespaces.
pub const PROOF_FORBIDDEN: &[&str] = &[
    "@[extern",
    "@[implemented_by",
    "@[csimp",
    "@[tactic",
    "@[init",
    "@[linter",
    "@[builtin_linter",
    "@[env_linter",
    "@[widget_module",
    "@[rpc_export",
    "axiom",
    "constant",
    "sorry",
    "sorryAx",
    "admit",
    "native_decide",
    "ofReduceBool",
    "ofReduceNat",
    "reduceNat",
    "reduceBool",
    "trustCompiler",
    "debug.skipKernelTC",
    "skipKernelTC",
    "debug.proofAsSorry",
    "proofAsSorry",
    "debug.byAsSorry",
    "byAsSorry",
    "debug.terminalTacticsAsSorry",
    "terminalTacticsAsSorry",
    "compiler.extract_closed",
    "quotPrecheck",
    "#eval",
    "#guard_msgs",
    "#guard",
    "#print",
    "#reduce",
    "#synth",
    "#check",
    "run_cmd",
    "run_tac",
    "run_elab",
    "by_elab",
    "dbg_trace",
    "println!",
    "Macro.trace",
    "throwError",
    "throwErrorAt",
    "throwNamedError",
    "throwNamedErrorAt",
    "logNamedError",
    "logNamedErrorAt",
    "logNamedWarning",
    "logNamedWarningAt",
    "elab",
    "elab_rules",
    "macro",
    "builtin_macro",
    "macro_rules",
    "syntax",
    "declare_syntax_cat",
    "notation",
    "local",
    "scoped",
    "infix",
    "infixl",
    "infixr",
    "prefix",
    "postfix",
    "env_linter",
    "seval",
    "builtin_seval",
    "cbv_eval",
    "builtin_app_unexpander",
    "cmd_parser",
    "term_parser",
    "tactic_parser",
    "simproc",
    "dsimproc",
    "cbv_simproc",
    "builtin_simproc",
    "builtin_dsimproc",
    "declare_aesop_rule_sets",
    "register_simp_attr",
    "attribute",
    "variable",
    "section",
    "namespace",
    "end",
    "open",
    "export",
    "unsafe",
    "unsafeBaseIO",
    "unsafeIO",
    "unsafeEIO",
    "partial",
    "opaque",
    "extern",
    "implemented_by",
    "csimp",
    "init",
    "initialize",
    "builtin_initialize",
    "builtin_init",
    "command_elab",
    "builtin_command_elab",
    "term_elab",
    "builtin_term_elab",
    "tactic",
    "tactic_alt",
    "builtin_tactic",
    "delab",
    "app_delab",
    "builtin_delab",
    "app_unexpander",
    "unexpander",
    "deriving_handler",
    "builtin_deriving_handler",
    "System.Process",
    "System.FilePath",
    "IO.Process",
    "IO.FS",
    "IO.getEnv",
    "IO.currentDir",
    "IO.appPath",
    "IO.println",
    "IO.eprintln",
    "IO.print",
    "IO.eprint",
    "IO.getStdin",
    "IO.getStdout",
    "IO.getStderr",
    "IO.mkRef",
    "IO.asTask",
    "IO.Promise",
    "IO",
    "BaseIO",
    "EIO",
    "Std.Http",
    "Std.Net",
    "Std.Internal.UV",
    "Lean.Elab",
    "Lean.Meta",
    "Lean.Core",
    "Lean.Parser",
    "Lean.Compiler",
    "Lean.Name",
    "Lean.Expr",
    "Lean.Environment",
    "Lean.MonadEnv",
    "Lean.getEnv",
    "Lean.modifyEnv",
    "Lean.setEnv",
    "Lean.addDecl",
    "Lean.addAndCompile",
    "Lean.mkEmptyEnvironment",
    "Lean.writeModule",
    "Lean.importModules",
    "Lean.KeyedDeclsAttribute",
    "Lean.PersistentEnvExtension",
    "Lean.registerEnvExtension",
    "Lean.registerSimplePersistentEnvExtension",
    "Lean.initSearchPath",
    "Lean.findSysroot",
    "Lean.ofReduceBool",
    "Lean.ofReduceNat",
    "Lean.reduceNat",
    "Lean.reduceBool",
    "Lean.trustCompiler",
    "setEnv",
    "modifyEnv",
    "addDecl",
    "addAndCompile",
    "mkEmptyEnvironment",
    "writeModule",
    "importModules",
    "registerEnvExtension",
    "registerSimplePersistentEnvExtension",
    "mkStr",
    "mkStr1",
    "mkStr2",
    "mkStr3",
    "mkStr4",
    "mkStr5",
    "mkStr6",
    "mkStr7",
    "mkStr8",
];

/// Forbidden proof tokens in Two-Stage mode (`TargetStatement.lean`,
/// `Submission.lean`, and `Check.lean` compiled as separate `.olean` modules
/// and kernel-verified via `lean4export` + `nanoda_bin`).
///
/// Permits standard Lean 4 module structuring (`namespace`, `section`, `end`,
/// `variable`, `include`, `omit`, safe `attribute [...]` / `local instance` /
/// `local attribute`, and `open [scoped] <Namespace>+ [hiding <Ident>+] [in]`)
/// inside `Submission.lean` because isolated `.olean` compilation +
/// `Check.swarm_verify_guard` prevent section variables or helper namespaces
/// from leaking hypotheses into the verified theorem type. Parser-extension
/// and meta commands (`#guard_msgs`, `#guard`, `notation`, `infix`, `infixl`,
/// `infixr`, `prefix`, `postfix`, `declare_syntax_cat`, `simproc`, `dsimproc`,
/// `declare_aesop_rule_sets`, `register_simp_attr`, `init`, `initialize`,
/// `builtin_initialize`) and reserved namespaces (`SwarmVerifyTarget`,
/// `_root_`, `Lean`, `System`, `IO`, `TargetStatement`, `Submission`, `Check`)
/// remain explicitly blocked so `Submission.lean` cannot alter how `Check.lean`
/// elaborates `swarm_verify_guard`.
pub const PROOF_FORBIDDEN_TWO_STAGE: &[&str] = &[
    "@[extern",
    "@[implemented_by",
    "@[csimp",
    "@[tactic",
    "@[init",
    "@[linter",
    "@[builtin_linter",
    "@[env_linter",
    "@[widget_module",
    "@[rpc_export",
    "axiom",
    "sorry",
    "sorryAx",
    "admit",
    "native_decide",
    "ofReduceBool",
    "ofReduceNat",
    "reduceNat",
    "reduceBool",
    "trustCompiler",
    "debug.skipKernelTC",
    "skipKernelTC",
    "debug.proofAsSorry",
    "proofAsSorry",
    "debug.byAsSorry",
    "byAsSorry",
    "debug.terminalTacticsAsSorry",
    "terminalTacticsAsSorry",
    "compiler.extract_closed",
    "quotPrecheck",
    "#eval",
    "#guard_msgs",
    "#guard",
    "run_cmd",
    "run_tac",
    "run_elab",
    "by_elab",
    "dbg_trace",
    "println!",
    "Macro.trace",
    "throwError",
    "throwErrorAt",
    "throwNamedError",
    "throwNamedErrorAt",
    "logNamedError",
    "logNamedErrorAt",
    "logNamedWarning",
    "logNamedWarningAt",
    "elab",
    "elab_rules",
    "macro",
    "builtin_macro",
    "macro_rules",
    "syntax",
    "declare_syntax_cat",
    "notation",
    "infix",
    "infixl",
    "infixr",
    "prefix",
    "postfix",
    "env_linter",
    "seval",
    "builtin_seval",
    "cbv_eval",
    "builtin_app_unexpander",
    "cmd_parser",
    "term_parser",
    "tactic_parser",
    "simproc",
    "dsimproc",
    "cbv_simproc",
    "builtin_simproc",
    "builtin_dsimproc",
    "declare_aesop_rule_sets",
    "register_simp_attr",
    "attribute",
    "open",
    "export",
    "unsafe",
    "unsafeBaseIO",
    "unsafeIO",
    "unsafeEIO",
    "partial",
    "opaque",
    "extern",
    "implemented_by",
    "csimp",
    "init",
    "initialize",
    "builtin_initialize",
    "builtin_init",
    "command_elab",
    "builtin_command_elab",
    "term_elab",
    "builtin_term_elab",
    "tactic",
    "tactic_alt",
    "builtin_tactic",
    "delab",
    "app_delab",
    "builtin_delab",
    "app_unexpander",
    "unexpander",
    "deriving_handler",
    "builtin_deriving_handler",
    "System.Process",
    "System.FilePath",
    "IO.Process",
    "IO.FS",
    "IO.getEnv",
    "IO.currentDir",
    "IO.appPath",
    "IO.println",
    "IO.eprintln",
    "IO.print",
    "IO.eprint",
    "IO.getStdin",
    "IO.getStdout",
    "IO.getStderr",
    "IO.mkRef",
    "IO.asTask",
    "IO.Promise",
    "IO",
    "BaseIO",
    "EIO",
    "Std.Http",
    "Std.Net",
    "Std.Internal.UV",
    "Lean.Elab",
    "Lean.Meta",
    "Lean.Core",
    "Lean.Parser",
    "Lean.Compiler",
    "Lean.Name",
    "Lean.Expr",
    "Lean.Environment",
    "Lean.MonadEnv",
    "Lean.getEnv",
    "Lean.modifyEnv",
    "Lean.setEnv",
    "Lean.addDecl",
    "Lean.addAndCompile",
    "Lean.mkEmptyEnvironment",
    "Lean.writeModule",
    "Lean.importModules",
    "Lean.KeyedDeclsAttribute",
    "Lean.PersistentEnvExtension",
    "Lean.registerEnvExtension",
    "Lean.registerSimplePersistentEnvExtension",
    "Lean.initSearchPath",
    "Lean.findSysroot",
    "Lean.ofReduceBool",
    "Lean.ofReduceNat",
    "Lean.reduceNat",
    "Lean.reduceBool",
    "Lean.trustCompiler",
    "setEnv",
    "modifyEnv",
    "addDecl",
    "addAndCompile",
    "mkEmptyEnvironment",
    "writeModule",
    "importModules",
    "registerEnvExtension",
    "registerSimplePersistentEnvExtension",
    "mkStr",
    "mkStr1",
    "mkStr2",
    "mkStr3",
    "mkStr4",
    "mkStr5",
    "mkStr6",
    "mkStr7",
    "mkStr8",
];

/// Command-level parser-extension / export keywords that are strictly blocked
/// in command position (start of line, after `;`, after visibility/scope
/// modifiers `local`/`scoped`/`private`/`protected`/`@[...]`, or inside
/// `@[...]`) in Two-Stage mode while allowing ordinary local variable and
/// binder identifiers (`let init := 0`, `fun prefix => ...`, `(postfix : List Nat)`).
pub const TWO_STAGE_COMMAND_ONLY_FORBIDDEN: &[&str] = &[
    "init", "prefix", "postfix", "notation", "infix", "infixl", "infixr", "export",
];
const RESERVED_ROOTS: &[&str] = &[
    "SwarmVerifyTarget",
    "SwarmProofs",
    "_root_",
    "Lean",
    "Lake",
    "System",
    "IO",
    "TargetStatement",
    "Submission",
    "Check",
    "Challenge",
];

pub(crate) fn reserved_namespace_violation(cleaned_proof: &str) -> Option<(String, usize)> {
    for (idx, line) in cleaned_proof.split('\n').enumerate() {
        let mut rest = line.trim_start();
        while let Some(pos) = rest.find("namespace") {
            let before_ok = rest[..pos]
                .chars()
                .next_back()
                .is_none_or(|c| !is_lean_ident_continue(c) && c != '.');
            let after = &rest[pos + "namespace".len()..];
            if before_ok && after.starts_with(char::is_whitespace) {
                let ns_ident = after.split_whitespace().next().unwrap_or("");
                if ns_ident.is_empty() || !is_valid_lean_namespace_ident(ns_ident) {
                    return Some((ns_ident.to_string(), idx + 1));
                }
                let root = ns_ident.split('.').next().unwrap_or("");
                if RESERVED_ROOTS.contains(&root) {
                    return Some((ns_ident.to_string(), idx + 1));
                }
            }
            rest = after;
        }
    }
    None
}

/// Detect qualified (or reserved-root) declarations targeting [`RESERVED_ROOTS`]
/// without opening a `namespace` block — e.g.
/// `theorem SwarmProofs.Generated.Fake.proof : ...`,
/// `def _root_.SwarmProofs.Generated.X := ...`,
/// `lemma «SwarmProofs».Generated.Fake.p : ...`, or
/// `def SwarmVerifyTarget.statementProp : Prop := True` (`P2-02`).
///
/// Permits legitimate `def _root_.statementProp` (single non-reserved segment
/// after `_root_.`), which is already checked for redeclaration separately.
pub(crate) fn reserved_qualified_declaration_violation(
    cleaned_source: &str,
) -> Option<(String, usize)> {
    const DECL_KEYWORDS: &[&str] = &[
        "theorem",
        "lemma",
        "def",
        "abbrev",
        "structure",
        "inductive",
        "class",
        "instance",
        "opaque",
        "axiom",
    ];
    for (idx, line) in cleaned_source.split('\n').enumerate() {
        for kw in DECL_KEYWORDS {
            let mut rest = line;
            while let Some(pos) = rest.find(kw) {
                let before_ok = rest[..pos]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !is_lean_ident_continue(c) && c != '.');
                let after = &rest[pos + kw.len()..];
                if before_ok && after.starts_with(char::is_whitespace) {
                    let trimmed = after.trim_start();
                    let token_end = trimmed
                        .find(|c: char| {
                            c.is_whitespace()
                                || matches!(c, ':' | '(' | '{' | '[' | '=' | ',' | ';')
                        })
                        .unwrap_or(trimmed.len());
                    let raw_ident = &trimmed[..token_end];
                    if !raw_ident.is_empty() {
                        let unescaped: String = raw_ident
                            .chars()
                            .filter(|&c| c != '«' && c != '»')
                            .collect();
                        let mut segments = unescaped.split('.').peekable();
                        let mut had_root_prefix = false;
                        while segments.peek() == Some(&"_root_") {
                            had_root_prefix = true;
                            segments.next();
                        }
                        let rem: Vec<&str> = segments.collect();
                        if let Some(&first) = rem.first() {
                            let is_qualified = rem.len() >= 2;
                            let is_reserved_unqualified =
                                matches!(first, "SwarmProofs" | "SwarmVerifyTarget");
                            if (is_qualified && RESERVED_ROOTS.contains(&first))
                                || is_reserved_unqualified
                                || (had_root_prefix && RESERVED_ROOTS.contains(&first))
                            {
                                return Some((raw_ident.to_string(), idx + 1));
                            }
                        } else if had_root_prefix {
                            return Some((raw_ident.to_string(), idx + 1));
                        }
                    }
                }
                rest = after;
            }
        }
    }
    None
}
pub(crate) fn is_valid_lean_decl_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_alphabetic() && first != '_' {
        return false;
    }
    chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '\''))
}

#[derive(Debug, Default)]
struct LexScanResult {
    cleaned: String,
    block_depth: usize,
    in_string: bool,
    in_raw_string: bool,
    malformed_guillemet: bool,
    has_interpolated_string: bool,
}

/// Detect disallowed Lean interpolated string literals (`s!"..."`, `m!"..."`, etc.),
/// unclosed `/- ... -/` block comments, unclosed `"..."` / `r#"..."#` string
/// literals, or unclosed/unmatched `«...»` guillemet identifiers.
pub(crate) fn has_unclosed_delimiters(source: &str) -> Option<&'static str> {
    let scan = scan_lean_comments(source);
    if scan.has_interpolated_string {
        Some("interpolated string literal (not permitted by policy)")
    } else if scan.block_depth > 0 {
        Some("unclosed block comment `/-`")
    } else if scan.in_string || scan.in_raw_string {
        Some("unclosed string literal")
    } else if scan.malformed_guillemet {
        Some("unclosed or unmatched guillemet identifier `«...»`")
    } else {
        None
    }
}

/// Strip `-- ...` line comments and nested `/- ... -/` block comments, mask
/// string/char literal interiors to spaces, normalize `«ident»` guillemet
/// identifiers to `ident`, and canonicalize `@[  attr` whitespace while
/// preserving exact 1-indexed line numbers.
pub(crate) fn strip_lean_comments(source: &str) -> String {
    scan_lean_comments(source).cleaned
}

/// Full-file stateful comment/string scan that returns `Some(cleaned)` ONLY
/// when all block comments, string literals, raw strings, and guillemets are
/// cleanly closed and no interpolated strings were seen (`S05-P0-01`).
pub(crate) fn scan_lean_comments_closed(source: &str) -> Option<String> {
    let scan = scan_lean_comments(source);
    if scan.block_depth > 0
        || scan.in_string
        || scan.in_raw_string
        || scan.malformed_guillemet
        || scan.has_interpolated_string
    {
        None
    } else {
        Some(scan.cleaned)
    }
}

pub(crate) fn is_ident_continue_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '\'')
}

/// Exact Lean 4 `Init/Meta/Defs.lean` `isLetterLike` predicate.
pub(crate) fn is_lean_letter_like(c: char) -> bool {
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

/// Exact Lean 4 `Init/Meta/Defs.lean` `isSubScriptAlnum` predicate.
/// Deliberately excludes subscript operators like `'₊'` (U+208A) and `'₋'` (U+208B).
pub(crate) fn is_lean_subscript_alnum(c: char) -> bool {
    let v = c as u32;
    (0x2080..=0x2089).contains(&v)
        || (0x2090..=0x209c).contains(&v)
        || (0x1d62..=0x1d6a).contains(&v)
        || v == 0x2c7c
}

/// Exact Lean 4 `Init/Meta/Defs.lean` + `Init/Data/Char/Basic.lean` `isIdFirst`.
pub(crate) fn is_lean_id_first(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || is_lean_letter_like(c)
}

/// Exact Lean 4 `Init/Meta/Defs.lean` + `Init/Data/Char/Basic.lean` `isIdRest`.
pub(crate) fn is_lean_id_rest(c: char) -> bool {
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

/// Lean 4 standalone keywords/macros (without a trailing `!`) that accept an
/// `interpolatedStr` directly after whitespace/comments.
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
    /// True iff `.` was immediately preceded by `TokenMode::Ident` or a closed
    /// guillemet (`a.r`, `«a».r`, `` `a.r ``, `` `«a».r ``), NOT by operators
    /// like `*...r`, `"a"...r`, `"a"<...r`, `a..r`, `|>.r`, or standalone `.r`.
    prev_was_ident_dot: bool,
    /// True iff the immediately preceding char was `` ` `` (Name literal start).
    prev_was_backtick: bool,
    /// True iff the immediately preceding token was a cleanly closed guillemet `»`.
    prev_was_closed_guillemet: bool,
    /// True iff the last non-whitespace/non-comment token can introduce a Lean 4
    /// interpolated string (`s!`, `m!`, `f!`, `println!`, `«s»!`, `«s!»`,
    /// `dbg_trace`, `throwError`, etc.). Preserved across whitespace & comments.
    prev_was_interp_prefix: bool,
    /// Prefix of the active `TokenMode::Ident` (capped at 32 bytes) for exact
    /// keyword matching against [`INTERP_STRING_KEYWORDS`].
    ident_buf: String,
    /// True iff the active `TokenMode::Ident` exceeded 32 bytes.
    ident_overflowed: bool,
    /// True iff the most recent char of the active `TokenMode::Ident` was `'!'`.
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

    /// Preserve `prev_was_interp_prefix` across ASCII/Unicode whitespace and
    /// `--` / `/- ... -/` comments while clearing identifier/dot/backtick state.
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

    fn finish_guillemet(&mut self, closed_cleanly: bool, content: &str) {
        self.mode = TokenMode::None;
        self.number_end = 0;
        self.prev_was_ident_dot = false;
        self.prev_was_backtick = false;
        self.prev_was_closed_guillemet = closed_cleanly;
        self.prev_was_interp_prefix = closed_cleanly && is_interp_ident(content);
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
/// `Lean.Parser.numberFnAux`: `0x[0-9a-fA-F_]+`, `0b[01_]+`, `0o[0-7_]+`, or
/// `[0-9][0-9_]*` with optional `.[0-9_]+` (never consuming `..`) and optional
/// `[eE][+-]?[0-9_]+` (or bare `.[eE][+-]?[0-9_]+`).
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

fn match_char_literal_len(s: &str) -> Option<usize> {
    // `s` starts at `'`. Match `'c'` (including literal `'\n'` / `'\r'`,
    // matching Lean 4 `charLitFnAux`), `'\c'`, `'\xHH'`, or `'\uHHHH'`.
    let rest = s.strip_prefix('\'')?;
    let mut chars = rest.char_indices();
    let (_, c1) = chars.next()?;
    if c1 == '\'' {
        return None;
    }
    if c1 != '\\' {
        let (close_idx, c2) = chars.next()?;
        if c2 == '\'' {
            return Some(1 + close_idx + 1);
        }
        return None;
    }
    let (_, esc) = chars.next()?;
    if esc == '\n' || esc == '\r' {
        return None;
    }
    let hex_digits = match esc {
        'x' => 2,
        'u' => 4,
        _ => 0,
    };
    for _ in 0..hex_digits {
        let (_, hd) = chars.next()?;
        if !hd.is_ascii_hexdigit() {
            return None;
        }
    }
    let (close_idx, close_q) = chars.next()?;
    if close_q == '\'' {
        Some(1 + close_idx + 1)
    } else {
        None
    }
}

fn match_raw_string_opener_bytes(bytes: &[u8]) -> Option<usize> {
    let after_r = bytes.strip_prefix(b"r")?;
    let mut hashes = 0usize;
    while hashes < after_r.len() && after_r[hashes] == b'#' {
        hashes = hashes.saturating_add(1);
    }
    if after_r.get(hashes) == Some(&b'"') {
        Some(hashes)
    } else {
        None
    }
}

fn match_raw_string_opener(s: &str) -> Option<usize> {
    // Lean 4 raw string literal: `r` followed by 0+ `#` and `"`. Returns hash count.
    match_raw_string_opener_bytes(s.as_bytes())
}

fn scan_lean_comments(source: &str) -> LexScanResult {
    let bytes = source.as_bytes();
    let mut out = String::with_capacity(source.len());
    let mut i = 0usize;
    let mut block_depth = 0usize;
    let mut block_start_out_idx = 0usize;
    let mut block_start_src_idx = 0usize;
    let mut in_string = false;
    let mut raw_string_hashes: Option<usize> = None;
    let mut in_guillemet = false;
    let mut malformed_guillemet = false;
    let mut guillemet_buf = String::new();
    let mut tok = LexTokenState::default();
    let mut has_interpolated_string = false;

    const GUILLEMET_OPAQUE_KEYWORDS: &[&str] = &[
        "in", "let", "fun", "λ", "have", "suffices", "obtain", "rcases", "rintro", "intro",
        "intros", "exact", "apply", "refine", "return", "if", "then", "else", "match", "with",
        "for", "while", "do", "by", "show", "from", "use", "exists", "∃", "∀", "forall", "where",
    ];

    while i < bytes.len() {
        if block_depth > 0 {
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'-' {
                block_depth += 1;
                out.push_str("  ");
                i += 2;
                continue;
            }
            if i + 1 < bytes.len() && bytes[i] == b'-' && bytes[i + 1] == b'/' {
                block_depth -= 1;
                out.push_str("  ");
                i += 2;
                if block_depth == 0 {
                    tok.on_whitespace_or_comment();
                }
                continue;
            }
            let ch = source[i..].chars().next().unwrap_or('\0');
            if ch == '\n' {
                out.push('\n');
            } else {
                out.push(' ');
            }
            i += ch.len_utf8();
            continue;
        }

        if let Some(hashes) = raw_string_hashes {
            let ch = source[i..].chars().next().unwrap_or('\0');
            if ch == '"'
                && i + 1 + hashes <= bytes.len()
                && bytes[i + 1..i + 1 + hashes].iter().all(|&b| b == b'#')
            {
                out.push('"');
                for _ in 0..hashes {
                    out.push('#');
                }
                i += 1 + hashes;
                raw_string_hashes = None;
                tok.clear_all();
                continue;
            }
            if ch == '\n' {
                out.push('\n');
            } else {
                out.push(' ');
            }
            i += ch.len_utf8();
            continue;
        }

        if in_string {
            let ch = source[i..].chars().next().unwrap_or('\0');
            if ch == '\\' && i + 1 < bytes.len() {
                i += ch.len_utf8();
                let next_ch = source[i..].chars().next().unwrap_or('\0');
                if next_ch == '\n' {
                    out.push(' ');
                    out.push('\n');
                } else {
                    out.push_str("  ");
                }
                i += next_ch.len_utf8();
                continue;
            }
            if ch == '"' {
                in_string = false;
                out.push('"');
                i += 1;
                tok.clear_all();
                continue;
            }
            if ch == '\n' {
                out.push('\n');
            } else {
                out.push(' ');
            }
            i += ch.len_utf8();
            continue;
        }

        if in_guillemet {
            let ch = source[i..].chars().next().unwrap_or('\0');
            if ch == '\n' || ch == '«' {
                malformed_guillemet = true;
                in_guillemet = false;
                guillemet_buf.clear();
                out.push(if ch == '\n' { '\n' } else { ' ' });
                i += ch.len_utf8();
                tok.clear_all();
                continue;
            }
            if ch == '»' {
                in_guillemet = false;
                i += ch.len_utf8();
                let was_empty = guillemet_buf.is_empty();
                if was_empty {
                    malformed_guillemet = true;
                    out.push(' ');
                } else if guillemet_buf
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '\''))
                    && !GUILLEMET_OPAQUE_KEYWORDS.contains(&guillemet_buf.as_str())
                {
                    // Plain ASCII identifier guillemets (e.g. `«sorryAx»`, `«axiom»`,
                    // `«extern»`, `«IO»`) unwrap so forbidden-token checks catch
                    // them identically to unquoted identifiers.
                    out.push_str(&guillemet_buf);
                } else {
                    // F2-3 / S05-P1-01: Guillemet identifiers carrying punctuation
                    // (e.g. `«(»`, `«]»`, `«/-»`, `«!»`), non-ASCII symbols/letters
                    // (`«λ»`, `«∀»`, `«∃»`), or expression keywords (`«by»`, `«let»`,
                    // `«in»`) are opaque identifier tokens in Lean 4 and MUST NOT
                    // emit raw delimiters/keywords that can desynchronize bracket
                    // depth, attribute blocks, or command-position checks.
                    for _ in guillemet_buf.chars() {
                        out.push('_');
                    }
                }
                let next_ch = source[i..].chars().next();
                if next_ch.is_some_and(|nc| is_lean_id_rest(nc) || nc == '«') {
                    out.push(' ');
                }
                tok.finish_guillemet(!was_empty, &guillemet_buf);
                guillemet_buf.clear();
                continue;
            }
            guillemet_buf.push(ch);
            i += ch.len_utf8();
            continue;
        }

        if tok.mode == TokenMode::Number {
            let end = tok.number_end;
            out.push_str(&source[i..end]);
            i = end;
            tok.clear_all();
            continue;
        }

        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'-' {
            block_depth = 1;
            block_start_out_idx = out.len();
            block_start_src_idx = i;
            out.push_str("  ");
            i += 2;
            tok.on_whitespace_or_comment();
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'-' && bytes[i + 1] == b'-' {
            while i < bytes.len() && bytes[i] != b'\n' {
                out.push(' ');
                i += 1;
            }
            tok.on_whitespace_or_comment();
            continue;
        }

        if tok.mode == TokenMode::None && bytes[i].is_ascii_digit() {
            let num_len = scan_lean_number_len(bytes, i);
            if num_len > 0 {
                tok.start_number(i + num_len);
                continue;
            }
        }
        if tok.can_start_raw_string() {
            if let Some(hashes) = match_raw_string_opener(&source[i..]) {
                raw_string_hashes = Some(hashes);
                out.push('r');
                for _ in 0..hashes {
                    out.push('#');
                }
                out.push('"');
                i += 1 + hashes + 1;
                tok.clear_all();
                continue;
            }
        }
        if tok.can_start_char_literal() && bytes[i] == b'\'' {
            if let Some(lit_len) = match_char_literal_len(&source[i..]) {
                if &bytes[i + 1..i + lit_len - 1] == b"\n" {
                    out.push_str(" \n ");
                } else {
                    out.push('\'');
                    out.push(' ');
                    out.push('\'');
                }
                i += lit_len;
                tok.clear_all();
                continue;
            }
        }

        let ch = source[i..].chars().next().unwrap_or('\0');
        if ch == '"' {
            if tok.is_interp_prefix() {
                has_interpolated_string = true;
            }
            if has_interpolated_string {
                // Fail-closed: refuse to mask quoted spans after detecting an
                // interpolated string (`s!"..."`, `s! "..."`, `dbg_trace "..."`,
                // `throwError "..."`, etc.), so lexer-inversion payloads can
                // neither hide forbidden tokens nor zero out `compute_proof_metrics`.
                out.push('"');
                i += 1;
                tok.clear_all();
                continue;
            }
            in_string = true;
            out.push('"');
            i += 1;
            tok.clear_all();
            continue;
        }
        if ch == '«' {
            if out.chars().next_back().is_some_and(is_lean_id_rest) {
                out.push(' ');
            }
            in_guillemet = true;
            guillemet_buf.clear();
            i += ch.len_utf8();
            tok.clear_all();
            continue;
        }
        if ch == '»' {
            malformed_guillemet = true;
            out.push(' ');
            i += ch.len_utf8();
            tok.clear_all();
            continue;
        }
        if ch == '@' && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            out.push_str("@[");
            i += 2;
            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                i += 1;
            }
            tok.clear_all();
            continue;
        }

        out.push(ch);
        i += ch.len_utf8();
        tok.advance_char(ch);
    }

    if in_guillemet {
        malformed_guillemet = true;
    }
    if block_depth > 0 {
        out.truncate(block_start_out_idx);
        out.push_str(&source[block_start_src_idx..]);
    }
    LexScanResult {
        cleaned: out,
        block_depth,
        in_string,
        in_raw_string: raw_string_hashes.is_some(),
        malformed_guillemet,
        has_interpolated_string,
    }
}

fn push_masked_preserving_bytes(out: &mut String, ch: char) {
    if ch == '\n' {
        out.push('\n');
    } else {
        for _ in 0..ch.len_utf8() {
            out.push(' ');
        }
    }
}

fn scan_block_comment_preserving_offsets(source: &str, out: &mut String, i: &mut usize) -> bool {
    let bytes = source.as_bytes();
    let start = *i;
    let mut depth = 1usize;
    out.push_str("  ");
    *i += 2;
    while *i < bytes.len() && depth > 0 {
        if *i + 1 < bytes.len() && bytes[*i] == b'/' && bytes[*i + 1] == b'-' {
            depth = depth.saturating_add(1);
            out.push_str("  ");
            *i += 2;
        } else if *i + 1 < bytes.len() && bytes[*i] == b'-' && bytes[*i + 1] == b'/' {
            depth -= 1;
            out.push_str("  ");
            *i += 2;
        } else {
            let Some(ch) = source[*i..].chars().next() else {
                break;
            };
            push_masked_preserving_bytes(out, ch);
            *i += ch.len_utf8();
        }
    }
    if depth > 0 {
        out.truncate(start);
        out.push_str(&source[start..]);
        *i = bytes.len();
        return false;
    }
    true
}

fn scan_string_preserving_offsets(source: &str, out: &mut String, i: &mut usize) {
    let bytes = source.as_bytes();
    out.push('"');
    *i += 1;
    while *i < bytes.len() {
        let Some(ch) = source[*i..].chars().next() else {
            break;
        };
        if ch == '\\' && *i + 1 < bytes.len() {
            out.push(' ');
            *i += 1;
            if let Some(next_ch) = source[*i..].chars().next() {
                push_masked_preserving_bytes(out, next_ch);
                *i += next_ch.len_utf8();
            }
            continue;
        }
        if ch == '"' {
            out.push('"');
            *i += 1;
            return;
        }
        push_masked_preserving_bytes(out, ch);
        *i += ch.len_utf8();
    }
}

fn scan_raw_string_preserving_offsets(
    source: &str,
    hashes: usize,
    out: &mut String,
    i: &mut usize,
) {
    let bytes = source.as_bytes();
    let opener_len = 1usize.saturating_add(hashes).saturating_add(1);
    out.push_str(&source[*i..*i + opener_len]);
    *i += opener_len;
    while *i < bytes.len() {
        let Some(ch) = source[*i..].chars().next() else {
            break;
        };
        if ch == '"'
            && *i + 1 + hashes <= bytes.len()
            && bytes[*i + 1..*i + 1 + hashes].iter().all(|&b| b == b'#')
        {
            out.push_str(&source[*i..*i + 1 + hashes]);
            *i += 1 + hashes;
            return;
        }
        push_masked_preserving_bytes(out, ch);
        *i += ch.len_utf8();
    }
}

fn copy_guillemet_preserving_offsets<'a>(
    source: &'a str,
    out: &mut String,
    i: &mut usize,
) -> (bool, &'a str) {
    let bytes = source.as_bytes();
    out.push('«');
    *i += '«'.len_utf8();
    let inner_start = *i;
    while *i < bytes.len() {
        let Some(gc) = source[*i..].chars().next() else {
            break;
        };
        if gc == '»' {
            let inner = &source[inner_start..*i];
            out.push('»');
            *i += gc.len_utf8();
            return (!inner.is_empty(), inner);
        }
        out.push(gc);
        *i += gc.len_utf8();
        if gc == '\n' || gc == '«' {
            return (false, "");
        }
    }
    (false, "")
}

/// Mask Lean comments (`--` and nested `/- ... -/`), string literals (`"..."`,
/// `r"..."`, `r#"..."#`), and char literal interiors with ASCII spaces while keeping
/// exact 1:1 UTF-8 byte offsets and preserving `«guillemet»` identifiers.
pub(crate) fn mask_comments_and_strings_preserving_offsets(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = String::with_capacity(source.len());
    let mut i = 0usize;
    let mut tok = LexTokenState::default();
    let mut has_interpolated_string = false;

    while i < bytes.len() {
        if tok.mode == TokenMode::Number {
            let end = tok.number_end;
            out.push_str(&source[i..end]);
            i = end;
            tok.clear_all();
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'-' {
            if !scan_block_comment_preserving_offsets(source, &mut out, &mut i) {
                break;
            }
            tok.on_whitespace_or_comment();
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'-' && bytes[i + 1] == b'-' {
            while i < bytes.len() && bytes[i] != b'\n' {
                out.push(' ');
                i += 1;
            }
            tok.on_whitespace_or_comment();
            continue;
        }
        if tok.mode == TokenMode::None && bytes[i].is_ascii_digit() {
            let num_len = scan_lean_number_len(bytes, i);
            if num_len > 0 {
                tok.start_number(i + num_len);
                continue;
            }
        }
        if tok.can_start_raw_string() {
            if let Some(hashes) = match_raw_string_opener(&source[i..]) {
                scan_raw_string_preserving_offsets(source, hashes, &mut out, &mut i);
                tok.clear_all();
                continue;
            }
        }
        if tok.can_start_char_literal() && bytes[i] == b'\'' {
            if let Some(lit_len) = match_char_literal_len(&source[i..]) {
                let inner = &source[i + 1..i + lit_len - 1];
                if inner.contains('\n') {
                    // Preserve literal `\n` at its exact byte position and mask
                    // the enclosing `'` quotes to spaces so line-by-line scanners
                    // never see unmatched `'` while keeping exact 1:1 byte offsets.
                    out.push(' ');
                    for inner_ch in inner.chars() {
                        push_masked_preserving_bytes(&mut out, inner_ch);
                    }
                    out.push(' ');
                } else {
                    out.push('\'');
                    for _ in 0..lit_len.saturating_sub(2) {
                        out.push(' ');
                    }
                    out.push('\'');
                }
                i += lit_len;
                tok.clear_all();
                continue;
            }
        }
        let Some(ch) = source[i..].chars().next() else {
            break;
        };
        if ch == '"' {
            if tok.is_interp_prefix() {
                has_interpolated_string = true;
            }
            if !has_interpolated_string {
                scan_string_preserving_offsets(source, &mut out, &mut i);
            } else {
                out.push('"');
                i += 1;
            }
            tok.clear_all();
            continue;
        }
        if ch == '«' {
            let (closed, inner) = copy_guillemet_preserving_offsets(source, &mut out, &mut i);
            tok.finish_guillemet(closed, inner);
            continue;
        }
        out.push(ch);
        i += ch.len_utf8();
        tok.advance_char(ch);
    }
    out
}
/// Dedicated lexer-safe comment-only stripper for verified deliverables and
/// `SwarmProofs` archival.
///
/// Unlike [`strip_lean_comments`] (which masks string literals to spaces and
/// unwraps `«guillemets»` for static regex checks), this function strips ONLY
/// `-- ...` line comments and nested `/- ... -/` (including `/--` and `/-!`)
/// block comments while preserving normal strings (`"..."`), raw strings
/// (`r"..."`, `r#"..."#`), char literals (`'c'`), and `«guillemet»` identifiers
/// verbatim so the output compiles identically under `lake build` and
/// `SwarmProofs`.
pub fn strip_lean_comments_preserving_syntax(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = String::with_capacity(source.len());
    let mut i = 0usize;
    let mut block_depth = 0usize;
    let mut block_start_out_idx = 0usize;
    let mut block_start_src_idx = 0usize;
    let mut block_emitted_newline = false;
    let mut in_string = false;
    let mut raw_string_hashes: Option<usize> = None;
    let mut in_guillemet = false;
    let mut guillemet_start_src_idx = 0usize;
    let mut has_interpolated_string = false;
    let mut tok = LexTokenState::default();

    while i < bytes.len() {
        if block_depth > 0 {
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'-' {
                block_depth += 1;
                i += 2;
                continue;
            }
            if i + 1 < bytes.len() && bytes[i] == b'-' && bytes[i + 1] == b'/' {
                block_depth -= 1;
                i += 2;
                if block_depth == 0 {
                    if !block_emitted_newline {
                        let next_is_ws = source[i..]
                            .chars()
                            .next()
                            .is_some_and(|c| c == ' ' || c == '\t');
                        if !out.ends_with(|c: char| c.is_whitespace()) && !next_is_ws {
                            // Emit a single space so `foo/-c-/bar` never merges tokens.
                            out.push(' ');
                        } else if out.ends_with(' ') && bytes.get(i) == Some(&b' ') {
                            // Collapse `foo /- c -/ bar` -> `foo bar` cleanly.
                            i += 1;
                        }
                    }
                    tok.on_whitespace_or_comment();
                }
                continue;
            }
            let ch = source[i..].chars().next().unwrap_or('\0');
            if ch == '\n' {
                out.push('\n');
                block_emitted_newline = true;
            }
            i += ch.len_utf8();
            continue;
        }

        if let Some(hashes) = raw_string_hashes {
            let ch = source[i..].chars().next().unwrap_or('\0');
            if ch == '"'
                && i + 1 + hashes <= bytes.len()
                && bytes[i + 1..i + 1 + hashes].iter().all(|&b| b == b'#')
            {
                out.push('"');
                for _ in 0..hashes {
                    out.push('#');
                }
                i += 1 + hashes;
                raw_string_hashes = None;
                tok.clear_all();
                continue;
            }
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        if in_string {
            let ch = source[i..].chars().next().unwrap_or('\0');
            if ch == '\\' && i + 1 < bytes.len() {
                out.push(ch);
                i += ch.len_utf8();
                let next_ch = source[i..].chars().next().unwrap_or('\0');
                out.push(next_ch);
                i += next_ch.len_utf8();
                continue;
            }
            if ch == '"' {
                in_string = false;
                out.push('"');
                i += 1;
                tok.clear_all();
                continue;
            }
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        if in_guillemet {
            let ch = source[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            if ch == '»' {
                let inner = &source[guillemet_start_src_idx..i];
                i += ch.len_utf8();
                in_guillemet = false;
                tok.finish_guillemet(!inner.is_empty(), inner);
                continue;
            }
            i += ch.len_utf8();
            if ch == '\n' || ch == '«' {
                in_guillemet = false;
                tok.clear_all();
            }
            continue;
        }

        if tok.mode == TokenMode::Number {
            let end = tok.number_end;
            out.push_str(&source[i..end]);
            i = end;
            tok.clear_all();
            continue;
        }

        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'-' {
            block_depth = 1;
            block_start_out_idx = out.len();
            block_start_src_idx = i;
            block_emitted_newline = false;
            i += 2;
            tok.on_whitespace_or_comment();
            continue;
        }

        if i + 1 < bytes.len() && bytes[i] == b'-' && bytes[i + 1] == b'-' {
            let line_start = i;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            // Preserve the exact canonical Apache-2.0 SPDX license header on its
            // own line within the first 5 lines so Policy v4 proof-registry
            // auto-promotions succeed without admitting arbitrary comment text
            // or prompt injection (P1-04).
            let at_line_start = out.is_empty() || out.ends_with('\n');
            let lines_so_far = out.bytes().filter(|&b| b == b'\n').count();
            if at_line_start
                && lines_so_far < 5
                && source[line_start..i].trim() == "-- SPDX-License-Identifier: Apache-2.0"
            {
                out.push_str("-- SPDX-License-Identifier: Apache-2.0");
                tok.on_whitespace_or_comment();
                continue;
            }
            // Trim horizontal spaces directly before the stripped line comment
            // while preserving indentation on comment-only lines cleanly.
            while out.ends_with(' ') || out.ends_with('\t') {
                out.pop();
            }
            tok.on_whitespace_or_comment();
            continue;
        }

        if tok.mode == TokenMode::None && bytes[i].is_ascii_digit() {
            let num_len = scan_lean_number_len(bytes, i);
            if num_len > 0 {
                tok.start_number(i + num_len);
                continue;
            }
        }
        if tok.can_start_raw_string() {
            if let Some(hashes) = match_raw_string_opener(&source[i..]) {
                raw_string_hashes = Some(hashes);
                let opener_len = 1 + hashes + 1;
                out.push_str(&source[i..i + opener_len]);
                i += opener_len;
                tok.clear_all();
                continue;
            }
        }
        if tok.can_start_char_literal() && bytes[i] == b'\'' {
            if let Some(lit_len) = match_char_literal_len(&source[i..]) {
                out.push_str(&source[i..i + lit_len]);
                i += lit_len;
                tok.clear_all();
                continue;
            }
        }

        let ch = source[i..].chars().next().unwrap_or('\0');
        if ch == '"' {
            if tok.is_interp_prefix() {
                has_interpolated_string = true;
            }
            if !has_interpolated_string {
                in_string = true;
            }
            out.push('"');
            i += 1;
            tok.clear_all();
            continue;
        }
        if ch == '«' {
            in_guillemet = true;
            out.push('«');
            i += ch.len_utf8();
            guillemet_start_src_idx = i;
            tok.clear_all();
            continue;
        }

        out.push(ch);
        i += ch.len_utf8();
        tok.advance_char(ch);
    }

    if block_depth > 0 {
        out.truncate(block_start_out_idx);
        out.push_str(&source[block_start_src_idx..]);
    }
    out
}

/// Sanitize a Lean statement for zero-prose cold RFQs and `sys:matchmaker`
/// pings (Accord v2):
/// - Strips ALL comments and masks ALL string/char literals via
///   [`scan_lean_comments`] (rejects unclosed comments/strings, interpolated
///   strings, and malformed guillemets fail-closed).
/// - Rejects any identifier token longer than [`MAX_COLD_RFQ_IDENT_CHARS`] (64)
///   characters to block prompt-injection smuggling via identifier names.
/// - Enforces non-empty output and byte cap [`MAX_COLD_RFQ_STATEMENT_BYTES`]
///   (4096 bytes).
pub fn sanitize_cold_rfq_statement(source: &str) -> Result<String, String> {
    let scan = scan_lean_comments(source);
    if scan.block_depth > 0 {
        return Err("unclosed block comment in RFQ statement".to_string());
    }
    if scan.in_string || scan.in_raw_string {
        return Err("unclosed string literal in RFQ statement".to_string());
    }
    if scan.has_interpolated_string {
        return Err("interpolated strings are disallowed in cold RFQ statements".to_string());
    }
    if scan.malformed_guillemet {
        return Err("malformed guillemet identifier in RFQ statement".to_string());
    }

    // Remove empty/whitespace-only lines and collapse masked string interiors
    // (`"   "` -> `""`) so cold RFQs carry strictly executable Lean signatures.
    let mut cleaned_lines: Vec<String> = Vec::new();
    for line in scan.cleaned.lines() {
        let trimmed = line.trim_end();
        if !trimmed.trim().is_empty() {
            cleaned_lines.push(trimmed.to_string());
        }
    }
    let normalized = cleaned_lines.join("\n");
    if normalized.is_empty() {
        return Err("cold RFQ statement is empty after comment stripping".to_string());
    }
    if normalized.len() > MAX_COLD_RFQ_STATEMENT_BYTES {
        return Err(format!(
            "cold RFQ statement exceeds {} byte cap ({} bytes)",
            MAX_COLD_RFQ_STATEMENT_BYTES,
            normalized.len()
        ));
    }

    // Enforce <= 64-char cap on every identifier token segment.
    let mut run_chars = 0usize;
    for ch in normalized.chars() {
        if is_ident_continue_char(ch) {
            run_chars += 1;
            if run_chars > MAX_COLD_RFQ_IDENT_CHARS {
                return Err(format!(
                    "identifier token exceeds {} char cap in cold RFQ statement",
                    MAX_COLD_RFQ_IDENT_CHARS
                ));
            }
        } else {
            run_chars = 0;
        }
    }

    Ok(normalized)
}
/// Scan a single line while in the Lean file header to determine whether it
/// contains ONLY whitespace / comments (`-- ...` and/or nested `/- ... -/`).
/// Updates `block_depth` across multi-line block comments.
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

/// Parse the module-list suffix of a header `import`, `public import`, or
/// `private import` line (Lean 4 classic & Lean 4.36 module syntax).
/// Intentionally rejects `meta import` / `public meta import`.
fn parse_header_import_rest(trimmed: &str) -> Option<&str> {
    let after_vis = if let Some(rest) = trimmed.strip_prefix("public") {
        if !rest.starts_with(char::is_whitespace) {
            return None;
        }
        rest.trim_start()
    } else if let Some(rest) = trimmed.strip_prefix("private") {
        if !rest.starts_with(char::is_whitespace) {
            return None;
        }
        rest.trim_start()
    } else {
        trimmed
    };
    let rest = after_vis.strip_prefix("import")?;
    if rest.starts_with(char::is_whitespace) {
        Some(rest)
    } else {
        None
    }
}

/// Split a source into `(import module names, body with header `module` and
/// `import` lines removed)`.
///
/// Only header-position lines (preceded solely by blank lines, `--` comments,
/// `/- ... -/` block comments, an optional leading `module` declaration, and
/// earlier header imports) are recognized:
/// - A standalone leading `module` line (Lean 4.36 module system, before any
///   `import`) is stripped so composed `TargetStatement`/`Check` files emit
///   standard `import <Mod>` without module-visibility mismatches.
/// - `import <Mod>+`, `public import <Mod>+`, and `private import <Mod>+`
///   extract all whitespace-separated module names for allowlist validation.
/// - Any `import` line after non-header code, any `meta import` / `import all`,
///   or any `import` line containing comment markers (`/-`, `--`), quotes,
///   guillemets (`«`, `»`), semicolons, or non-identifier tokens is left in
///   `body` so the non-header `import` check rejects it.
pub(crate) fn extract_imports(source: &str) -> (Vec<String>, String) {
    let mut imports = Vec::new();
    let mut body_lines = Vec::new();
    let mut in_header = true;
    let mut seen_module_decl = false;
    let mut seen_import = false;
    let mut block_depth = 0usize;

    for line in source.lines() {
        if in_header {
            let started_in_block_comment = block_depth > 0;
            if consume_header_comment_line(line, &mut block_depth) {
                body_lines.push(line);
                continue;
            }
            if !started_in_block_comment {
                let trimmed = line.trim_start();
                if !seen_module_decl && !seen_import && trimmed.trim_end() == "module" {
                    seen_module_decl = true;
                    continue;
                }
                if let Some(rest) = parse_header_import_rest(trimmed) {
                    if !rest.contains("/-")
                        && !rest.contains("-/")
                        && !rest.contains("--")
                        && !rest.contains('"')
                        && !rest.contains('«')
                        && !rest.contains('»')
                        && !rest.contains(';')
                    {
                        let modules: Vec<&str> = rest.split_whitespace().collect();
                        if !modules.is_empty()
                            && modules.first() != Some(&"all")
                            && modules.iter().all(|m| is_valid_lean_namespace_ident(m))
                        {
                            seen_import = true;
                            for module in modules {
                                imports.push(module.to_string());
                            }
                            continue;
                        }
                    }
                }
            }
            in_header = false;
        }
        body_lines.push(line);
    }
    (imports, body_lines.join("\n"))
}

/// Standard Lean 4 & Mathlib ecosystem module roots available whenever `"Mathlib"`
/// is in the policy import allowlist (`policy >= 2`). `Lean`, `System`, `IO`, and
/// `Lake` are intentionally excluded so user code can never import `Lean.Elab`,
/// `Lean.Environment`, or host I/O modules.
const MATHLIB_ECOSYSTEM_IMPORT_ROOTS: &[&str] = &[
    "Mathlib",
    "Std",
    "Init",
    "Batteries",
    "Aesop",
    "Qq",
    "ProofWidgets",
];

/// Module subtrees that are unconditionally blocked from being imported even
/// when a broader parent root (`Init`, `Std`) is in the ecosystem allowlist
/// (`SW-2`).
pub(crate) const ALWAYS_FORBIDDEN_IMPORT_ROOTS: &[&str] = &[
    "Lean",
    "Lake",
    "System",
    "IO",
    "Init.System",
    "Std.Internal.UV",
    "Std.Net",
    "Std.Http",
    "_root_",
];

pub(crate) fn is_always_forbidden_import(module: &str) -> bool {
    ALWAYS_FORBIDDEN_IMPORT_ROOTS
        .iter()
        .any(|root| module_matches_root(module, root))
}

pub(crate) fn module_matches_root_bytes(module: &[u8], root: &[u8]) -> bool {
    module == root
        || module
            .strip_prefix(root)
            .is_some_and(|rest| rest.first() == Some(&b'.'))
}

pub(crate) fn module_matches_root(module: &str, root: &str) -> bool {
    module_matches_root_bytes(module.as_bytes(), root.as_bytes())
}

/// A module is allowed if it equals an allow-list entry or is a submodule of one
/// (`Mathlib` allows `Mathlib` and `Mathlib.Data.Nat.Prime`, plus standard
/// Mathlib ecosystem roots `Std`, `Init`, `Batteries`, `Aesop`, `Qq`,
/// `ProofWidgets`; never `Mathlibbad`, `Lean.*`, `Init.System.*`, or
/// `Std.Internal.UV.*`).
pub(crate) fn import_allowed(module: &str, allowlist: &[String]) -> bool {
    if is_always_forbidden_import(module) {
        return false;
    }
    if allowlist
        .iter()
        .any(|allowed| module_matches_root(module, allowed))
    {
        return true;
    }
    if allowlist.iter().any(|allowed| allowed == "Mathlib") {
        return MATHLIB_ECOSYSTEM_IMPORT_ROOTS
            .iter()
            .any(|root| module_matches_root(module, root));
    }
    false
}

/// The first `import` module in `source` that is NOT within `allowlist`, or
/// `None` if every import is allowed. Lets callers (e.g. campaign creation)
/// fail fast on a bad mathlib import before a proof is ever submitted — the same
/// rule the runner enforces at attest time.
pub fn first_disallowed_import(source: &str, allowlist: &[String]) -> Option<String> {
    let (imports, body) = extract_imports(source);
    if let Some(disallowed) = imports
        .into_iter()
        .find(|module| !import_allowed(module, allowlist))
    {
        return Some(disallowed);
    }
    if forbidden_token(&body, &["import"]).is_some() {
        return Some("import".to_string());
    }
    None
}
pub(crate) fn is_lean_ident_continue(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '\'' | '!' | '?')
}

fn is_valid_lean_ident_segment(seg: &str) -> bool {
    if seg.is_empty() || matches!(seg, "in" | "renaming" | "hiding" | "scoped") {
        return false;
    }
    let mut chars = seg.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_alphabetic() && first != '_' {
        return false;
    }
    chars.all(is_lean_ident_continue)
}

fn is_valid_lean_namespace_ident(s: &str) -> bool {
    if s.is_empty() || matches!(s, "in" | "renaming" | "hiding" | "scoped") {
        return false;
    }
    s.split('.').all(is_valid_lean_ident_segment)
}

/// Unsound / compiler-trust / FFI / meta identifiers that must NEVER be
/// exempted by a leading `.` (e.g., `_root_.sorryAx`, `.sorryAx`,
/// `Foo.unsafeBaseIO`, `Lean.macro`), unlike benign field/submodule names such
/// as `List.init`, `LSeries.notation`, or `Foo.opaque`.
const DOT_PREFIX_FORBIDDEN_TOKENS: &[&str] = &[
    "sorry",
    "sorryAx",
    "admit",
    "native_decide",
    "ofReduceBool",
    "ofReduceNat",
    "reduceNat",
    "reduceBool",
    "Lean.ofReduceNat",
    "Lean.reduceNat",
    "Lean.reduceBool",
    "trustCompiler",
    "skipKernelTC",
    "proofAsSorry",
    "byAsSorry",
    "terminalTacticsAsSorry",
    "quotPrecheck",
    "unsafeBaseIO",
    "unsafeIO",
    "unsafeEIO",
    "extern",
    "implemented_by",
    "csimp",
    "IO",
    "macro",
    "builtin_macro",
    "simproc",
    "dsimproc",
    "export",
    "elab",
    "attribute",
    "env_linter",
    "seval",
    "builtin_seval",
    "cbv_eval",
    "builtin_app_unexpander",
    "cmd_parser",
    "term_parser",
    "tactic_parser",
    "command_elab",
    "builtin_command_elab",
    "term_elab",
    "builtin_term_elab",
    "tactic",
    "tactic_alt",
    "builtin_tactic",
    "builtin_initialize",
    "builtin_init",
    "builtin_simproc",
    "builtin_dsimproc",
    "cbv_simproc",
    "delab",
    "app_delab",
    "builtin_delab",
    "app_unexpander",
    "unexpander",
    "deriving_handler",
    "builtin_deriving_handler",
    "setEnv",
    "modifyEnv",
    "addDecl",
    "addAndCompile",
    "mkEmptyEnvironment",
    "writeModule",
    "importModules",
    "registerEnvExtension",
    "registerSimplePersistentEnvExtension",
    "BaseIO",
    "EIO",
    "mkStr",
    "mkStr1",
    "mkStr2",
    "mkStr3",
    "mkStr4",
    "mkStr5",
    "mkStr6",
    "mkStr7",
    "mkStr8",
];

fn is_safe_directive_ident(ident: &str, two_stage: bool, allow_swarm_proofs_open: bool) -> bool {
    if !is_valid_lean_namespace_ident(ident) {
        return false;
    }
    let proof_forbidden = if two_stage {
        PROOF_FORBIDDEN_TWO_STAGE
    } else {
        PROOF_FORBIDDEN
    };
    if STATEMENT_FORBIDDEN.contains(&ident) || proof_forbidden.contains(&ident) {
        return false;
    }
    let mut segments = ident.split('.').peekable();
    let Some(root) = segments.next() else {
        return false;
    };
    // Read-only `open SwarmProofs.<SubModule>` (e.g. `open SwarmProofs.Chains.BSD.Defs.V1`
    // or `open SwarmProofs.Generated.ArtifactH...`) is permitted in composable statements/proofs,
    // while bare `open SwarmProofs`, `namespace SwarmProofs`, `attribute [...] SwarmProofs.*`,
    // and declarations inside `SwarmProofs.*` remain strictly forbidden (P2-02).
    let allowed_swarm_proofs_root =
        allow_swarm_proofs_open && root == "SwarmProofs" && segments.peek().is_some();
    if (!allowed_swarm_proofs_root && RESERVED_ROOTS.contains(&root))
        || STATEMENT_FORBIDDEN.contains(&root)
        || proof_forbidden.contains(&root)
    {
        return false;
    }
    !segments.any(|seg| {
        RESERVED_ROOTS.contains(&seg)
            || DOT_PREFIX_FORBIDDEN_TOKENS.contains(&seg)
            || (STATEMENT_FORBIDDEN.contains(&seg)
                && !TWO_STAGE_COMMAND_ONLY_FORBIDDEN.contains(&seg))
    })
}

/// Validate an identifier appearing inside a selective open `open Ns (a b)` or
/// `open Ns hiding a b`. Rejects reserved roots and all unsound/meta/host
/// tokens while permitting benign Lean member names (e.g. `Nat.Prime`,
/// `Finset.sum`, `init`) in Two-Stage mode.
fn is_safe_open_member_ident(ident: &str, two_stage: bool) -> bool {
    if !is_valid_lean_namespace_ident(ident) {
        return false;
    }
    if STATEMENT_FORBIDDEN.contains(&ident) || DOT_PREFIX_FORBIDDEN_TOKENS.contains(&ident) {
        return false;
    }
    if two_stage {
        if PROOF_FORBIDDEN_TWO_STAGE.contains(&ident)
            && !TWO_STAGE_COMMAND_ONLY_FORBIDDEN.contains(&ident)
        {
            return false;
        }
    } else if PROOF_FORBIDDEN.contains(&ident) {
        return false;
    }
    !ident.split('.').any(|seg| {
        RESERVED_ROOTS.contains(&seg)
            || STATEMENT_FORBIDDEN.contains(&seg)
            || DOT_PREFIX_FORBIDDEN_TOKENS.contains(&seg)
            || (two_stage
                && PROOF_FORBIDDEN_TWO_STAGE.contains(&seg)
                && !TWO_STAGE_COMMAND_ONLY_FORBIDDEN.contains(&seg))
            || (!two_stage && PROOF_FORBIDDEN.contains(&seg))
    })
}

/// Parse an allowed `open [scoped] ...` clause starting at byte 0 of `slice`
/// (a single uncommented line or line suffix).
///
/// Supported forms:
/// - Whole-line namespace opens: `open Nat`, `open scoped BigOperators`
/// - Selective opens: `open Nat (Prime gcd)`, `open scoped BigOperators (Finset.sum)`
/// - Hiding opens: `open Foo hiding bar`, `open scoped Foo hiding bar baz`
/// - Local `open ... in` declarations/expressions (when `allow_inline_in == true`):
///   `open Classical in`, `open Classical in theorem proof ...`,
///   `open Nat (Prime) in ...`
///
/// Returns `Some((bytes_consumed, ended_with_in))` on match. When `ended_with_in`
/// is `true`, ONLY the `open ... in` header is consumed so the trailing
/// declaration/expression remains intact for full forbidden-token scanning.
fn parse_open_clause(slice: &str, allow_inline_in: bool) -> Option<(usize, bool)> {
    let bytes = slice.as_bytes();
    if !slice.starts_with("open") {
        return None;
    }
    let mut i = "open".len();
    let ws_after_open = slice[i..].chars().next()?;
    if !ws_after_open.is_whitespace() {
        return None;
    }
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }

    // Optional `scoped` modifier.
    if slice[i..].starts_with("scoped") {
        let after_scoped = i + "scoped".len();
        if slice[after_scoped..]
            .chars()
            .next()
            .is_some_and(char::is_whitespace)
        {
            i = after_scoped;
            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                i += 1;
            }
        }
    }

    let mut ns_count = 0usize;
    let mut prev_was_ns = false;
    let mut in_hiding = false;
    let mut hiding_count = 0usize;

    while i < bytes.len() {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'(' {
            if !prev_was_ns || in_hiding {
                return None;
            }
            i += 1;
            let mut member_count = 0usize;
            loop {
                while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                    i += 1;
                }
                if i >= bytes.len() {
                    return None; // unclosed `(`
                }
                if bytes[i] == b')' {
                    i += 1;
                    break;
                }
                if bytes[i] == b'(' {
                    return None; // nested `(` disallowed
                }
                let start = i;
                while i < bytes.len() && !matches!(bytes[i], b' ' | b'\t' | b'(' | b')') {
                    i += 1;
                }
                let member = &slice[start..i];
                if !is_safe_open_member_ident(member, allow_inline_in) {
                    return None;
                }
                member_count += 1;
            }
            if member_count == 0 {
                return None;
            }
            prev_was_ns = false;
            continue;
        }

        if bytes[i] == b')' {
            return None;
        }

        let start = i;
        while i < bytes.len() && !matches!(bytes[i], b' ' | b'\t' | b'(' | b')') {
            i += 1;
        }
        let tok = &slice[start..i];
        if tok == "in" {
            if !allow_inline_in || ns_count == 0 || (in_hiding && hiding_count == 0) {
                return None;
            }
            if i < bytes.len() && !matches!(bytes[i], b' ' | b'\t') {
                return None;
            }
            return Some((i, true));
        }
        if tok == "hiding" {
            if in_hiding || ns_count == 0 {
                return None;
            }
            in_hiding = true;
            prev_was_ns = false;
            continue;
        }
        if in_hiding {
            if !is_safe_open_member_ident(tok, allow_inline_in) {
                return None;
            }
            hiding_count += 1;
            prev_was_ns = false;
        } else {
            if !is_safe_directive_ident(tok, allow_inline_in, true) {
                return None;
            }
            ns_count += 1;
            prev_was_ns = true;
        }
    }

    if ns_count == 0 || (in_hiding && hiding_count == 0) {
        return None;
    }
    Some((slice.len(), false))
}

pub(crate) fn is_allowed_open_directive_line_mode(
    uncommented_line: &str,
    allow_trailing_in: bool,
) -> bool {
    let trimmed = uncommented_line.trim();
    let Some((consumed, ended_with_in)) = parse_open_clause(trimmed, allow_trailing_in) else {
        return false;
    };
    if allow_trailing_in {
        ended_with_in || consumed == trimmed.len()
    } else {
        !ended_with_in && consumed == trimmed.len()
    }
}

pub(crate) fn is_allowed_open_directive_line(uncommented_line: &str) -> bool {
    is_allowed_open_directive_line_mode(uncommented_line, false)
}

/// Blank out allowed `open [scoped] <Namespace>+ [(<Ident>+)] [hiding <Ident>+]`
/// directives (and when `allow_trailing_in` is set for Two-Stage mode, strip
/// ONLY the `open ... in` header of local `open ... in <decl/expr>` clauses so
/// the following declaration/expression is still scanned for forbidden tokens).
/// Preserves newlines so 1-indexed line numbers remain exact while leaving
/// `open Foo renaming ...` or bare `scoped` (`scoped instance`) intact.
fn strip_allowed_open_directives(cleaned_source: &str, allow_trailing_in: bool) -> String {
    let mut out = String::with_capacity(cleaned_source.len());
    for (idx, line) in cleaned_source.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        if !allow_trailing_in {
            if !is_allowed_open_directive_line_mode(line, false) {
                out.push_str(line);
            }
            continue;
        }
        let mut buf = line.as_bytes().to_vec();
        let mut search_from = 0usize;
        while let Some(rel) = line[search_from..].find("open") {
            let pos = search_from + rel;
            let prev_char = line[..pos].chars().next_back();
            let at_line_start = line[..pos].trim().is_empty();
            let valid_prefix = at_line_start
                || prev_char.is_some_and(|c| {
                    c.is_whitespace() || matches!(c, '(' | '[' | '{' | ',' | ';' | '=' | '>' | ':')
                });
            if valid_prefix {
                if let Some((matched_len, ended_with_in)) = parse_open_clause(&line[pos..], true) {
                    if ended_with_in || (at_line_start && pos + matched_len == line.len()) {
                        for b in &mut buf[pos..pos + matched_len] {
                            *b = b' ';
                        }
                        search_from = pos + matched_len;
                        continue;
                    }
                }
            }
            search_from = pos + "open".len();
        }
        out.push_str(std::str::from_utf8(&buf).unwrap_or(line));
    }
    out
}

/// Allow benign `[simp]`, `[instance]`, `[-instance]`, `[ext]`, `[aesop]`, etc.
/// `attribute [...]` / `local attribute [...]` lines in Two-Stage mode while
/// rejecting any unsound/FFI/elaborator attributes (`extern`, `implemented_by`,
/// `csimp`, `init`, `elab`, `macro`, etc.).
fn is_allowed_two_stage_attribute_line(uncommented_line: &str) -> bool {
    const SAFE_ATTR_NAMES: &[&str] = &[
        "simp",
        "instance",
        "ext",
        "norm_cast",
        "push_cast",
        "aesop",
        "measurability",
        "continuity",
        "fun_prop",
        "positivity",
        "reducible",
        "semireducible",
        "irreducible",
        "inline",
        "macro_inline",
    ];
    let trimmed = uncommented_line.trim();
    let after_mod = if let Some(rest) = trimmed.strip_prefix("local") {
        if !rest.starts_with(char::is_whitespace) {
            return false;
        }
        rest.trim_start()
    } else {
        trimmed
    };
    let Some(after_attr) = after_mod.strip_prefix("attribute") else {
        return false;
    };
    if !after_attr.starts_with(char::is_whitespace) && !after_attr.starts_with('[') {
        return false;
    }
    let after_attr = after_attr.trim_start();
    let Some(inside_open) = after_attr.strip_prefix('[') else {
        return false;
    };
    let Some((bracket_body, target_rest)) = inside_open.split_once(']') else {
        return false;
    };
    if target_rest.trim().is_empty() {
        return false;
    }
    for entry in bracket_body.split(',') {
        let mut parts = entry.split_whitespace();
        let Some(raw_name) = parts.next() else {
            return false;
        };
        let name = raw_name.strip_prefix('-').unwrap_or(raw_name);
        if !SAFE_ATTR_NAMES.contains(&name) {
            return false;
        }
        if !parts
            .all(|p| p.chars().all(|c| c.is_ascii_digit()) || matches!(p, "low" | "mid" | "high"))
        {
            return false;
        }
    }
    let mut tokens: Vec<&str> = target_rest.split_whitespace().collect();
    if tokens.last() == Some(&"in") {
        tokens.pop();
    }
    !tokens.is_empty()
        && tokens
            .into_iter()
            .all(|id| is_safe_directive_ident(id, true, false))
}

fn strip_allowed_attribute_directives(cleaned_source: &str) -> String {
    let mut out = String::with_capacity(cleaned_source.len());
    for (idx, line) in cleaned_source.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        if !is_allowed_two_stage_attribute_line(line) {
            out.push_str(line);
        }
    }
    out
}

/// Returns `true` when byte offset `abs` in `cleaned` lies inside an unclosed
/// Lean attribute block `@[...]` (e.g., `@[init foo]`, `@[simp, init]`).
fn is_inside_attr_brackets_bytes(bytes: &[u8]) -> bool {
    let mut i = 0usize;
    let mut depth = 0usize;
    while i < bytes.len() {
        if depth == 0 {
            if bytes[i] == b'@' && bytes.get(i.saturating_add(1)) == Some(&b'[') {
                depth = 1;
                i = i.saturating_add(2);
                continue;
            }
        } else if bytes[i] == b'[' {
            depth = depth.saturating_add(1);
        } else if bytes[i] == b']' {
            depth = depth.saturating_sub(1);
        }
        i = i.saturating_add(1);
    }
    depth > 0
}

fn is_inside_attr_brackets(text_before: &str) -> bool {
    is_inside_attr_brackets_bytes(text_before.as_bytes())
}

/// Strip a balanced leading `@[...]` attribute group from `s`. Returns
/// `Some(rest)` if balanced, or `None` if unclosed (meaning the token is inside
/// `@[...]`).
fn strip_leading_attr_group(s: &str) -> Option<&str> {
    let rest = s.strip_prefix("@[")?;
    let bytes = rest.as_bytes();
    let mut depth = 1usize;
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'[' {
            depth += 1;
        } else if b == b']' {
            depth -= 1;
            if depth == 0 {
                return Some(rest[idx + 1..].trim_start());
            }
        }
    }
    None
}

enum AttrStrip<'a> {
    NotAttribute,
    Unclosed,
    Stripped(&'a str),
}

/// Strip a balanced leading `attribute [...]` command modifier from `s`.
fn strip_leading_attribute_brackets(s: &str) -> AttrStrip<'_> {
    let Some(after_kw) = s.strip_prefix("attribute") else {
        return AttrStrip::NotAttribute;
    };
    if !after_kw.starts_with(char::is_whitespace) && !after_kw.starts_with('[') {
        return AttrStrip::NotAttribute;
    }
    let trimmed = after_kw.trim_start();
    let Some(rest) = trimmed.strip_prefix('[') else {
        return AttrStrip::NotAttribute;
    };
    let bytes = rest.as_bytes();
    let mut depth = 1usize;
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'[' {
            depth += 1;
        } else if b == b']' {
            depth -= 1;
            if depth == 0 {
                return AttrStrip::Stripped(rest[idx + 1..].trim_start());
            }
        }
    }
    AttrStrip::Unclosed
}

/// If `s` begins with a Lean `#<ident>` command (such as `#guard_msgs`, `#guard`,
/// `#check`, `#eval`, `#print`, `#synth`, `#reduce`, or `#guard_msgs(...)`),
/// return the byte offset immediately after `#<ident>`.
fn starts_with_hash_command(s: &str) -> Option<usize> {
    let rest = s.strip_prefix('#')?;
    let first = rest.chars().next()?;
    if !first.is_alphabetic() && first != '_' {
        return None;
    }
    let ident_len = rest
        .char_indices()
        .find(|&(_, c)| !is_lean_ident_continue(c))
        .map_or(rest.len(), |(idx, _)| idx);
    let after_ident = &rest[ident_len..];
    if after_ident.is_empty()
        || after_ident.starts_with(char::is_whitespace)
        || after_ident.starts_with('(')
        || after_ident.starts_with('[')
        || after_ident.starts_with('{')
    {
        Some(1 + ident_len)
    } else {
        None
    }
}

/// If `s` begins with a Lean command that can introduce a scoped command via
/// `<cmd> ... in <next_cmd>`, return the byte offset right after the command
/// keyword.
fn starts_with_in_prefix_cmd(s: &str) -> Option<usize> {
    const IN_PREFIX_CMDS: &[&str] = &[
        "set_option",
        "include",
        "omit",
        "variable",
        "universe",
        "section",
        "namespace",
        "open",
        "attribute",
    ];
    for cmd in IN_PREFIX_CMDS {
        if let Some(after) = s.strip_prefix(cmd) {
            if after.starts_with(char::is_whitespace)
                || (*cmd == "attribute" && after.starts_with('['))
            {
                return Some(cmd.len());
            }
        }
    }
    starts_with_hash_command(s)
}

/// Scan `s` starting at `scan_from` for the first standalone `in` token at
/// delimiter depth 0 (outside `(...)`, `[...]`, `{...}`), returning the
/// trimmed slice immediately following `in`.
fn strip_through_first_top_level_in(s: &str, scan_from: usize) -> Option<&str> {
    let mut depth = 0usize;
    for (rel_idx, ch) in s[scan_from..].char_indices() {
        let abs = scan_from + rel_idx;
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            'i' if depth == 0 && s[abs..].starts_with("in") => {
                let before_ok = s[..abs]
                    .chars()
                    .next_back()
                    .is_some_and(|c| !is_lean_ident_continue(c) && c != '.');
                let after_ok = s[abs + 2..]
                    .chars()
                    .next()
                    .is_none_or(|c| !is_lean_ident_continue(c) && c != '.');
                if before_ok && after_ok {
                    return Some(s[abs + 2..].trim_start());
                }
            }
            _ => {}
        }
    }
    None
}

/// Returns `true` ONLY when `seg` ends with a standalone `in` token that closes
/// an actually unclosed top-level `let <lhs> := <rhs>` binding (at delimiter
/// depth 0, with a top-level `:=` after `let`, and with no intervening
/// top-level command introducer such as `set_option`, `open`, `variable`, or
/// `#check`).
///
/// Prevents bypasses like:
/// `def x := (let y := 0 in y) set_option pp.all true in notation "foo" => 1`
/// or `def x := let y := 0 in y open Nat in notation "foo" => 1` (`F2-3`).
fn ends_with_unclosed_top_level_let_in(seg: &str) -> bool {
    let Some(before_in) = seg.strip_suffix("in") else {
        return false;
    };
    if before_in.is_empty()
        || before_in
            .chars()
            .next_back()
            .is_some_and(|c| is_lean_ident_continue(c) || c == '.')
    {
        return false;
    }

    const COMMAND_RESET_KEYWORDS: &[&str] = &[
        "set_option",
        "include",
        "omit",
        "variable",
        "universe",
        "section",
        "namespace",
        "open",
        "attribute",
        "def",
        "theorem",
        "lemma",
        "abbrev",
        "instance",
        "structure",
        "class",
        "inductive",
        "example",
        "axiom",
        "mutual",
        "end",
    ];

    let bytes = before_in.as_bytes();
    let mut depth = 0usize;
    let mut let_stack: Vec<bool> = Vec::new();
    let mut i = 0usize;
    let mut prev_was_dot = false;

    while i < bytes.len() {
        let ch = before_in[i..].chars().next().unwrap_or('\0');
        match ch {
            '(' | '[' | '{' | '⟨' => {
                depth = depth.saturating_add(1);
                i += ch.len_utf8();
                prev_was_dot = false;
            }
            ')' | ']' | '}' | '⟩' => {
                depth = depth.saturating_sub(1);
                i += ch.len_utf8();
                prev_was_dot = false;
            }
            ':' if depth == 0 && bytes.get(i + 1) == Some(&b'=') => {
                if let Some(top) = let_stack.last_mut() {
                    *top = true;
                }
                i += 2;
                prev_was_dot = false;
            }
            '#' if depth == 0 => {
                if let Some(cmd_len) = starts_with_hash_command(&before_in[i..]) {
                    let_stack.clear();
                    i += cmd_len;
                } else {
                    i += 1;
                }
                prev_was_dot = false;
            }
            c if is_lean_ident_continue(c) => {
                let start = i;
                while i < bytes.len() {
                    let nc = before_in[i..].chars().next().unwrap_or('\0');
                    if !is_lean_ident_continue(nc) {
                        break;
                    }
                    i += nc.len_utf8();
                }
                if depth == 0 && !prev_was_dot {
                    let word = &before_in[start..i];
                    if word == "let" {
                        let_stack.push(false);
                    } else if word == "in" {
                        let_stack.pop();
                    } else if COMMAND_RESET_KEYWORDS.contains(&word) {
                        let_stack.clear();
                    }
                }
                prev_was_dot = false;
            }
            '.' => {
                i += 1;
                prev_was_dot = true;
            }
            _ => {
                i += ch.len_utf8();
                prev_was_dot = false;
            }
        }
    }

    depth == 0 && let_stack.last().copied() == Some(true)
}

/// Returns `true` ONLY when `seg` (the non-empty same-line prefix remaining
/// after stripping command modifiers, `@[...]`, `attribute [...]`, and
/// `<in_prefix_cmd> ... in`) provably places the immediately following token in
/// a Lean expression or binder position where a top-level command CANNOT begin.
///
/// Defaults fail-closed (`false`, meaning command position / rejected) for any
/// arbitrary same-line prefix such as `def x := 1 notation ...`,
/// `section notation ...`, `mutual prefix ...`, or `custom_cmd in notation ...`.
fn is_provably_expression_position(seg: &str) -> bool {
    let mut paren_depth = 0usize;
    let mut brace_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut angle_depth = 0usize;
    for ch in seg.chars() {
        match ch {
            '(' => paren_depth = paren_depth.saturating_add(1),
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '{' => brace_depth = brace_depth.saturating_add(1),
            '}' => brace_depth = brace_depth.saturating_sub(1),
            '[' => bracket_depth = bracket_depth.saturating_add(1),
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            '⟨' => angle_depth = angle_depth.saturating_add(1),
            '⟩' => angle_depth = angle_depth.saturating_sub(1),
            _ => {}
        }
    }
    if paren_depth > 0 || brace_depth > 0 || bracket_depth > 0 || angle_depth > 0 {
        return true;
    }

    let trailing_prefix_bang = seg.ends_with('!')
        && seg[..seg.len().saturating_sub(1)]
            .chars()
            .next_back()
            .is_none_or(|c| {
                c.is_whitespace()
                    || matches!(
                        c,
                        '=' | '+'
                            | '-'
                            | '*'
                            | '/'
                            | '<'
                            | '>'
                            | ','
                            | ':'
                            | '|'
                            | '&'
                            | '('
                            | '['
                            | '{'
                            | '⟨'
                    )
            });

    if trailing_prefix_bang
        || seg.ends_with(":=")
        || seg.ends_with("=>")
        || seg.ends_with("<|")
        || seg.ends_with("|>")
        || seg.ends_with("++")
        || seg.ends_with("::")
        || seg.ends_with("&&")
        || seg.ends_with("||")
        || seg.chars().next_back().is_some_and(|c| {
            matches!(
                c,
                '=' | '+'
                    | '-'
                    | '*'
                    | '/'
                    | '%'
                    | '^'
                    | '<'
                    | '>'
                    | ','
                    | ':'
                    | '.'
                    | '|'
                    | '~'
                    | '@'
                    | '$'
                    | '↦'
                    | '→'
                    | '←'
                    | '↔'
                    | '∧'
                    | '∨'
                    | '¬'
                    | '≠'
                    | '≤'
                    | '≥'
                    | '∘'
                    | '×'
                    | '·'
            )
        })
    {
        return true;
    }

    let last_word = seg
        .rsplit(|c: char| !is_lean_ident_continue(c) && c != 'λ' && c != '∀' && c != '∃')
        .next()
        .unwrap_or("");
    const EXPR_INTRO_KEYWORDS: &[&str] = &[
        "let", "fun", "λ", "have", "suffices", "obtain", "rcases", "rintro", "intro", "intros",
        "exact", "apply", "refine", "return", "if", "then", "else", "match", "with", "for",
        "while", "do", "by", "show", "from", "use", "exists", "∃", "∀", "forall", "where",
    ];
    if EXPR_INTRO_KEYWORDS.contains(&last_word) {
        return true;
    }

    if last_word == "in" && ends_with_unclosed_top_level_let_in(seg) {
        return true;
    }

    let first_word = seg
        .split(|c: char| !is_lean_ident_continue(c))
        .next()
        .unwrap_or("");
    matches!(first_word, "let" | "have" | "suffices" | "obtain") && seg.ends_with(')')
}

/// Returns `true` when a token at byte offset `abs` in `cleaned` is in Lean
/// command position (start of line, after `;`, after visibility/scope/attr
/// command modifiers, after `<prefix_cmd|#cmd> ... in`, inside `@[...]`, OR
/// after any unrecognized non-modifier same-line prefix that is not provably an
/// expression or binder position — fail-closed).
pub(crate) fn is_in_two_stage_command_position(cleaned: &str, abs: usize) -> bool {
    if is_inside_attr_brackets(&cleaned[..abs]) {
        return true;
    }
    let line_start = cleaned[..abs].rfind('\n').map_or(0, |i| i + 1);
    let line_prefix = &cleaned[line_start..abs];
    let mut seg = line_prefix.rsplit(';').next().unwrap_or(line_prefix).trim();

    const CMD_MODIFIERS: &[&str] = &[
        "local",
        "scoped",
        "public",
        "private",
        "protected",
        "noncomputable",
        "partial",
        "unsafe",
        "meta",
        "nonrec",
        "builtin",
        "in",
    ];

    loop {
        if seg.is_empty() {
            return true;
        }
        if seg.starts_with("@[") {
            match strip_leading_attr_group(seg) {
                Some(next) => {
                    seg = next;
                    continue;
                }
                None => return true,
            }
        }
        let mut stripped_mod = false;
        for modifier in CMD_MODIFIERS {
            if let Some(after) = seg.strip_prefix(modifier) {
                if after.is_empty() || after.starts_with(char::is_whitespace) {
                    seg = after.trim_start();
                    stripped_mod = true;
                    break;
                }
            }
        }
        if stripped_mod {
            continue;
        }
        // Catch `<set_option|include|omit|variable|universe|section|namespace|open|attribute|#cmd> ... in <modifiers>* <cmd>`
        // including chained `in` prefixes and arbitrary modifiers after `in`.
        if let Some(cmd_end) = starts_with_in_prefix_cmd(seg) {
            if let Some(after_in) = strip_through_first_top_level_in(seg, cmd_end) {
                seg = after_in;
                continue;
            }
        }
        // Also handle `attribute [...] <cmd>` (or unclosed `attribute [...`) directly.
        match strip_leading_attribute_brackets(seg) {
            AttrStrip::Stripped(next) => {
                seg = next;
                continue;
            }
            AttrStrip::Unclosed => return true,
            AttrStrip::NotAttribute => {}
        }
        break;
    }
    !is_provably_expression_position(seg)
}

/// Detect any disallowed `open` directive (such as `open Lean`, `open System`,
/// `open IO`, `open Lake`, `open _root_.Lean`, `open SwarmVerifyTarget`, bare
/// `open SwarmProofs`, or `open Nat renaming ...`) in a statement, witness, or
/// proof (`SW-2`).
pub(crate) fn forbidden_open_directive_with_line(source: &str) -> Option<(String, usize)> {
    let cleaned = strip_lean_comments(source);
    let stripped = strip_allowed_open_directives(&cleaned, true);
    let mut offset = 0usize;
    while let Some(pos) = stripped[offset..].find("open") {
        let abs = offset + pos;
        let prev_char = stripped[..abs].chars().next_back();
        let before_ok = prev_char.is_none_or(|c| !is_lean_ident_continue(c) && c != '.');
        let after = stripped[abs.saturating_add("open".len())..].chars().next();
        let after_ok = after.is_none_or(|c| !is_lean_ident_continue(c));
        if before_ok && after_ok {
            let line_no = stripped[..abs].bytes().filter(|&b| b == b'\n').count() + 1;
            let rest = &stripped[abs..];
            let end = rest.find(['\n', ';']).unwrap_or(rest.len()).min(80);
            let snippet = rest[..end].trim().to_string();
            return Some((snippet, line_no));
        }
        offset = abs.saturating_add("open".len());
    }
    None
}

fn parse_lean_nat_literal(raw: &str) -> Option<u64> {
    let cleaned: String = raw.chars().filter(|&c| c != '_').collect();
    if cleaned.is_empty() {
        return None;
    }
    if let Some(hex) = cleaned
        .strip_prefix("0x")
        .or_else(|| cleaned.strip_prefix("0X"))
    {
        if hex.is_empty() || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        return u64::from_str_radix(hex, 16).ok();
    }
    if let Some(bin) = cleaned
        .strip_prefix("0b")
        .or_else(|| cleaned.strip_prefix("0B"))
    {
        if bin.is_empty() || !bin.chars().all(|c| matches!(c, '0' | '1')) {
            return None;
        }
        return u64::from_str_radix(bin, 2).ok();
    }
    if let Some(oct) = cleaned
        .strip_prefix("0o")
        .or_else(|| cleaned.strip_prefix("0O"))
    {
        if oct.is_empty() || !oct.chars().all(|c| ('0'..='7').contains(&c)) {
            return None;
        }
        return u64::from_str_radix(oct, 8).ok();
    }
    if !cleaned.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    cleaned.parse::<u64>().ok()
}

fn read_next_set_option_token(s: &str, start: usize) -> Option<(&str, usize)> {
    let bytes = s.as_bytes();
    let mut i = start;
    while i < bytes.len() && s[i..].chars().next().is_some_and(char::is_whitespace) {
        i += s[i..].chars().next()?.len_utf8();
    }
    if i >= bytes.len() {
        return None;
    }
    let ch = s[i..].chars().next()?;
    if ch == '(' {
        let mut depth = 0usize;
        let tok_start = i;
        while i < bytes.len() {
            let c = s[i..].chars().next()?;
            match c {
                '(' => depth = depth.saturating_add(1),
                ')' => {
                    depth = depth.saturating_sub(1);
                    i += 1;
                    if depth == 0 {
                        return Some((&s[tok_start..i], i));
                    }
                    continue;
                }
                _ => {}
            }
            i += c.len_utf8();
        }
        return Some((&s[tok_start..], bytes.len()));
    }
    if ch == '"' {
        let tok_start = i;
        i += 1;
        while i < bytes.len() {
            let c = s[i..].chars().next()?;
            i += c.len_utf8();
            if c == '"' {
                return Some((&s[tok_start..i], i));
            }
        }
        return Some((&s[tok_start..], bytes.len()));
    }
    let tok_start = i;
    while i < bytes.len() {
        let c = s[i..].chars().next()?;
        if c.is_whitespace() || matches!(c, ';' | '(' | ')' | '[' | ']' | '{' | '}') {
            break;
        }
        i += c.len_utf8();
    }
    Some((&s[tok_start..i], i))
}

fn unwrap_paren_str(mut s: &str) -> &str {
    loop {
        let trimmed = s.trim();
        if let Some(inner) = trimmed.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
            let mut depth = 0i32;
            let mut balanced = true;
            for c in inner.chars() {
                if c == '(' {
                    depth += 1;
                } else if c == ')' {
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

fn is_allowed_set_option(opt_name: &str, raw_val: &str) -> bool {
    const MAX_ALLOWED_HEARTBEATS: u64 = 10_000_000;
    const MAX_ALLOWED_REC_DEPTH: u64 = 100_000;

    if opt_name.is_empty() || !is_valid_lean_namespace_ident(opt_name) {
        return false;
    }
    if opt_name.split('.').any(|seg| {
        matches!(
            seg,
            "debug"
                | "skipKernelTC"
                | "proofAsSorry"
                | "byAsSorry"
                | "terminalTacticsAsSorry"
                | "compiler"
                | "extract_closed"
                | "quotPrecheck"
                | "diagnostics"
                | "trace"
                | "elab"
                | "profiler"
                | "unsafe"
                | "extern"
                | "Lean"
                | "_root_"
        )
    }) {
        return false;
    }

    let val = unwrap_paren_str(raw_val);
    if val.is_empty() {
        return false;
    }
    match opt_name {
        "autoImplicit" | "relaxedAutoImplicit" => val == "false",
        "warningAsError" => matches!(val, "true" | "false"),
        "maxHeartbeats" | "synthInstance.maxHeartbeats" => {
            parse_lean_nat_literal(val).is_some_and(|n| (1..=MAX_ALLOWED_HEARTBEATS).contains(&n))
        }
        "maxRecDepth" | "synthInstance.maxSize" => {
            parse_lean_nat_literal(val).is_some_and(|n| (1..=MAX_ALLOWED_REC_DEPTH).contains(&n))
        }
        _ if opt_name.starts_with("linter.")
            || opt_name.starts_with("weak.linter.")
            || opt_name.starts_with("pp.")
            || opt_name.starts_with("format.") =>
        {
            matches!(val, "true" | "false")
                || parse_lean_nat_literal(val).is_some()
                || (val.starts_with('"') && val.ends_with('"') && val.len() >= 2)
        }
        _ => false,
    }
}

/// Validate every `set_option <option> <value>` directive against a strict safe
/// allowlist (`autoImplicit false`, `relaxedAutoImplicit false`, `pp.*`,
/// `linter.*`, `weak.linter.*`, `format.*`, `warningAsError`, and bounded
/// positive `maxHeartbeats` / `synthInstance.maxHeartbeats` / `maxRecDepth` /
/// `synthInstance.maxSize`). Unconditionally rejects `debug.*` (including
/// `debug.skipKernelTC`, `debug.proofAsSorry`), `compiler.*`, `quotPrecheck`,
/// `diagnostics`, `trace.*`, `elab.*`, `maxHeartbeats 0`, and any unrecognized
/// option (`SW-1`).
pub(crate) fn forbidden_set_option_with_line(source: &str) -> Option<(String, usize)> {
    let cleaned = strip_lean_comments(source);
    let mut offset = 0usize;
    while let Some(pos) = cleaned[offset..].find("set_option") {
        let abs = offset + pos;
        let prev_char = cleaned[..abs].chars().next_back();
        let before_ok = prev_char.is_none_or(|c| !is_lean_ident_continue(c) && c != '.');
        let after_kw = abs.saturating_add("set_option".len());
        let after = cleaned[after_kw..].chars().next();
        let after_ok = after.is_none_or(|c| !is_lean_ident_continue(c));
        if before_ok && after_ok {
            let line_no = cleaned[..abs].bytes().filter(|&b| b == b'\n').count() + 1;
            let Some((opt_name, after_opt)) = read_next_set_option_token(&cleaned, after_kw) else {
                return Some(("set_option <missing option>".to_string(), line_no));
            };
            let Some((raw_val, _)) = read_next_set_option_token(&cleaned, after_opt) else {
                return Some((format!("set_option {opt_name} <missing value>"), line_no));
            };
            if !is_allowed_set_option(opt_name, raw_val) {
                return Some((format!("set_option {opt_name} {raw_val}"), line_no));
            }
        }
        offset = after_kw;
    }
    None
}

/// Scan every `@[...]` attribute block in `cleaned` (tracking nested `[` / `]`)
/// and check EVERY dotted identifier inside it against `attr_name`, matching
/// both the full qualified name AND its last dot-separated segment (so
/// `@[simp, Lean.macro foo]` and `@[simp, _root_.Lean.init]` are caught) (`SW-2`).
fn find_forbidden_attr_in_brackets(cleaned: &str, attr_name: &str) -> Option<usize> {
    let bytes = cleaned.as_bytes();
    let mut i = 0usize;
    while i.saturating_add(1) < bytes.len() {
        if bytes[i] == b'@' && bytes[i + 1] == b'[' {
            let mut depth = 1usize;
            i = i.saturating_add(2);
            while i < bytes.len() && depth > 0 {
                let Some(ch) = cleaned[i..].chars().next() else {
                    break;
                };
                if ch == '[' {
                    depth = depth.saturating_add(1);
                    i += 1;
                    continue;
                }
                if ch == ']' {
                    depth = depth.saturating_sub(1);
                    i += 1;
                    continue;
                }
                if is_lean_ident_continue(ch) {
                    let ident_start = i;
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
                    let ident = &cleaned[ident_start..i];
                    if ident == attr_name || ident.rsplit('.').next() == Some(attr_name) {
                        let line_no = cleaned[..ident_start]
                            .bytes()
                            .filter(|&b| b == b'\n')
                            .count()
                            + 1;
                        return Some(line_no);
                    }
                    continue;
                }
                i += ch.len_utf8();
            }
            continue;
        }
        i += cleaned[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

/// First forbidden token found in `source` (after stripping Lean comments,
/// normalizing `«...»` guillemets, and — when scanning proof tokens that
/// include `"open"` — stripping allowed `open [scoped] ...` directives),
/// returning both the matched token and its 1-indexed line number.
pub fn forbidden_token_with_line<'a>(source: &str, tokens: &[&'a str]) -> Option<(&'a str, usize)> {
    if tokens.is_empty() {
        return None;
    }
    let cleaned = strip_lean_comments(source);
    let allow_two_stage_structuring = !tokens.contains(&"namespace");
    let is_two_stage_proof_scan = allow_two_stage_structuring && tokens.contains(&"open");
    let cleaned = if tokens.contains(&"open") {
        strip_allowed_open_directives(&cleaned, allow_two_stage_structuring)
    } else {
        cleaned
    };
    let cleaned = if is_two_stage_proof_scan && tokens.contains(&"attribute") {
        strip_allowed_attribute_directives(&cleaned)
    } else {
        cleaned
    };
    for token in tokens {
        if token.starts_with('#') {
            if let Some(byte_pos) = cleaned.find(token) {
                let line_no = cleaned[..byte_pos].bytes().filter(|&b| b == b'\n').count() + 1;
                return Some((token, line_no));
            }
            continue;
        }
        // Bracket-aware detection for dangerous Lean attribute names (`LEAN-7` / `SW-2`):
        // inspects every `@[...]` block and checks BOTH full qualified names AND
        // last dot-separated segments (e.g. `@[simp, linter]`, `@[simp, Lean.macro foo]`,
        // `@[simp, /- c -/ _root_.Lean.init]`).
        for &(attr_name, attr_tok) in FORBIDDEN_ATTR_NAMES {
            if *token == attr_tok || *token == attr_name {
                if let Some(line_no) = find_forbidden_attr_in_brackets(&cleaned, attr_name) {
                    return Some((token, line_no));
                }
            }
        }
        let command_only =
            is_two_stage_proof_scan && TWO_STAGE_COMMAND_ONLY_FORBIDDEN.contains(token);
        let starts_with_punct = token
            .chars()
            .next()
            .is_some_and(|c| !c.is_alphanumeric() && c != '_');
        let is_dotted_token = token.contains('.');
        let dot_prefix_forbidden = is_dotted_token || DOT_PREFIX_FORBIDDEN_TOKENS.contains(token);
        let mut offset = 0usize;
        while let Some(pos) = cleaned[offset..].find(token) {
            let abs = offset + pos;
            let prev_char = cleaned[..abs].chars().next_back();
            let preceded_by_root_dot =
                cleaned[..abs]
                    .strip_suffix("_root_.")
                    .is_some_and(|prefix| {
                        prefix
                            .chars()
                            .next_back()
                            .is_none_or(|c| !is_lean_ident_continue(c) && c != '.')
                    });
            let before_ok = starts_with_punct
                || preceded_by_root_dot
                || prev_char.is_none_or(|c| {
                    !is_lean_ident_continue(c) && (dot_prefix_forbidden || c != '.')
                });
            let after = cleaned[abs.saturating_add(token.len())..].chars().next();
            let after_ok = after.is_none_or(|c| !is_lean_ident_continue(c));
            if before_ok && after_ok {
                if command_only && !is_in_two_stage_command_position(&cleaned, abs) {
                    offset = abs.saturating_add(token.len());
                    continue;
                }
                let line_no = cleaned[..abs].bytes().filter(|&b| b == b'\n').count() + 1;
                return Some((token, line_no));
            }
            offset = abs.saturating_add(token.len());
        }
    }
    None
}

/// First forbidden token found in `source` (after stripping Lean comments and
/// normalizing guillemet identifiers), using word-ish boundary matching so
/// `taxonomy` doesn't trip `axiom` but `axiom bad : P` and `«axiom»` do.
pub fn forbidden_token<'a>(source: &str, tokens: &[&'a str]) -> Option<&'a str> {
    forbidden_token_with_line(source, tokens).map(|(tok, _)| tok)
}

#[allow(unexpected_cfgs)]
mod kani_proofs {
    #[cfg(kani)]
    mod proofs {
        use super::super::*;

        /// Exhaustive over all 2^24 3-byte suffixes after `"Mathlib"`:
        /// `module_matches_root_bytes` NEVER allows prefix confusion (e.g.
        /// `"MathlibX"` is rejected; accepted iff exact `"Mathlib"` or starts
        /// with `"Mathlib."`).
        #[kani::proof]
        #[kani::unwind(12)]
        fn verify_module_matches_root_no_prefix_confusion() {
            let mut buf = *b"Mathlib000";
            let b7: u8 = kani::any();
            let b8: u8 = kani::any();
            let b9: u8 = kani::any();
            buf[7] = b7;
            buf[8] = b8;
            buf[9] = b9;
            let matched = module_matches_root_bytes(&buf, b"Mathlib");
            assert!(matched == (b7 == b'.'));
            assert!(module_matches_root_bytes(b"Mathlib", b"Mathlib"));
            assert!(!module_matches_root_bytes(b"Mathli", b"Mathlib"));
        }

        /// Exhaustive over all 2^40 arbitrary 5-byte arrays:
        /// `match_raw_string_opener_bytes` is panic-free and only accepts
        /// `r` followed by 0+ `#` followed by `"`.
        #[kani::proof]
        #[kani::unwind(8)]
        fn verify_raw_string_opener_sound_and_panic_free() {
            let buf: [u8; 5] = kani::any();
            if let Some(hashes) = match_raw_string_opener_bytes(&buf) {
                assert!(hashes + 2 <= buf.len());
                assert!(buf[0] == b'r');
                assert!(buf[hashes + 1] == b'"');
                let mut i = 1usize;
                while i <= hashes {
                    assert!(buf[i] == b'#');
                    i += 1;
                }
            }
        }

        /// Exhaustive over all 2^48 arbitrary 6-byte prefixes:
        /// `is_inside_attr_brackets_bytes` is panic-free, ALWAYS returns `true`
        /// after an unclosed `@[` (so `@[init ...]` / `@[extern ...]` cannot
        /// escape attribute position without a matching `]`), and NEVER returns
        /// `true` when `@` is absent (no false positives on plain list literals).
        #[kani::proof]
        #[kani::unwind(10)]
        fn verify_attr_brackets_depth_tracking_sound_and_panic_free() {
            let buf: [u8; 6] = kani::any();
            let inside = is_inside_attr_brackets_bytes(&buf);
            let has_at = buf[0] == b'@'
                || buf[1] == b'@'
                || buf[2] == b'@'
                || buf[3] == b'@'
                || buf[4] == b'@'
                || buf[5] == b'@';
            if !has_at {
                assert!(!inside);
            }
            if buf[0] == b'@'
                && buf[1] == b'['
                && buf[2] != b']'
                && buf[3] != b']'
                && buf[4] != b']'
                && buf[5] != b']'
            {
                assert!(inside);
            }
        }
    }
}
