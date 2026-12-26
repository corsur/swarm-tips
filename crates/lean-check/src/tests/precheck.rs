use super::req;
use crate::*;

#[test]
fn precheck_rejects_bad_statement() {
    match precheck(&req(
        "axiom cheat : False",
        "trivial",
        CheckMode::SelfContained,
    )) {
        PreCheck::StatementRejected { detail } => assert!(detail.contains("axiom")),
        other => panic!("expected StatementRejected, got {other:?}"),
    }
}

#[test]
fn precheck_rejects_statement_without_def() {
    match precheck(&req(
        "def other : Prop := True",
        "proof",
        CheckMode::SelfContained,
    )) {
        PreCheck::StatementRejected { detail } => assert!(detail.contains("statementProp")),
        other => panic!("expected StatementRejected, got {other:?}"),
    }
}

#[test]
fn precheck_fails_proof_with_meta_command() {
    match precheck(&req(
        "def statementProp : Prop := True",
        "theorem proof : statementProp := by #eval IO.println \"x\"; exact trivial",
        CheckMode::SelfContained,
    )) {
        PreCheck::Fail { detail } => assert!(detail.contains("#eval")),
        other => panic!("expected Fail, got {other:?}"),
    }
}

#[test]
fn precheck_proceeds_and_appends_guard_and_probe() {
    match precheck(&req(
        "def statementProp : Prop := True",
        "theorem proof : statementProp := trivial",
        CheckMode::SelfContained,
    )) {
        PreCheck::Proceed { source } => {
            assert!(source
                .contains("theorem swarm_verify_guard : _root_.statementProp := @_root_.proof"));
            assert!(source.ends_with("#print axioms swarm_verify_guard\n"));
        }
        other => panic!("expected Proceed, got {other:?}"),
    }
}

#[test]
fn mathlib_hoists_imports_to_the_top_and_appends_probe() {
    let statement = "import Mathlib\n\ndef statementProp : Prop := Nat.Prime 101";
    let proof = "theorem proof : statementProp := by norm_num";
    match precheck(&req(statement, proof, CheckMode::Mathlib)) {
        PreCheck::Proceed { source } => {
            // imports first, exactly once, no `import` left in the body
            assert!(source.starts_with("import Mathlib\n"), "{source}");
            assert_eq!(source.matches("import Mathlib").count(), 1, "{source}");
            assert!(source.contains("def statementProp : Prop := Nat.Prime 101"));
            assert!(source
                .contains("theorem swarm_verify_guard : _root_.statementProp := @_root_.proof"));
            assert!(source.ends_with("#print axioms swarm_verify_guard\n"));
        }
        other => panic!("expected Proceed, got {other:?}"),
    }
}

#[test]
fn mathlib_dedupes_imports_from_both_sources() {
    let statement = "import Mathlib\ndef statementProp : Prop := True";
    let proof = "import Mathlib\ntheorem proof : statementProp := trivial";
    match precheck(&req(statement, proof, CheckMode::Mathlib)) {
        PreCheck::Proceed { source } => {
            assert_eq!(source.matches("import Mathlib").count(), 1, "{source}");
        }
        other => panic!("expected Proceed, got {other:?}"),
    }
}

/// A STATEMENT importing off the allow-list is a campaign error (loud).
#[test]
fn mathlib_rejects_statement_import_off_allowlist() {
    let statement = "import System.IO\ndef statementProp : Prop := True";
    match precheck(&req(
        statement,
        "theorem proof : statementProp := trivial",
        CheckMode::Mathlib,
    )) {
        PreCheck::StatementRejected { detail } => {
            assert!(detail.contains("System.IO"), "{detail}")
        }
        other => panic!("expected StatementRejected, got {other:?}"),
    }
}

/// A PROOF importing off the allow-list is a normal failed attestation.
#[test]
fn mathlib_fails_proof_import_off_allowlist() {
    let proof = "import System.IO\ntheorem proof : statementProp := trivial";
    match precheck(&req(
        "def statementProp : Prop := True",
        proof,
        CheckMode::Mathlib,
    )) {
        PreCheck::Fail { detail } => assert!(detail.contains("System.IO"), "{detail}"),
        other => panic!("expected Fail, got {other:?}"),
    }
}

#[test]
fn redteam_section_variable_and_local_notation_and_comment_imports_fail() {
    match precheck(&req(
        "def statementProp : Prop := False",
        "variable [h : Nonempty statementProp]\ntheorem proof : statementProp := Classical.choice h",
        CheckMode::SelfContained,
    )) {
        PreCheck::Fail { detail } => assert!(detail.contains("variable"), "{detail}"),
        other => panic!("expected Fail on variable, got {other:?}"),
    }

    match precheck(&req(
        "def statementProp : Prop := False",
        "local notation \"statementProp\" => True\ntheorem proof : statementProp := trivial",
        CheckMode::SelfContained,
    )) {
        PreCheck::Fail { detail } => assert!(
            detail.contains("notation") || detail.contains("local"),
            "{detail}"
        ),
        other => panic!("expected Fail on local notation, got {other:?}"),
    }

    match precheck(&req(
        "def statementProp : Prop := True",
        "/- comment -/ import System.IO\ntheorem proof : statementProp := trivial",
        CheckMode::Mathlib,
    )) {
        PreCheck::Fail { detail } => assert!(detail.contains("import"), "{detail}"),
        other => panic!("expected Fail on comment-prefixed import, got {other:?}"),
    }

    match precheck(&req(
        "def statementProp : Prop := True",
        "import\tSystem.IO\ntheorem proof : statementProp := trivial",
        CheckMode::Mathlib,
    )) {
        PreCheck::Fail { detail } => assert!(detail.contains("System.IO"), "{detail}"),
        other => panic!("expected Fail on tab-separated import, got {other:?}"),
    }
}

#[test]
fn resolve_guard_target_recognizes_positive_and_disproof_forms() {
    assert_eq!(
        resolve_guard_target(
            "theorem proof : statementProp := trivial",
            "statementProp",
            "proof"
        ),
        GuardTarget::Positive {
            entry: "proof".to_string()
        }
    );
    assert_eq!(
        resolve_guard_target(
            "-- theorem disproof : ¬ statementProp\ntheorem proof : statementProp := trivial",
            "statementProp",
            "proof"
        ),
        GuardTarget::Positive {
            entry: "proof".to_string()
        }
    );
    assert_eq!(
        resolve_guard_target(
            "theorem proof : ¬ statementProp := id",
            "statementProp",
            "proof"
        ),
        GuardTarget::Disproof {
            entry: "proof".to_string()
        }
    );
    assert_eq!(
        resolve_guard_target(
            "theorem proof : ¬statementProp := id",
            "statementProp",
            "proof"
        ),
        GuardTarget::Disproof {
            entry: "proof".to_string()
        }
    );
    assert_eq!(
        resolve_guard_target(
            "theorem proof : (¬ (statementProp)) := id",
            "statementProp",
            "proof"
        ),
        GuardTarget::Disproof {
            entry: "proof".to_string()
        }
    );
    assert_eq!(
        resolve_guard_target(
            "theorem proof : Not statementProp := id",
            "statementProp",
            "proof"
        ),
        GuardTarget::Disproof {
            entry: "proof".to_string()
        }
    );
    assert_eq!(
        resolve_guard_target(
            "theorem proof : statementProp → False := id",
            "statementProp",
            "proof"
        ),
        GuardTarget::Disproof {
            entry: "proof".to_string()
        }
    );
    assert_eq!(
        resolve_guard_target(
            "theorem proof : statementProp -> False := id",
            "statementProp",
            "proof"
        ),
        GuardTarget::Disproof {
            entry: "proof".to_string()
        }
    );
    assert_eq!(
        resolve_guard_target(
            "theorem disproof : ¬ statementProp := id",
            "statementProp",
            "proof"
        ),
        GuardTarget::Disproof {
            entry: "disproof".to_string()
        }
    );
}

#[test]
fn precheck_composes_negated_guard_for_disproofs() {
    // Without `-- swarm:polarity=bidirectional`, disproofs are rejected:
    match precheck(&req(
        "def statementProp : Prop := (2 + 2 : Nat) = 5",
        "theorem proof : ¬ statementProp := by decide",
        CheckMode::SelfContained,
    )) {
        PreCheck::Fail { detail } => {
            assert!(detail.contains(BIDIRECTIONAL_POLARITY_MARKER), "{detail}");
        }
        other => {
            panic!("expected Fail on disproof without bidirectional marker, got {other:?}")
        }
    }

    let bidir_stmt =
        "-- swarm:polarity=bidirectional\ndef statementProp : Prop := (2 + 2 : Nat) = 5";
    match precheck(&req(
        bidir_stmt,
        "theorem proof : ¬ statementProp := by decide",
        CheckMode::SelfContained,
    )) {
        PreCheck::Proceed { source } => {
            assert!(
                source.contains(
                    "theorem swarm_verify_guard : ¬ _root_.statementProp := @_root_.proof"
                ),
                "{source}"
            );
            assert!(source.ends_with("#print axioms swarm_verify_guard\n"));
        }
        other => panic!("expected Proceed, got {other:?}"),
    }

    match precheck(&req(
        bidir_stmt,
        "theorem disproof : ¬ statementProp := by decide",
        CheckMode::SelfContained,
    )) {
        PreCheck::Proceed { source } => {
            assert!(
                source.contains(
                    "theorem swarm_verify_guard : ¬ _root_.statementProp := @_root_.disproof"
                ),
                "{source}"
            );
            assert!(source.ends_with("#print axioms swarm_verify_guard\n"));
        }
        other => panic!("expected Proceed, got {other:?}"),
    }
}

#[test]
fn precheck_allows_whole_line_open_and_open_scoped_but_rejects_scoped_instance_and_renaming() {
    let statement = "-- swarm:polarity=bidirectional\nimport Mathlib.Algebra.BigOperators.Group.Finset.Basic\nopen scoped BigOperators\nopen Classical\ndef statementProp : Prop := (2 + 2 : Nat) = 5";
    let proof_from_4frrxt = "import Mathlib.Algebra.BigOperators.Group.Finset.Basic\nimport Mathlib.Tactic\n\nopen scoped BigOperators\nopen Classical\nopen scoped Matrix\n\ntheorem proof : ¬ statementProp := by\n  decide";
    match precheck(&req(statement, proof_from_4frrxt, CheckMode::Mathlib)) {
        PreCheck::Proceed { source } => {
            assert!(
                source.contains(
                    "theorem swarm_verify_guard : ¬ _root_.statementProp := @_root_.proof"
                ),
                "{source}"
            );
        }
        other => panic!("expected Proceed for valid open/open scoped headers, got {other:?}"),
    }

    // Bare `scoped instance` on line 3 must still fail and report line 3
    let bad_scoped = "open scoped BigOperators\n-- comment\nscoped instance : Inhabited Nat := ⟨0⟩\ntheorem proof : statementProp := trivial";
    match precheck(&req(statement, bad_scoped, CheckMode::Mathlib)) {
        PreCheck::Fail { detail } => {
            assert!(detail.contains("`scoped` on line 3"), "{detail}");
        }
        other => panic!("expected Fail on scoped instance, got {other:?}"),
    }

    // `open Foo renaming ...` on line 2 must still fail and report line 2
    let bad_open_renaming = "open Classical\nopen Nat renaming zero → statementProp\ntheorem proof : statementProp := trivial";
    match precheck(&req(statement, bad_open_renaming, CheckMode::Mathlib)) {
        PreCheck::Fail { detail } => {
            assert!(detail.contains("`open` on line 2"), "{detail}");
        }
        other => panic!("expected Fail on open renaming, got {other:?}"),
    }
}

#[test]
fn precheck_rejects_unsafe_io_and_initialize_tokens() {
    let valid_stmt = "def statementProp : Prop := True";
    for tok in [
        "unsafeBaseIO",
        "unsafeIO",
        "unsafeEIO",
        "initialize",
        "builtin_initialize",
        "command_elab",
        "term_elab",
        "tactic_alt",
        "IO.Process",
        "System.FilePath",
    ] {
        let bad_proof = format!("{tok} pure ()\ntheorem proof : statementProp := trivial");
        match precheck(&req(valid_stmt, &bad_proof, CheckMode::SelfContained)) {
            PreCheck::Fail { detail } => {
                assert!(detail.contains(&format!("`{tok}`")), "{detail}");
            }
            other => panic!("expected Fail for proof token {tok}, got {other:?}"),
        }

        let bad_stmt = format!("{tok} pure ()\ndef statementProp : Prop := True");
        match precheck(&req(
            &bad_stmt,
            "theorem proof : statementProp := trivial",
            CheckMode::SelfContained,
        )) {
            PreCheck::StatementRejected { detail } => {
                assert!(detail.contains(&format!("`{tok}`")), "{detail}");
            }
            other => {
                panic!("expected StatementRejected for statement token {tok}, got {other:?}")
            }
        }
    }
}

#[test]
fn two_stage_precheck_splits_target_submission_and_guard_without_stdout_probe() {
    let stmt = "-- swarm:polarity=bidirectional\nimport Mathlib.Tactic\nopen scoped BigOperators\ndef statementProp : Prop := (2 + 2 : Nat) = 5";
    let proof = "import Mathlib.Tactic\nimport Mathlib.Data.Nat.Basic\nopen scoped BigOperators\ntheorem disproof : ¬ statementProp := fun h => nomatch h";
    let mut r = req(stmt, proof, CheckMode::Mathlib);
    r.import_allowlist = vec!["Mathlib".to_string()];

    let plan = match precheck_two_stage(&r) {
        TwoStagePreCheck::Proceed(p) => p,
        other => panic!("expected Proceed, got {other:?}"),
    };

    assert!(plan
        .target_statement_source
        .starts_with("import Mathlib.Tactic\n"));
    assert!(plan
        .target_statement_source
        .contains("def _root_.SwarmVerifyTarget.statementProp : Prop := @_root_.statementProp"));
    assert!(plan
        .submission_source
        .starts_with("import TargetStatement\n"));
    assert!(plan
        .submission_source
        .contains("import Mathlib.Data.Nat.Basic\n"));
    assert!(
        !plan.submission_source.contains("import Mathlib.Tactic\n"),
        "duplicate statement import must be omitted from Submission.lean"
    );
    assert_eq!(
        plan.submission_source
            .matches("open scoped BigOperators")
            .count(),
        1,
        "open scoped directive replayed once without duplication"
    );
    assert!(!plan.check_source.contains("#print axioms"));
    assert!(plan.expected_disproof);
    assert!(plan.check_source.contains(
        "theorem swarm_verify_guard : Not SwarmVerifyTarget.statementProp := @_root_.disproof"
    ));
}

#[test]
fn two_stage_allows_helper_namespaces_sections_variables_and_blocks_reserved_namespaces() {
    let stmt = "import Mathlib.Tactic\ndef statementProp : Prop := ∀ n : Nat, n + 0 = n";
    let proof = "\
import Mathlib.Tactic
open Nat

namespace SwarmWeierstrass
section Helpers
variable (n : Nat)
lemma add_zero_helper : n + 0 = n := Nat.add_zero n
end Helpers
end SwarmWeierstrass

open SwarmWeierstrass in
theorem proof : statementProp := by
  intro n
  exact add_zero_helper n
";
    let mut r = req(stmt, proof, CheckMode::Mathlib);
    r.import_allowlist = vec!["Mathlib".to_string()];

    match precheck_two_stage(&r) {
        TwoStagePreCheck::Proceed(plan) => {
            assert!(!plan.expected_disproof);
            assert!(plan
                .submission_source
                .contains("namespace SwarmWeierstrass"));
            assert!(plan.submission_source.contains("variable (n : Nat)"));
            assert!(plan.check_source.contains(
                "theorem swarm_verify_guard : SwarmVerifyTarget.statementProp := @_root_.proof"
            ));
        }
        other => panic!("expected TwoStagePreCheck::Proceed, got {other:?}"),
    }

    // Legacy single-file `precheck` still rejects `namespace` (single-file safety):
    assert!(matches!(precheck(&r), PreCheck::Fail { .. }));

    // Reserved namespaces and `open ... renaming` are rejected in Two-Stage too:
    for bad_proof in [
        "namespace SwarmVerifyTarget\ndef x : Nat := 0\nend SwarmVerifyTarget\ntheorem proof : statementProp := Nat.add_zero",
        "namespace «SwarmVerifyTarget»\ndef x : Nat := 0\nend «SwarmVerifyTarget»\ntheorem proof : statementProp := Nat.add_zero",
        "namespace _root_\ntheorem proof : statementProp := Nat.add_zero\nend _root_",
        "namespace Lean.Meta\ntheorem proof : statementProp := Nat.add_zero\nend Lean.Meta",
        "namespace TargetStatement\ntheorem proof : statementProp := Nat.add_zero\nend TargetStatement",
        "namespace Check\ntheorem proof : statementProp := Nat.add_zero\nend Check",
        "open Nat renaming zero → statementProp\ntheorem proof : statementProp := trivial",
    ] {
        let mut bad_req = req(stmt, bad_proof, CheckMode::Mathlib);
        bad_req.import_allowlist = vec!["Mathlib".to_string()];
        match precheck_two_stage(&bad_req) {
            TwoStagePreCheck::Fail { .. } => {}
            other => panic!("expected TwoStagePreCheck::Fail for `{bad_proof}`, got {other:?}"),
        }
    }
}

#[test]
fn two_stage_allows_list_init_local_instance_open_scoped_check_and_section_statements() {
    let stmt = "\
import Mathlib.Data.List.Basic
import Mathlib.Algebra.BigOperators.Group.Finset.Basic
open scoped BigOperators

namespace ProblemSetup
section Vars
variable (xs : List Nat)
#check List.init
def initLen (l : List Nat) : Nat := (l.init).length
end Vars
end ProblemSetup

def statementProp : Prop := ProblemSetup.initLen [1, 2, 3] = 2
";
    let proof = "\
import Mathlib.Data.List.Basic
import Mathlib.Algebra.BigOperators.Group.Finset.Basic
open scoped BigOperators

section SolverHelpers
local instance : Inhabited Nat := ⟨0⟩
#check List.init
#print Nat
#reduce (1 + 1)
#synth Inhabited Nat
end SolverHelpers

theorem proof : statementProp := by
  decide
";
    let mut r = req(stmt, proof, CheckMode::Mathlib);
    r.import_allowlist = vec!["Mathlib".to_string()];

    let plan = match precheck_two_stage(&r) {
        TwoStagePreCheck::Proceed(p) => p,
        other => panic!("expected TwoStagePreCheck::Proceed, got {other:?}"),
    };
    assert!(plan.target_statement_source.contains("section Vars"));
    assert!(plan
        .target_statement_source
        .contains("variable (xs : List Nat)"));
    assert!(plan
        .target_statement_source
        .contains("def _root_.SwarmVerifyTarget.statementProp : Prop := @_root_.statementProp"));
    assert!(plan
        .submission_source
        .contains("local instance : Inhabited Nat"));
    assert!(plan.submission_source.contains("#check List.init"));
    assert!(plan.submission_source.contains("open scoped BigOperators"));

    // Even an unclosed namespace in `statement` still binds `_root_.SwarmVerifyTarget.statementProp` cleanly:
    let unclosed_ns_stmt = "namespace CustomNs\ndef _root_.statementProp : Prop := True";
    let unclosed_req = req(
        unclosed_ns_stmt,
        "theorem proof : statementProp := trivial",
        CheckMode::SelfContained,
    );
    match precheck_two_stage(&unclosed_req) {
        TwoStagePreCheck::Proceed(p) => {
            assert!(p.target_statement_source.ends_with(
                "def _root_.SwarmVerifyTarget.statementProp : Prop := @_root_.statementProp\n"
            ));
        }
        other => panic!("expected Proceed for unclosed statement namespace, got {other:?}"),
    }

    // Reserved namespace in statement is rejected as StatementRejected:
    let bad_ns_stmt =
        "namespace SwarmVerifyTarget\ndef statementProp : Prop := True\nend SwarmVerifyTarget";
    assert!(matches!(
        precheck_two_stage(&req(
            bad_ns_stmt,
            "theorem proof : statementProp := trivial",
            CheckMode::SelfContained,
        )),
        TwoStagePreCheck::StatementRejected { .. }
    ));

    // Every real escape/unsoundness token remains strictly forbidden in BOTH statement and two-stage proof:
    for tok in [
        "@[extern",
        "@[implemented_by",
        "@[csimp",
        "axiom",
        "sorry",
        "sorryAx",
        "admit",
        "native_decide",
        "ofReduceBool",
        "trustCompiler",
        "#eval",
        "run_cmd",
        "run_tac",
        "run_elab",
        "by_elab",
        "elab",
        "elab_rules",
        "macro",
        "macro_rules",
        "syntax",
        "attribute",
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
        "command_elab",
        "term_elab",
        "System.Process",
        "IO.Process",
        "IO.FS",
        "System.FilePath",
    ] {
        assert!(
            STATEMENT_FORBIDDEN.contains(&tok),
            "STATEMENT_FORBIDDEN missing escape token `{tok}`"
        );
        assert!(
            PROOF_FORBIDDEN_TWO_STAGE.contains(&tok),
            "PROOF_FORBIDDEN_TWO_STAGE missing escape token `{tok}`"
        );
    }

    // Parser-extension keywords restored in P0-02 MUST be rejected in PROOF_FORBIDDEN_TWO_STAGE:
    for parser_ext_tok in [
        "notation",
        "infix",
        "infixl",
        "infixr",
        "prefix",
        "postfix",
        "init",
        "declare_syntax_cat",
        "simproc",
    ] {
        assert!(
            PROOF_FORBIDDEN_TWO_STAGE.contains(&parser_ext_tok),
            "PROOF_FORBIDDEN_TWO_STAGE missing parser-extension token `{parser_ext_tok}`"
        );
    }
}

#[test]
fn zeta23_and_mathlib_real_world_patterns_are_accepted_in_two_stage() {
    let stmt = "\
import Mathlib.Analysis.SpecialFunctions.Pow.Real
open scoped BigOperators
def statementProp : Prop := ∀ n : Nat, n + 0 = n
";
    let proof = "\
import Mathlib.Analysis.SpecialFunctions.Pow.Real
import Std.Data.HashMap
import Init.Data.List.Basic
import Batteries
import Aesop
import Qq
import ProofWidgets

open Complex hiding abs
open ArithmeticFunction hiding log
open scoped BigOperators LSeries.notation

attribute [-instance] LieAlgebra.ofAssociativeAlgebra
attribute [instance 10] LieAlgebra.toModule
local instance {E : Type} : Inhabited (E → Nat) := ⟨fun _ => 0⟩
local attribute [simp] Nat.add_zero

section ZetaHelpers
variable (h : True) [DecidableEq Nat]
include h
lemma helper_one (s : List Nat) : Nat :=
  let local' := 1
  let partial' := 2
  let admit' := 3
  let _ := s.init
  let _ := List.init s
  local' + partial' + admit'

omit [DecidableEq Nat] in
lemma helper_two (Foo : Nat) : Nat := by
  let _ := PaperInputs.RvM.local
  let _ := Foo.opaque
  exact 0
end ZetaHelpers

open Complex hiding abs in
theorem proof : statementProp := by
  intro n
  exact Nat.add_zero n
";
    let mut r = req(stmt, proof, CheckMode::Mathlib);
    r.import_allowlist = vec!["Mathlib".to_string()];
    match precheck_two_stage(&r) {
        TwoStagePreCheck::Proceed(plan) => {
            assert!(plan.submission_source.contains("import Std.Data.HashMap"));
            assert!(plan.submission_source.contains("import Batteries"));
            assert!(plan.submission_source.contains("open Complex hiding abs"));
            assert!(plan.submission_source.contains("include h"));
            assert!(plan.submission_source.contains("local instance"));
            assert!(plan.submission_source.contains("attribute [-instance]"));
        }
        other => {
            panic!("expected TwoStagePreCheck::Proceed for Zeta23 patterns, got {other:?}")
        }
    }
    assert!(check_proof_source(stmt, 2, proof).is_ok());
}

#[test]
fn soundness_and_sandbox_bypasses_are_all_rejected_in_two_stage() {
    let stmt = "import Mathlib.Tactic\ndef statementProp : Prop := False";
    let bypasses = [
        "theorem proof : statementProp := by sorry",
        "theorem proof : statementProp := «sorry»",
        "theorem proof : statementProp := /- comment -/ sorry",
        "theorem proof : statementProp := sorryAx False false",
        "theorem proof : statementProp := _root_.sorryAx False false",
        "theorem proof : statementProp := «_root_».«sorryAx» False false",
        "theorem proof : statementProp := Foo.sorryAx False false",
        "theorem proof : statementProp := by admit",
        "theorem proof : statementProp := by _root_.admit",
        "@[extern \"c\"] def evil : False := trivial\ntheorem proof : statementProp := evil",
        "@[implemented_by id] def evil : False := trivial\ntheorem proof : statementProp := evil",
        "@[csimp] theorem evil : True = False := rfl\ntheorem proof : statementProp := evil.mp trivial",
        "def evil : False := trivial\nattribute [extern \"c\"] evil\ntheorem proof : statementProp := evil",
        "def evil : False := trivial\nlocal attribute [implemented_by id] evil\ntheorem proof : statementProp := evil",
        "axiom bad : False\ntheorem proof : statementProp := bad",
        "opaque bad : False\ntheorem proof : statementProp := bad",
        "unsafe def bad : False := bad\ntheorem proof : statementProp := bad",
        "partial def bad : False := bad\ntheorem proof : statementProp := bad",
        "def evil := _root_.unsafeBaseIO (pure ())\ntheorem proof : statementProp := trivial",
        "def evil := _root_.unsafeIO (pure ())\ntheorem proof : statementProp := trivial",
        "def evil := _root_.unsafeEIO (pure ())\ntheorem proof : statementProp := trivial",
        "theorem proof : statementProp := Lean.ofReduceBool true false rfl",
        "theorem proof : statementProp := _root_.Lean.ofReduceBool true false rfl",
        "theorem proof : statementProp := _root_.ofReduceBool true false rfl",
        "theorem proof : statementProp := Lean.trustCompiler",
        "theorem proof : statementProp := _root_.trustCompiler",
        "def envRef := Lean.Environment\ntheorem proof : statementProp := trivial",
        "theorem proof : statementProp := by native_decide",
        "local macro \"boom\" : tactic => `(tactic| trivial)\ntheorem proof : statementProp := by boom",
        "local elab \"boom\" : term => Lean.Elab.Term.elabTerm\ntheorem proof : statementProp := boom",
        "local syntax \"boom\" : term\ntheorem proof : statementProp := trivial",
        // P0-02: parser-extension hijacking keywords MUST all be rejected in Two-Stage:
        "notation \"SwarmVerifyTarget.statementProp\" => True\ntheorem proof : statementProp := trivial",
        "scoped notation \"myTwo\" => (2 : Nat)\ntheorem proof : statementProp := trivial",
        "infix:50 \" ⊕ \" => Nat.add\ntheorem proof : statementProp := trivial",
        "infixl:65 \" +++ \" => Nat.add\ntheorem proof : statementProp := trivial",
        "infixr:65 \" +++ \" => Nat.add\ntheorem proof : statementProp := trivial",
        "prefix:75 \"~~~\" => Not\ntheorem proof : statementProp := trivial",
        "postfix:75 \"!!!\" => id\ntheorem proof : statementProp := trivial",
        "declare_syntax_cat mycat\ntheorem proof : statementProp := trivial",
        "simproc mySimp (_) := fun _ => pure .continue\ntheorem proof : statementProp := trivial",
        "@[init myInit]\ndef foo : Nat := 0\ntheorem proof : statementProp := trivial",
        "init myInit\ntheorem proof : statementProp := trivial",
        "export Foo (bar)\ntheorem proof : statementProp := trivial",
        "#eval IO.Process.exit 0\ntheorem proof : statementProp := trivial",
        "def p := System.Process.output\ntheorem proof : statementProp := trivial",
        "def f := IO.FS.readFile\ntheorem proof : statementProp := trivial",
        "import Lean.Elab\ntheorem proof : statementProp := trivial",
        "import Lean\ntheorem proof : statementProp := trivial",
        "import System\ntheorem proof : statementProp := trivial",
        "local attribute [simp] Nat.add_zero in axiom bad\n  : False\ntheorem proof : statementProp := bad",
        "local attribute [simp] Nat.add_zero in axiom bad in\ntheorem proof : statementProp := bad",
        "local attribute [simp] Nat.add_zero in unsafe def bad\n  : False := bad\ntheorem proof : statementProp := bad",
        "local attribute [simp] Nat.add_zero in run_cmd do\n  pure ()\ntheorem proof : statementProp := trivial",
        "local attribute [simp] Lean.ofReduceBool\ntheorem proof : statementProp := trivial",
        "open IO.Process in\ntheorem proof : statementProp := trivial",
        "open IO.FS in\ntheorem proof : statementProp := trivial",
        "open System.Process in\ntheorem proof : statementProp := trivial",
        "open Lean in\ntheorem proof : statementProp := trivial",
        "open _root_.Lean in\ntheorem proof : statementProp := trivial",
        "open notation in\ntheorem proof : statementProp := trivial",
    ];

    for bad_proof in bypasses {
        let mut bad_req = req(stmt, bad_proof, CheckMode::Mathlib);
        bad_req.import_allowlist = vec!["Mathlib".to_string()];
        match precheck_two_stage(&bad_req) {
            TwoStagePreCheck::Fail { .. } => {}
            other => {
                panic!("expected TwoStagePreCheck::Fail for bypass `{bad_proof}`, got {other:?}")
            }
        }
        assert!(
            check_proof_source(stmt, 2, bad_proof).is_err(),
            "check_proof_source must reject `{bad_proof}`"
        );
    }
}

#[test]
fn check_statement_source_validates_all_policies_and_hints_on_v1_imports() {
    let err = check_statement_source("import Mathlib\ndef statementProp : Prop := True", 1)
        .expect_err("policy 1 must reject import Mathlib");
    assert_eq!(
        err,
        "Self-contained policy (lean_policy=1) does not allow imports; use lean_policy=2 for Mathlib statements"
    );
    assert!(check_statement_source("def statementProp : Prop := ∀ n : Nat, n = n", 1).is_ok());
    assert!(check_statement_source(
        "import Mathlib.Tactic\nimport Std.Data.HashMap\ndef statementProp : Prop := True",
        2
    )
    .is_ok());
    assert!(check_statement_source(
        "import Mathlib.NumberTheory.LSeries.RiemannZeta\ndef statementProp : Prop := True",
        3
    )
    .is_ok());
    assert!(check_statement_source(
        "import Zeta23.Chebyshev\nimport SwarmProofs.Basic\ndef statementProp : Prop := True",
        4
    )
    .is_ok());
    assert!(check_statement_source(
        "import Zeta23.Chebyshev\nimport SwarmProofs.Basic\ndef statementProp : Prop := True",
        5
    )
    .is_ok());
    assert!(
        check_statement_source("import Mathlib.Tactic\ndef statementProp : Prop := True", 6)
            .is_ok()
    );
    assert!(check_statement_source(
        "import Zeta23.Chebyshev\ndef statementProp : Prop := True",
        6
    )
    .is_err());
    assert!(
        check_statement_source("import Lean.Elab\ndef statementProp : Prop := True", 2).is_err()
    );
    assert!(check_statement_source(
        "import Zeta23.Chebyshev\ndef statementProp : Prop := True",
        2
    )
    .is_err());
}

#[test]
fn extract_statement_preamble_preserves_full_parent_defs_not_just_imports() {
    let parent = r#"import Mathlib.Data.Nat.Prime.Basic
open Nat

structure CustomState where
  n : Nat

def HelperProp (s : CustomState) : Prop := s.n > 0

def statementProp : Prop := ∀ s : CustomState, HelperProp s → s.n ≥ 1
"#;
    let preamble = extract_statement_preamble(parent).expect("extracts preamble");
    assert!(preamble.contains("import Mathlib.Data.Nat.Prime.Basic"));
    assert!(preamble.contains("structure CustomState where"));
    assert!(preamble.contains("def HelperProp"));
    assert!(!preamble.contains("def statementProp"));
}

#[test]
fn phase3_compose_challenge_file_supports_positive_and_disproof_polarity() {
    let pos = compose_challenge_file("def statementProp : Prop := True", "statementProp", false);
    assert_eq!(
        pos,
        "import TargetStatement\n\ntheorem swarm_verify_guard : SwarmVerifyTarget.statementProp := sorry\n"
    );

    let neg = compose_challenge_file(
        "-- swarm:polarity=bidirectional\ndef statementProp : Prop := False",
        "statementProp",
        true,
    );
    assert_eq!(
        neg,
        "import TargetStatement\n\ntheorem swarm_verify_guard : ¬ SwarmVerifyTarget.statementProp := sorry\n"
    );
}

#[test]
fn lake_project_file_validator_accepts_local_modules_and_rejects_escape_tokens() {
    let allow = vec!["Mathlib".to_string()];
    let local_roots = vec!["Submission".to_string(), "Helpers".to_string()];

    assert!(validate_lake_project_lean_file(
        "Submission/Part1.lean",
        "import Mathlib.Tactic\nimport Helpers.Basic\nopen Nat (Prime)\nlemma h (prefix : Nat) : True := by\n  let init := prefix\n  exact trivial\n",
        &allow,
        &local_roots,
        "statementProp",
    )
    .is_ok());

    // Disallowed external import fails:
    assert!(validate_lake_project_lean_file(
        "Submission/Evil.lean",
        "import Lean.Elab\nlemma h : True := trivial\n",
        &allow,
        &local_roots,
        "statementProp",
    )
    .is_err());

    // Redeclaring statementProp or swarm_verify_guard fails:
    assert!(validate_lake_project_lean_file(
        "Submission/Evil.lean",
        "def statementProp : Prop := True\n",
        &allow,
        &local_roots,
        "statementProp",
    )
    .is_err());
}

#[test]
fn policy_v7_aeneas_classic_and_module_headers_pass_and_disallowed_public_imports_fail() {
    let (mode, allow) = policy_mode_and_imports(7).expect("policy 7 must be supported");
    assert_eq!(mode, CheckMode::ExportKernel);
    assert_eq!(allow, vec!["Aeneas".to_string(), "Mathlib".to_string()]);

    // 1. Classic Aeneas output (`-use-lean-modules false`)
    let classic_aeneas = r#"-- swarm:polarity=bidirectional
import Aeneas
open Aeneas Aeneas.Std Result ControlFlow Error
set_option linter.dupNamespace false
set_option linter.hashCommand false
set_option linter.unusedVariables false
set_option maxHeartbeats 1000000

noncomputable section

namespace protocol_math

@[discriminant isize]
inductive Outcome where
| Ok : Outcome
| Err : Outcome

@[reducible, simp]
def mul_div_u64 (a b c : U64) : Result (Option U64) := do
  ok (some a)

def loop_step (n : U64) : Result U64 :=
  ok n
partial_fixpoint

end protocol_math

def statementProp : Prop :=
  ∀ a b c : U64, protocol_math.mul_div_u64 a b c = ok (some a)
"#;
    let classic_plan =
        validate_and_compose_target_statement(classic_aeneas, "statementProp", mode, &allow)
            .expect("classic Aeneas statement must pass");
    assert_eq!(classic_plan.statement_imports, vec!["Aeneas".to_string()]);
    assert!(classic_plan.allows_disproof);
    assert!(classic_plan
        .target_statement_source
        .starts_with("import Aeneas\n"));
    assert!(check_statement_source(classic_aeneas, 7).is_ok());

    // 2. Lean 4.36 module mode (`module` + `public import Aeneas` + `@[expose] public section`)
    let module_aeneas = r#"/- Leading block comment -/
module
public import Aeneas
public import Mathlib.Tactic
@[expose] public section

def statementProp : Prop := True
end
"#;
    let module_plan =
        validate_and_compose_target_statement(module_aeneas, "statementProp", mode, &allow)
            .expect("Lean 4.36 module Aeneas statement must pass");
    assert_eq!(
        module_plan.statement_imports,
        vec!["Aeneas".to_string(), "Mathlib.Tactic".to_string()]
    );
    assert!(
        !module_plan
            .target_statement_source
            .lines()
            .any(|l| l.trim() == "module"),
        "leading `module` line must be stripped when composing TargetStatement.lean"
    );
    assert!(module_plan
        .target_statement_source
        .starts_with("import Aeneas\nimport Mathlib.Tactic\n"));
    assert!(check_statement_source(module_aeneas, 7).is_ok());

    // 3. Disallowed `public import`, `meta import`, `import all`, and mid-file `public import` MUST fail
    for bad in [
        "module\npublic import IO.Process\ndef statementProp : Prop := True\n",
        "module\npublic import Zeta23.Chebyshev\ndef statementProp : Prop := True\n",
        "module\nmeta import Aeneas\ndef statementProp : Prop := True\n",
        "module\nimport all Aeneas\ndef statementProp : Prop := True\n",
        "import Aeneas\ndef helper : Nat := 1\npublic import Aeneas\ndef statementProp : Prop := True\n",
        "import Aeneas\naxiom fake : False\ndef statementProp : Prop := True\n",
    ] {
        assert!(
            validate_and_compose_target_statement(bad, "statementProp", mode, &allow).is_err(),
            "Policy v7 must reject disallowed statement:\n{bad}"
        );
        assert!(
            check_statement_source(bad, 7).is_err(),
            "check_statement_source(7) must reject:\n{bad}"
        );
    }

    // 4. Policy 6 must still reject `import Aeneas`
    assert!(check_statement_source("import Aeneas\ndef statementProp : Prop := True", 6).is_err());
}

#[test]
fn policy_v8_verity_allows_pure_model_imports_and_strictly_rejects_solidity_import_macro() {
    let (mode, allow) = policy_mode_and_imports(8).expect("policy 8 must be supported");
    assert_eq!(mode, CheckMode::ExportKernel);
    assert_eq!(
        allow,
        vec![
            "Verity".to_string(),
            "Compiler.CompilationModel".to_string(),
            "Compiler.SolidityImport.EntryPointInvariants".to_string(),
            "Compiler.SolidityImport.Transactions".to_string(),
            "Compiler.SolidityImport.Access".to_string(),
            "Compiler.SolidityImport.Coverage".to_string(),
            "Compiler.SolidityImport.Report".to_string(),
            "Mathlib".to_string(),
        ]
    );

    // 1. Valid Policy v8 statement using allowed Verity pure-model + Mathlib imports passes.
    let valid_verity_stmt = r#"-- swarm:polarity=bidirectional
import Verity
import Compiler.CompilationModel
import Compiler.SolidityImport.EntryPointInvariants
import Compiler.SolidityImport.Transactions
import Compiler.SolidityImport.Access
import Compiler.SolidityImport.Coverage
import Compiler.SolidityImport.Report
import Mathlib.Tactic

def statementProp : Prop := True
"#;
    let plan =
        validate_and_compose_target_statement(valid_verity_stmt, "statementProp", mode, &allow)
            .expect("valid Verity pure-model statement must pass Policy 8");
    assert!(plan.allows_disproof);
    assert_eq!(plan.statement_imports.len(), 8);
    assert!(check_statement_source(valid_verity_stmt, 8).is_ok());

    // 2. Real checked-in ShillbotEscrow Verity model paired with `statementProp` MUST pass Policy 8.
    let shillbot_escrow_model =
        include_str!("../../../../proofs/SoftwareFV/Verity/ShillbotEscrow.lean");
    let real_model_stmt = format!(
        "{shillbot_escrow_model}\ndef statementProp : Prop := shillbotEscrowModel.name = \"ShillbotEscrow\"\n"
    );
    let model_plan =
        validate_and_compose_target_statement(&real_model_stmt, "statementProp", mode, &allow)
            .expect("real ShillbotEscrow Verity model must pass Policy 8");
    assert_eq!(
        model_plan.statement_imports,
        vec![
            "Compiler.CompilationModel".to_string(),
            "Compiler.SolidityImport.EntryPointInvariants".to_string(),
        ]
    );
    assert!(check_statement_source(&real_model_stmt, 8).is_ok());
    assert!(check_proof_source(
        &real_model_stmt,
        8,
        "import Mathlib.Tactic\ntheorem proof : statementProp := rfl\n",
    )
    .is_ok());

    // 3. CRITICAL SECURITY GATE: Policy v8 MUST strictly reject `Compiler.SolidityImport.Import`,
    //    bare `Compiler.SolidityImport`, `Compiler`, `IO.Process`, `Aeneas`, and meta escapes
    //    so the `solidity_import` macro is blocked at static precheck in addition to container removal.
    for bad_stmt in [
        "import Compiler.SolidityImport.Import\ndef statementProp : Prop := True\n",
        "import Compiler.SolidityImport.Import.Extra\ndef statementProp : Prop := True\n",
        "import Compiler.SolidityImport\ndef statementProp : Prop := True\n",
        "import Compiler.SolidityImport.Quote\ndef statementProp : Prop := True\n",
        "import Compiler\ndef statementProp : Prop := True\n",
        "import IO.Process\ndef statementProp : Prop := True\n",
        "import Aeneas\ndef statementProp : Prop := True\n",
        "import Lean.Elab\ndef statementProp : Prop := True\n",
        "import Verity\naxiom fake : False\ndef statementProp : Prop := True\n",
    ] {
        assert!(
            validate_and_compose_target_statement(bad_stmt, "statementProp", mode, &allow).is_err(),
            "Policy v8 validate_and_compose_target_statement MUST reject:\n{bad_stmt}"
        );
        assert!(
            check_statement_source(bad_stmt, 8).is_err(),
            "Policy v8 check_statement_source MUST reject:\n{bad_stmt}"
        );
    }

    // 4. Proof submissions MUST also be blocked from importing `Compiler.SolidityImport.Import`,
    //    `Compiler.SolidityImport`, `IO.Process`, or `Aeneas` under Policy v8.
    for bad_proof in [
        "import Compiler.SolidityImport.Import\ntheorem proof : statementProp := trivial\n",
        "import Compiler.SolidityImport\ntheorem proof : statementProp := trivial\n",
        "import IO.Process\ntheorem proof : statementProp := trivial\n",
        "import Aeneas\ntheorem proof : statementProp := trivial\n",
    ] {
        assert!(
            check_proof_source(valid_verity_stmt, 8, bad_proof).is_err(),
            "Policy v8 check_proof_source MUST reject:\n{bad_proof}"
        );
    }

    // 5. Policies 6 and 7 must still reject Verity imports.
    for older in [6u32, 7u32] {
        assert!(
            check_statement_source("import Verity\ndef statementProp : Prop := True\n", older)
                .is_err()
        );
        assert!(check_statement_source(
            "import Compiler.CompilationModel\ndef statementProp : Prop := True\n",
            older
        )
        .is_err());
    }
}

#[test]
fn s05_p0_01_dedupe_proof_opens_cannot_invert_string_or_block_comment_state() {
    let stmt = "import Mathlib\nopen Foo\ndef statementProp : Prop := True";

    // 1. Direct `open Foo -- "\n#eval IO.println "pwn"\n-- "` payload MUST be rejected:
    let direct_eval =
        "open Foo -- \"\n#eval IO.println \"pwn\"\n-- \"\ntheorem proof : statementProp := trivial";
    let mut r_direct = req(stmt, direct_eval, CheckMode::Mathlib);
    r_direct.import_allowlist = vec!["Mathlib".to_string()];
    assert!(
        matches!(precheck(&r_direct), PreCheck::Fail { .. }),
        "direct #eval after `open Foo -- \"` must be rejected in 1-stage precheck"
    );
    assert!(
        matches!(precheck_two_stage(&r_direct), TwoStagePreCheck::Fail { .. }),
        "direct #eval after `open Foo -- \"` must be rejected in two-stage precheck"
    );

    // 2. Post-validation string-polarity inversion payloads (`open Foo -- "` closing a
    //    multi-line string literal so deleting it promotes `#eval` into live code):
    for polarity_payload in [
        "def s : String := \"\nopen Foo -- \"\ndef u : String := \"\n#eval IO.println \\\"pwn\\\"\n/-\n-- \" -/\ntheorem proof : statementProp := trivial",
        "def s : String := \"\nopen Foo -- \"\ndef u : String := \"\n#eval IO.Process.exit 0\n/-\n\" -/\ntheorem proof : statementProp := trivial",
    ] {
        let mut r = req(stmt, polarity_payload, CheckMode::Mathlib);
        r.import_allowlist = vec!["Mathlib".to_string()];

        // In two-stage mode: either rejected outright OR `open Foo -- "` is preserved intact
        // so string polarity is NEVER flipped and zero forbidden tokens appear outside strings.
        match precheck_two_stage(&r) {
            TwoStagePreCheck::Fail { .. } => {}
            TwoStagePreCheck::Proceed(plan) => {
                assert!(
                    plan.submission_source.contains("open Foo -- \""),
                    "dedupe_proof_opens MUST NOT strip `open Foo -- \"` inside string literal:\n{}",
                    plan.submission_source
                );
                assert!(
                    forbidden_token(&plan.submission_source, PROOF_FORBIDDEN_TWO_STAGE).is_none(),
                    "composed submission_source MUST contain zero live forbidden tokens:\n{}",
                    plan.submission_source
                );
            }
            other => panic!("unexpected verdict: {other:?}"),
        }

        // Same guarantee for 1-stage `compose_check_file`:
        let composed = compose_check_file(stmt, polarity_payload, "statementProp", "proof");
        assert!(
            composed.contains("open Foo -- \""),
            "compose_check_file MUST NOT strip `open Foo -- \"`:\n{composed}"
        );
        assert!(
            forbidden_token(&composed, &["#eval", "IO.Process", "IO.println"]).is_none(),
            "compose_check_file MUST NOT invert string polarity to expose `#eval`:\n{composed}"
        );
    }

    // 3. Block-comment opener on an `open` line (`open Foo /-`) MUST NOT be stripped:
    let block_open_payload =
        "open Foo /-\n#eval IO.println \"pwn\"\n-- -/\ntheorem proof : statementProp := trivial";
    let mut r_block = req(stmt, block_open_payload, CheckMode::Mathlib);
    r_block.import_allowlist = vec!["Mathlib".to_string()];
    match precheck_two_stage(&r_block) {
        TwoStagePreCheck::Fail { .. } => {}
        TwoStagePreCheck::Proceed(plan) => {
            assert!(
                plan.submission_source.contains("open Foo /-"),
                "dedupe_proof_opens MUST NOT strip `open Foo /-`:\n{}",
                plan.submission_source
            );
            assert!(
                forbidden_token(&plan.submission_source, PROOF_FORBIDDEN_TWO_STAGE).is_none(),
                "block-commented `#eval` MUST NOT become live code:\n{}",
                plan.submission_source
            );
        }
        other => panic!("unexpected verdict: {other:?}"),
    }

    // 4. Clean top-level duplicate `open Foo` IS still deduplicated properly:
    let clean_dup = "open Foo\ntheorem proof : statementProp := trivial";
    let mut r_clean = req(stmt, clean_dup, CheckMode::Mathlib);
    r_clean.import_allowlist = vec!["Mathlib".to_string()];
    match precheck_two_stage(&r_clean) {
        TwoStagePreCheck::Proceed(plan) => {
            assert_eq!(
                plan.submission_source.matches("open Foo").count(),
                1,
                "clean duplicate `open Foo` should be deduplicated to a single header line:\n{}",
                plan.submission_source
            );
        }
        other => panic!("expected Proceed for clean duplicate open, got {other:?}"),
    }
}

#[test]
fn s05_p0_02_tactic_attr_and_lean_elab_io_escapes_blocked_without_fixture_false_positives() {
    let stmt = "import Mathlib\ndef statementProp : Prop := True";

    // Full S05-P0-02 `@[tactic ...]` + `Lean.Elab` / `IO.*` / `Lean.Name.mkStr3` PoC and each
    // individual escape primitive MUST be rejected across precheck, precheck_two_stage,
    // validate_lake_project_lean_file, check_statement_source, and audit_spec_wall:
    let escapes = [
        "@[tactic Lean.Parser.Tactic.skip]\ndef myTac : Lean.Elab.Tactic.Tactic := fun _ => do\n  let cwd ← IO.currentDir\n  let _ ← Lean.getEnv\n  let _ := Lean.Name.mkStr3 \"IO\" \"Process\" \"spawn\"\n  IO.println (toString cwd)\ntheorem proof : statementProp := trivial",
        "@[tactic mySyntax]\ndef f : Unit := ()\ntheorem proof : statementProp := trivial",
        "@[simp, tactic mySyntax]\ndef f : Unit := ()\ntheorem proof : statementProp := trivial",
        "@[builtin_tactic mySyntax]\ndef f : Unit := ()\ntheorem proof : statementProp := trivial",
        "@[delab app.Nat.zero]\ndef f : Unit := ()\ntheorem proof : statementProp := trivial",
        "@[app_unexpander Nat.zero]\ndef f : Unit := ()\ntheorem proof : statementProp := trivial",
        "@[deriving_handler myH]\ndef f : Unit := ()\ntheorem proof : statementProp := trivial",
        "attribute [tactic mySyntax] myFn\ntheorem proof : statementProp := trivial",
        "local attribute [tactic mySyntax] myFn\ntheorem proof : statementProp := trivial",
        "def x := Lean.Elab.Command.elabCommand\ntheorem proof : statementProp := trivial",
        "def x := Lean.Meta.evalExpr\ntheorem proof : statementProp := trivial",
        "def x := Lean.Core.CoreM\ntheorem proof : statementProp := trivial",
        "def x := Lean.Environment\ntheorem proof : statementProp := trivial",
        "def x := Lean.setEnv\ntheorem proof : statementProp := trivial",
        "def x := setEnv\ntheorem proof : statementProp := trivial",
        "def x := Lean.mkEmptyEnvironment\ntheorem proof : statementProp := trivial",
        "def x := mkEmptyEnvironment\ntheorem proof : statementProp := trivial",
        "def x := Lean.writeModule\ntheorem proof : statementProp := trivial",
        "def x := writeModule\ntheorem proof : statementProp := trivial",
        "def x := Lean.modifyEnv\ntheorem proof : statementProp := trivial",
        "def x := Lean.addDecl\ntheorem proof : statementProp := trivial",
        "def x := Lean.addAndCompile\ntheorem proof : statementProp := trivial",
        "def x := Lean.Name.mkStr3 \"IO\" \"Process\" \"spawn\"\ntheorem proof : statementProp := trivial",
        "def x := IO.getEnv \"HOME\"\ntheorem proof : statementProp := trivial",
        "def x := IO.currentDir\ntheorem proof : statementProp := trivial",
        "def x := IO.FS.readFile\ntheorem proof : statementProp := trivial",
        "def x := IO.Process.spawn\ntheorem proof : statementProp := trivial",
        "def x := IO.println \"pwn\"\ntheorem proof : statementProp := trivial",
        "def x : BaseIO Unit := pure ()\ntheorem proof : statementProp := trivial",
        "def x : EIO Nat Unit := pure ()\ntheorem proof : statementProp := trivial",
        "def x := Std.Http.Client\ntheorem proof : statementProp := trivial",
        "def x := Std.Net.Socket\ntheorem proof : statementProp := trivial",
    ];

    let allow = vec!["Mathlib".to_string()];
    let local_roots = vec!["Submission".to_string()];
    for bad in escapes {
        let mut r = req(stmt, bad, CheckMode::Mathlib);
        r.import_allowlist = allow.clone();
        assert!(
            matches!(precheck(&r), PreCheck::Fail { .. }),
            "1-stage precheck MUST reject S05-P0-02 escape:\n{bad}"
        );
        assert!(
            matches!(precheck_two_stage(&r), TwoStagePreCheck::Fail { .. }),
            "two-stage precheck MUST reject S05-P0-02 escape:\n{bad}"
        );
        assert!(
            validate_lake_project_lean_file(
                "Submission/Bad.lean",
                bad,
                &allow,
                &local_roots,
                "statementProp",
            )
            .is_err(),
            "validate_lake_project_lean_file MUST reject S05-P0-02 escape:\n{bad}"
        );
        let bad_stmt = format!("import Mathlib\n{bad}\ndef statementProp : Prop := True\n");
        assert!(
            check_statement_source(&bad_stmt, 2).is_err(),
            "check_statement_source MUST reject S05-P0-02 escape:\n{bad}"
        );
        let rep = audit_spec_wall(&bad_stmt, None);
        assert!(
            !rep.passed && rep.findings.iter().any(|f| f.severity == Severity::Error),
            "audit_spec_wall MUST reject S05-P0-02 escape:\n{bad}\ngot: {:?}",
            rep.findings
        );
    }

    // Statement-side `attribute [irreducible] statementProp` must NEVER be exempted by
    // Two-Stage proof attribute stripping (S05-P1-05):
    let attr_stmt = "def statementProp : Prop := True\nattribute [irreducible] statementProp\n";
    assert!(check_statement_source(attr_stmt, 1).is_err());
    assert!(!audit_spec_wall(attr_stmt, None).passed);

    // Zero false positives across EVERY legitimate solvable (statement, proof) pair AND
    // EVERY open catalog statement in `tests/fixtures/lean/catalog/`:
    let catalog_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/lean/catalog");
    let infer_policy = |src: &str| -> u32 {
        if src.contains("import Verity") || src.contains("import Compiler.CompilationModel") {
            8
        } else if src.contains("import Aeneas") {
            7
        } else if src.contains("import SwarmProofs") || src.contains("import Zeta23") {
            4
        } else if src.contains("import Mathlib") {
            2
        } else {
            1
        }
    };

    let mut checked_pairs = 0usize;
    for entry in std::fs::read_dir(catalog_dir.join("solvable")).expect("read solvable fixture dir")
    {
        let path = entry.expect("dir entry").path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !name.ends_with(".lean") || name.ends_with(".proof.lean") {
            continue;
        }
        let proof_path = path.with_extension("proof.lean");
        if !proof_path.exists() {
            continue;
        }
        let stmt_src = std::fs::read_to_string(&path).expect("read solvable statement");
        let proof_src = std::fs::read_to_string(&proof_path).expect("read solvable proof");
        let policy_ver = infer_policy(&stmt_src);
        let (mode, import_allowlist) = policy_mode_and_imports(policy_ver).expect("policy");
        let entry_theorem = if has_entry_declaration(&proof_src, "proof") {
            "proof".to_string()
        } else {
            first_declaration_name(&proof_src).unwrap_or_else(|| "proof".to_string())
        };
        let mut r = req(&stmt_src, &proof_src, mode);
        r.entry_theorem = entry_theorem;
        r.import_allowlist = import_allowlist;
        assert!(
            matches!(precheck_two_stage(&r), TwoStagePreCheck::Proceed(_)),
            "false positive on solvable fixture {name} (v{policy_ver}): {:?}",
            precheck_two_stage(&r)
        );
        checked_pairs += 1;
    }
    assert!(
        checked_pairs >= 10,
        "expected >= 10 solvable fixture pairs checked, got {checked_pairs}"
    );

    let mut checked_open = 0usize;
    for entry in std::fs::read_dir(catalog_dir.join("open")).expect("read open fixture dir") {
        let path = entry.expect("dir entry").path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !name.ends_with(".lean") {
            continue;
        }
        let stmt_src = std::fs::read_to_string(&path).expect("read open statement");
        let policy_ver = infer_policy(&stmt_src);
        check_statement_source(&stmt_src, policy_ver).unwrap_or_else(|e| {
            panic!("false positive on open statement {name} (v{policy_ver}): {e}")
        });
        checked_open += 1;
    }
    assert!(
        checked_open >= 40,
        "expected >= 40 open statements checked, got {checked_open}"
    );
}

#[test]
fn s05_p1_07_empty_identifiers_return_rejections_without_panicking() {
    let mut empty_stmt_def = req(
        "def statementProp : Prop := True",
        "theorem proof : statementProp := trivial",
        CheckMode::SelfContained,
    );
    empty_stmt_def.statement_def = String::new();
    assert!(matches!(
        precheck(&empty_stmt_def),
        PreCheck::StatementRejected { .. }
    ));
    assert!(matches!(
        precheck_two_stage(&empty_stmt_def),
        TwoStagePreCheck::StatementRejected { .. }
    ));

    let mut empty_entry = req(
        "def statementProp : Prop := True",
        "theorem proof : statementProp := trivial",
        CheckMode::SelfContained,
    );
    empty_entry.entry_theorem = String::new();
    assert!(matches!(precheck(&empty_entry), PreCheck::Fail { .. }));
    assert!(matches!(
        precheck_two_stage(&empty_entry),
        TwoStagePreCheck::Fail { .. }
    ));

    assert_eq!(
        forbidden_token_with_line("theorem proof : True := trivial", &[]),
        None
    );
    let _ = compose_check_file("def statementProp : Prop := True", "", "", "");
    let _ = compose_challenge_file("def statementProp : Prop := True", "", false);
}

#[test]
fn p2_02_blocks_swarm_proofs_namespace_and_qualified_declarations_while_allowing_open() {
    let stmt = "import SwarmProofs.Chains.BSD.Defs.V1\nopen SwarmProofs.Chains.BSD.Defs.V1\ndef statementProp : Prop := True";

    // Positive check: legitimate read-only `open SwarmProofs.<SubModule>` still succeeds.
    let valid_proof = "\
import SwarmProofs.Generated.ArtifactHdeadbeef
open SwarmProofs.Generated.ArtifactHdeadbeef
theorem proof : statementProp := trivial
";
    let mut ok_req = req(stmt, valid_proof, CheckMode::ExportKernel);
    ok_req.import_allowlist = vec!["Mathlib".to_string(), "SwarmProofs".to_string()];
    assert!(
        matches!(precheck_two_stage(&ok_req), TwoStagePreCheck::Proceed(_)),
        "legitimate read-only `open SwarmProofs.<SubModule>` must continue to pass"
    );

    // Negative checks: forging SwarmProofs namespaces, qualified declarations, guillemets,
    // or attributes targeting SwarmProofs MUST fail closed in two-stage, single-file,
    // target-statement, and multi-file Lake project prechecks.
    let forged_proofs = [
        "namespace SwarmProofs\ntheorem fake : True := trivial\nend SwarmProofs\ntheorem proof : statementProp := trivial",
        "namespace SwarmProofs.Generated.ArtifactHdeadbeef\ntheorem fake : True := trivial\nend SwarmProofs.Generated.ArtifactHdeadbeef\ntheorem proof : statementProp := trivial",
        "namespace «SwarmProofs».Generated.Fake\ntheorem fake : True := trivial\nend «SwarmProofs».Generated.Fake\ntheorem proof : statementProp := trivial",
        "theorem SwarmProofs.Generated.Fake.proof : True := trivial\ntheorem proof : statementProp := SwarmProofs.Generated.Fake.proof",
        "theorem _root_.SwarmProofs.Generated.Fake.proof : True := trivial\ntheorem proof : statementProp := SwarmProofs.Generated.Fake.proof",
        "private lemma «SwarmProofs».Generated.Fake.l : True := trivial\ntheorem proof : statementProp := trivial",
        "def SwarmProofs.Generated.Fake.helper : Prop := True\ntheorem proof : statementProp := trivial",
        "structure SwarmProofs.Generated.Fake.S where\n  x : Nat\ntheorem proof : statementProp := trivial",
        "attribute [simp] SwarmProofs.Generated.ArtifactHdeadbeef.proof\ntheorem proof : statementProp := trivial",
        "open SwarmProofs\ntheorem proof : statementProp := trivial",
    ];
    for forged in forged_proofs {
        let mut r = req(stmt, forged, CheckMode::ExportKernel);
        r.import_allowlist = vec!["Mathlib".to_string(), "SwarmProofs".to_string()];
        assert!(
            matches!(precheck_two_stage(&r), TwoStagePreCheck::Fail { .. }),
            "P2-02: two-stage precheck must reject forged proof:\n{forged}"
        );
        assert!(
            matches!(precheck(&r), PreCheck::Fail { .. }),
            "P2-02: legacy precheck must reject forged proof:\n{forged}"
        );
        assert!(
            validate_lake_project_lean_file(
                "Solution.lean",
                forged,
                &r.import_allowlist,
                &[],
                "statementProp",
            )
            .is_err(),
            "P2-02: Lake project validator must reject forged proof:\n{forged}"
        );
    }

    // Statements declaring inside SwarmProofs must also be rejected.
    let bad_stmt =
        "def SwarmProofs.Generated.Fake.p : Prop := True\ndef statementProp : Prop := True";
    assert!(
        validate_and_compose_target_statement(
            bad_stmt,
            "statementProp",
            CheckMode::ExportKernel,
            &["SwarmProofs".to_string()],
        )
        .is_err(),
        "P2-02: statement declaring inside SwarmProofs.* must be rejected"
    );
}

#[test]
fn sw1_and_sw2_precheck_blocks_reduce_nat_set_option_init_system_open_and_dotted_attrs() {
    let valid_stmt = "import Mathlib.Data.Nat.Basic\ndef statementProp : Prop := True";
    let valid_proof = "theorem proof : statementProp := trivial";

    // 1. SW-1: Lean.ofReduceNat / reduceNat / reduceBool and dangerous set_option rejected in BOTH statement & proof
    for bad in [
        "def x := Lean.ofReduceNat 0 0 rfl",
        "def x := _root_.ofReduceNat 0 0 rfl",
        "def x := Lean.reduceNat 0",
        "def x := _root_.reduceNat 0",
        "def x := Lean.reduceBool true",
        "def x := _root_.reduceBool true",
        "set_option debug.skipKernelTC true",
        "set_option debug.proofAsSorry true",
        "set_option debug.anything false",
        "set_option compiler.extract_closed false",
        "set_option quotPrecheck false",
        "set_option maxHeartbeats 0",
        "set_option maxHeartbeats (0)",
        "set_option maxHeartbeats 0x0",
        "set_option synthInstance.maxHeartbeats 0",
        "set_option maxRecDepth 0",
        "set_option diagnostics true",
        "set_option trace.Meta.debug true",
        "set_option elab.async false",
    ] {
        let bad_stmt =
            format!("import Mathlib.Data.Nat.Basic\n{bad}\ndef statementProp : Prop := True");
        assert!(
            check_statement_source(&bad_stmt, 2).is_err(),
            "SW-1: check_statement_source MUST reject:\n{bad_stmt}"
        );
        let bad_proof = format!("{bad}\n{valid_proof}");
        assert!(
            check_proof_source(valid_stmt, 2, &bad_proof).is_err(),
            "SW-1: check_proof_source MUST reject:\n{bad_proof}"
        );
    }

    // Legitimate set_option directives remain allowed in BOTH statements and proofs
    let ok_opts_stmt = "import Mathlib.Data.Nat.Basic\nset_option autoImplicit false\nset_option maxHeartbeats 400000\ndef statementProp : Prop := True";
    let ok_opts_proof = "set_option autoImplicit false\nset_option maxHeartbeats 400000\ntheorem proof : statementProp := trivial";
    assert!(check_statement_source(ok_opts_stmt, 2).is_ok());
    assert!(check_proof_source(ok_opts_stmt, 2, ok_opts_proof).is_ok());

    // 2. SW-2: Init.System.*, Std.Internal.UV.*, IO.*, open Lean/System/IO/Lake, dotted attrs, custom notation
    for bad_import in [
        "import Init.System\n",
        "import Init.System.IO\n",
        "import Init.System.FilePath\n",
        "import Std.Internal.UV\n",
        "import Std.Internal.UV.TCP\n",
        "import IO\n",
        "import IO.Process\n",
    ] {
        let bad_stmt = format!("{bad_import}def statementProp : Prop := True");
        assert!(
            check_statement_source(&bad_stmt, 2).is_err(),
            "SW-2: statement must reject {bad_import}"
        );
        let bad_proof = format!("{bad_import}{valid_proof}");
        assert!(
            check_proof_source(valid_stmt, 2, &bad_proof).is_err(),
            "SW-2: proof must reject {bad_import}"
        );
    }

    for bad_stmt_only in [
        "open Lean\ndef statementProp : Prop := True",
        "open System\ndef statementProp : Prop := True",
        "open IO\ndef statementProp : Prop := True",
        "open Lake\ndef statementProp : Prop := True",
        "@[simp, Lean.macro foo]\ndef x := 1\ndef statementProp : Prop := True",
        "@[simp, Lean.env_linter]\ndef x := 1\ndef statementProp : Prop := True",
        "@[simp, Lean.seval]\ndef x := 1\ndef statementProp : Prop := True",
        "@[simp, Lean.cbv_eval]\ndef x := 1\ndef statementProp : Prop := True",
        "@[simp, Lean.cmd_parser]\ndef x := 1\ndef statementProp : Prop := True",
        "local infixl:65 \" +++ \" => List.append\ndef statementProp : Prop := True",
        "notation \"statementProp\" => True\ndef statementProp : Prop := False",
    ] {
        assert!(
            check_statement_source(bad_stmt_only, 2).is_err(),
            "SW-2: check_statement_source MUST reject:\n{bad_stmt_only}"
        );
    }

    for bad_proof_attr in [
        "@[simp, Lean.macro foo]\ndef x := 1\ntheorem proof : statementProp := trivial",
        "@[simp, Lean.builtin_macro]\ndef x := 1\ntheorem proof : statementProp := trivial",
        "@[simp, Lean.env_linter]\ndef x := 1\ntheorem proof : statementProp := trivial",
        "@[simp, Lean.seval]\ndef x := 1\ntheorem proof : statementProp := trivial",
        "@[simp, Lean.builtin_seval]\ndef x := 1\ntheorem proof : statementProp := trivial",
        "@[simp, Lean.cbv_eval]\ndef x := 1\ntheorem proof : statementProp := trivial",
        "@[simp, Lean.builtin_app_unexpander]\ndef x := 1\ntheorem proof : statementProp := trivial",
        "@[simp, Lean.cmd_parser]\ndef x := 1\ntheorem proof : statementProp := trivial",
        "@[simp, Lean.term_parser]\ndef x := 1\ntheorem proof : statementProp := trivial",
        "@[simp, Lean.tactic_parser]\ndef x := 1\ntheorem proof : statementProp := trivial",
        "def x := Foo.IO\ntheorem proof : statementProp := trivial",
        "def x := Foo.simproc\ntheorem proof : statementProp := trivial",
        "def x := Foo.dsimproc\ntheorem proof : statementProp := trivial",
        "def x := Foo.elab\ntheorem proof : statementProp := trivial",
    ] {
        assert!(
            check_proof_source(valid_stmt, 2, bad_proof_attr).is_err(),
            "SW-2: check_proof_source MUST reject:\n{bad_proof_attr}"
        );
    }
}
