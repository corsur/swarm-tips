use super::{allowlist, ok_run};
use crate::*;

#[test]
fn axiom_free_proof_passes() {
    let run = ok_run("'swarm_verify_guard' does not depend on any axioms\n");
    assert!(evaluate_lean_output(&run, &allowlist()).passed);
}

#[test]
fn allowlisted_axioms_pass_and_are_returned() {
    let run =
        ok_run("'swarm_verify_guard' depends on axioms: [propext, Classical.choice, Quot.sound]\n");
    let outcome = evaluate_lean_output(&run, &allowlist());
    assert!(outcome.passed, "{}", outcome.detail);
    assert_eq!(
        outcome.axioms,
        vec!["propext", "Classical.choice", "Quot.sound"]
    );
}

#[test]
fn sorry_ax_fails() {
    let run = ok_run(
        "Check.lean:2:8: warning: declaration uses `sorry`\n\
         'swarm_verify_guard' depends on axioms: [sorryAx]\n",
    );
    assert!(!evaluate_lean_output(&run, &allowlist()).passed);
}

/// RED-TEAM: `native_decide` in the proof survives the token scan (it is
/// not in PROOF_FORBIDDEN) and RUNS, but yields `Lean.ofReduceBool`, which
/// is outside the allow-list → scored 0. The point of the isolation work is
/// that this arbitrary code runs in the credential-less runner, so running
/// it buys the attacker nothing.
#[test]
fn redteam_native_decide_axiom_fails() {
    let run = ok_run("'swarm_verify_guard' depends on axioms: [Lean.ofReduceBool]\n");
    let outcome = evaluate_lean_output(&run, &allowlist());
    assert!(!outcome.passed);
    assert!(outcome.detail.contains("Lean.ofReduceBool"), "{outcome:?}");
}

#[test]
fn custom_axiom_fails() {
    let run = ok_run("'swarm_verify_guard' depends on axioms: [propext, badAxiom]\n");
    assert!(!evaluate_lean_output(&run, &allowlist()).passed);
}

#[test]
fn nonzero_exit_fails() {
    let run = LeanRun {
        timed_out: false,
        exit_ok: false,
        output: "Check.lean:2:33: error: Type mismatch".to_string(),
    };
    assert!(!evaluate_lean_output(&run, &allowlist()).passed);
}

#[test]
fn timeout_fails() {
    let run = LeanRun {
        timed_out: true,
        exit_ok: false,
        output: String::new(),
    };
    let outcome = evaluate_lean_output(&run, &allowlist());
    assert!(!outcome.passed);
    assert!(outcome.detail.contains("wall-clock"), "{outcome:?}");
}

/// RED-TEAM: a proof that forges a guard line (e.g. via elaboration-time
/// IO) yields TWO matching lines — must fail even with exit 0.
#[test]
fn redteam_duplicated_guard_line_fails_forged_output() {
    let run = ok_run(
        "'swarm_verify_guard' does not depend on any axioms\n\
         'swarm_verify_guard' does not depend on any axioms\n",
    );
    assert!(!evaluate_lean_output(&run, &allowlist()).passed);
}

#[test]
fn missing_guard_line_fails() {
    let run = ok_run("'proof' does not depend on any axioms\n");
    assert!(!evaluate_lean_output(&run, &allowlist()).passed);
}

#[test]
fn parse_axioms_extracts_names() {
    assert_eq!(
        parse_axioms("'swarm_verify_guard' depends on axioms: [propext, Quot.sound]"),
        vec!["propext".to_string(), "Quot.sound".to_string()]
    );
    assert!(parse_axioms("'swarm_verify_guard' does not depend on any axioms").is_empty());
}

#[test]
fn stage_b_export_and_nanoda_accept_clean_and_zero_axiom_and_reject_spoofs_and_bad_axioms() {
    let allow = allowlist();
    let nanoda_ok = LeanRun {
        timed_out: false,
        exit_ok: true,
        output: "Checked 12 declarations with no errors\n".to_string(),
    };

    // 1. Clean 0-axiom positive NDJSON export passes (`guard_is_disproof == false`):
    let zero_ax_ndjson = r#"{"meta":{"format":{"version":"3.1.0"}}}
{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"hints":{"regular":1},"safety":"safe"}}
{"thm":{"name":3,"levelParams":[],"type":1,"value":0}}
"#;
    let ins0 = inspect_lean4export(zero_ax_ndjson, &allow).expect("valid positive export");
    assert!(!ins0.guard_is_disproof);
    let eval0 = evaluate_stage_b_with_polarity(zero_ax_ndjson, &nanoda_ok, &allow, false);
    assert!(eval0.passed, "{}", eval0.detail);
    assert!(eval0.axioms.is_empty());
    // Positive export MUST fail if disproof polarity was expected:
    let eval0_wrong_pol = evaluate_stage_b_with_polarity(zero_ax_ndjson, &nanoda_ok, &allow, true);
    assert!(!eval0_wrong_pol.passed);
    assert!(
        eval0_wrong_pol.detail.contains("polarity mismatch"),
        "{}",
        eval0_wrong_pol.detail
    );

    // 2. Clean standard-axiom NDJSON export ({propext, Classical.choice, Quot.sound}) passes:
    let std_ax_ndjson = r#"{"in":1,"str":{"pre":0,"str":"propext"}}
{"in":2,"str":{"pre":0,"str":"Classical"}}
{"in":3,"str":{"pre":2,"str":"choice"}}
{"in":4,"str":{"pre":0,"str":"Quot"}}
{"in":5,"str":{"pre":4,"str":"sound"}}
{"in":6,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":7,"str":{"pre":6,"str":"statementProp"}}
{"in":8,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":7,"us":[]}}
{"axiom":{"name":1,"levelParams":[],"type":0,"isUnsafe":false}}
{"axiom":{"name":3,"levelParams":[],"type":0,"isUnsafe":false}}
{"axiom":{"name":5,"levelParams":[],"type":0,"isUnsafe":false}}
{"def":{"name":7,"levelParams":[],"type":0,"value":0,"hints":{"regular":1},"safety":"safe"}}
{"thm":{"name":8,"levelParams":[],"type":1,"value":0}}
"#;
    let eval_std = evaluate_stage_b(std_ax_ndjson, &nanoda_ok, &allow);
    assert!(eval_std.passed, "{}", eval_std.detail);
    assert_eq!(
        eval_std.axioms,
        vec!["propext", "Classical.choice", "Quot.sound"]
    );

    // 3. Reject `sorryAx`, `Lean.ofReduceBool`, `Lean.trustCompiler`, and custom axioms:
    for (bad_parent, bad_leaf) in [
        ("", "sorryAx"),
        ("Lean", "ofReduceBool"),
        ("Lean", "trustCompiler"),
        ("User", "cheatAxiom"),
    ] {
        let export_bad = if bad_parent.is_empty() {
            format!(
                r#"{{"in":1,"str":{{"pre":0,"str":"{bad_leaf}"}}}}
{{"in":2,"str":{{"pre":0,"str":"SwarmVerifyTarget"}}}}
{{"in":3,"str":{{"pre":2,"str":"statementProp"}}}}
{{"in":4,"str":{{"pre":0,"str":"swarm_verify_guard"}}}}
{{"ie":0,"sort":0}}
{{"ie":1,"const":{{"name":3,"us":[]}}}}
{{"axiom":{{"name":1,"levelParams":[],"type":0,"isUnsafe":false}}}}
{{"def":{{"name":3,"levelParams":[],"type":0,"value":0,"safety":"safe"}}}}
{{"thm":{{"name":4,"levelParams":[],"type":1,"value":0}}}}
"#
            )
        } else {
            format!(
                r#"{{"in":1,"str":{{"pre":0,"str":"{bad_parent}"}}}}
{{"in":2,"str":{{"pre":1,"str":"{bad_leaf}"}}}}
{{"in":3,"str":{{"pre":0,"str":"SwarmVerifyTarget"}}}}
{{"in":4,"str":{{"pre":3,"str":"statementProp"}}}}
{{"in":5,"str":{{"pre":0,"str":"swarm_verify_guard"}}}}
{{"ie":0,"sort":0}}
{{"ie":1,"const":{{"name":4,"us":[]}}}}
{{"axiom":{{"name":2,"levelParams":[],"type":0,"isUnsafe":false}}}}
{{"def":{{"name":4,"levelParams":[],"type":0,"value":0,"safety":"safe"}}}}
{{"thm":{{"name":5,"levelParams":[],"type":1,"value":0}}}}
"#
            )
        };
        // Even if a misconfigured caller included `sorryAx` in allowlist, ALWAYS_FORBIDDEN_AXIOMS rejects it:
        let mut permissive = allow.clone();
        permissive.push("sorryAx".to_string());
        let bad_eval = evaluate_stage_b(&export_bad, &nanoda_ok, &permissive);
        assert!(!bad_eval.passed, "must reject {bad_parent}.{bad_leaf}");
        assert!(bad_eval.detail.contains(bad_leaf), "{}", bad_eval.detail);
    }

    // 4. Reject unsafe declaration in export:
    let unsafe_ndjson = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"unsafe"}}
{"thm":{"name":3,"levelParams":[],"type":1,"value":0}}
"#;
    let eval_unsafe = evaluate_stage_b(unsafe_ndjson, &nanoda_ok, &allow);
    assert!(!eval_unsafe.passed);
    assert!(
        eval_unsafe.detail.contains("safety"),
        "{}",
        eval_unsafe.detail
    );

    // 5. Reject missing `swarm_verify_guard` or missing `SwarmVerifyTarget.statementProp`:
    let no_guard = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"ie":0,"sort":0}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
"#;
    assert!(!evaluate_stage_b(no_guard, &nanoda_ok, &allow).passed);

    let no_target = r#"{"in":1,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"thm":{"name":1,"levelParams":[],"type":0,"value":0}}
"#;
    assert!(!evaluate_stage_b(no_target, &nanoda_ok, &allow).passed);

    // 6. Legacy non-JSON `#NS` / `#AX` text export format MUST be rejected fail-closed (P0-02):
    let text_legacy = "1 #NS 0 propext\n2 #NS 0 SwarmVerifyTarget\n3 #NS 2 statementProp\n4 #NS 0 swarm_verify_guard\n#AX 1 0\n#DEF 3 0 0\n#THM 4 3 0\n";
    let eval_text = evaluate_stage_b(text_legacy, &nanoda_ok, &allow);
    assert!(
        !eval_text.passed,
        "legacy text format must be rejected fail-closed"
    );
    assert!(eval_text.detail.contains("NDJSON"), "{}", eval_text.detail);

    // 7. Reject nanoda 0-declaration or skipped-axiom runs, and enforce `print_axioms: false`:
    let cfg_val = serde_json::to_value(NanodaConfig::strict("/tmp/export.ndjson", &allow))
        .expect("serialize NanodaConfig");
    assert_eq!(cfg_val["print_axioms"], serde_json::json!(false));
    assert_eq!(
        cfg_val["unpermitted_axiom_hard_error"],
        serde_json::json!(true)
    );
    let nanoda_zero = LeanRun {
        timed_out: false,
        exit_ok: true,
        output: "Checked 0 declarations with no errors\n".to_string(),
    };
    assert!(!evaluate_stage_b(zero_ax_ndjson, &nanoda_zero, &allow).passed);
}

#[test]
fn p0_02_stage_b_enforces_exact_guard_kernel_type_thm_kind_empty_level_params_and_polarity() {
    let allow = allowlist();
    let nanoda_ok = LeanRun {
        timed_out: false,
        exit_ok: true,
        output: "Checked 4 declarations with no errors\n".to_string(),
    };

    // 1. Valid disproof (`app(const(Not, []), const(SwarmVerifyTarget.statementProp, []))`)
    //    passes ONLY when `expected_disproof == true`:
    let valid_disproof = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"Not"}}
{"in":4,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"ie":2,"const":{"name":3,"us":[]}}
{"ie":3,"app":{"fn":2,"arg":1}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":4,"levelParams":[],"type":3,"value":0}}
"#;
    let ins_disproof = inspect_lean4export_with_polarity(valid_disproof, &allow, true)
        .expect("valid disproof export must pass when expected_disproof=true");
    assert!(ins_disproof.guard_is_disproof);
    assert!(evaluate_stage_b_with_polarity(valid_disproof, &nanoda_ok, &allow, true).passed);

    // Disproof MUST be rejected on a positive-only task (`expected_disproof == false`):
    let err_disproof_on_pos = inspect_lean4export_with_polarity(valid_disproof, &allow, false)
        .expect_err("disproof export must fail when expected_disproof=false");
    assert!(
        err_disproof_on_pos.contains("polarity mismatch"),
        "{err_disproof_on_pos}"
    );

    // Auto-polarity mode accepts disproofs ONLY when `allows_disproof == true` (bidirectional)
    // and accepts positive proofs regardless of `allows_disproof`:
    let valid_pos = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":3,"levelParams":[],"type":1,"value":0}}
"#;
    let auto_bidir_disproof = inspect_lean4export_auto_polarity(valid_disproof, &allow, true)
        .expect("bidirectional auto-polarity must accept disproof");
    assert!(auto_bidir_disproof.guard_is_disproof);

    let auto_bidir_pos = inspect_lean4export_auto_polarity(valid_pos, &allow, true)
        .expect("bidirectional auto-polarity must accept positive proof");
    assert!(!auto_bidir_pos.guard_is_disproof);

    let auto_pos_only_pos = inspect_lean4export_auto_polarity(valid_pos, &allow, false)
        .expect("prove-true auto-polarity must accept positive proof");
    assert!(!auto_pos_only_pos.guard_is_disproof);

    let auto_pos_only_disproof = inspect_lean4export_auto_polarity(valid_disproof, &allow, false)
        .expect_err("prove-true auto-polarity MUST reject disproof");
    assert!(
        auto_pos_only_disproof.contains("polarity mismatch")
            && auto_pos_only_disproof.contains("swarm:polarity=bidirectional"),
        "{auto_pos_only_disproof}"
    );

    // JobResult.is_disproof defaults to false when omitted in legacy JSON and round-trips when true:
    let legacy_json = r#"{"verdict":"pass","axioms":[],"detail":"ok"}"#;
    let decoded: JobResult = serde_json::from_str(legacy_json).expect("decode legacy JobResult");
    assert!(!decoded.is_disproof);
    let mut disproof_res = JobResult::pass(vec![], 4, vec![], 12, "disproof ok");
    disproof_res.is_disproof = true;
    let encoded = serde_json::to_string(&disproof_res).expect("encode disproof JobResult");
    assert!(encoded.contains("\"is_disproof\":true"), "{encoded}");
    let roundtrip: JobResult = serde_json::from_str(&encoded).expect("decode disproof JobResult");
    assert!(roundtrip.is_disproof);

    // 2. Forged tautology `thm swarm_verify_guard : statementProp → statementProp`
    //    (uses zero axioms AND references SwarmVerifyTarget.statementProp in DAG!) MUST FAIL:
    let forged_tautology = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"in":4,"str":{"pre":0,"str":"h"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"ie":2,"forallE":{"name":4,"type":1,"body":1,"binderInfo":"default"}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":3,"levelParams":[],"type":2,"value":0}}
"#;
    let err_taut = inspect_lean4export(forged_tautology, &allow)
        .expect_err("forged forallE tautology guard must be rejected");
    assert!(err_taut.contains("invalid kernel type"), "{err_taut}");

    // 3. Forged double negation `Not (Not SwarmVerifyTarget.statementProp)` MUST FAIL:
    let forged_double_not = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"Not"}}
{"in":4,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"ie":2,"const":{"name":3,"us":[]}}
{"ie":3,"app":{"fn":2,"arg":1}}
{"ie":4,"app":{"fn":2,"arg":3}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":4,"levelParams":[],"type":4,"value":0}}
"#;
    assert!(inspect_lean4export(forged_double_not, &allow).is_err());

    // 4. Forged `def swarm_verify_guard` (non-`thm`) MUST FAIL:
    let forged_def_guard = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"def":{"name":3,"levelParams":[],"type":1,"value":0,"safety":"safe"}}
"#;
    let err_def = inspect_lean4export(forged_def_guard, &allow)
        .expect_err("def swarm_verify_guard must be rejected");
    assert!(err_def.contains("must be a `thm`"), "{err_def}");

    // 5. Forged `thm swarm_verify_guard` with non-empty `levelParams` MUST FAIL:
    let forged_level_params = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"in":4,"str":{"pre":0,"str":"u"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":3,"levelParams":[4],"type":1,"value":0}}
"#;
    let err_lp = inspect_lean4export(forged_level_params, &allow)
        .expect_err("non-empty levelParams on guard must be rejected");
    assert!(err_lp.contains("levelParams"), "{err_lp}");

    // 6. Forged universe-polymorphic `const(SwarmVerifyTarget.statementProp, [1])` MUST FAIL:
    let forged_const_us = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"il":1,"succ":0}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[1]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":3,"levelParams":[],"type":1,"value":0}}
"#;
    assert!(inspect_lean4export(forged_const_us, &allow).is_err());

    // 7. Forged `axiom` smuggled on the same JSON line as an `"in"` name record MUST FAIL:
    let smuggled_same_line = r#"{"in":1,"str":{"pre":0,"str":"sorryAx"},"axiom":{"name":1,"levelParams":[],"type":0,"isUnsafe":false}}
{"in":2,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":3,"str":{"pre":2,"str":"statementProp"}}
{"in":4,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":3,"us":[]}}
{"def":{"name":3,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":4,"levelParams":[],"type":1,"value":0}}
"#;
    let err_smuggle = inspect_lean4export(smuggled_same_line, &allow)
        .expect_err("axiom smuggled on same line as `in` must be rejected");
    assert!(err_smuggle.contains("sorryAx"), "{err_smuggle}");
}

#[test]
fn parse_lean_diagnostics_preserves_multiline_goals_and_adjusts_submission_lines() {
    let req = CheckRequest {
        statement: "import Mathlib\nopen Real\ndef statementProp : Prop := True".to_string(),
        proof: "import Mathlib\n\ntheorem proof : statementProp := by\n  exact missing_lemma\n"
            .to_string(),
        statement_def: "statementProp".to_string(),
        entry_theorem: "proof".to_string(),
        axiom_allowlist: vec!["propext".to_string()],
        max_build_secs: 60,
        max_build_mem_mb: 4096,
        mode: CheckMode::Mathlib,
        import_allowlist: vec!["Mathlib".to_string()],
    };
    let plan = match precheck_two_stage(&req) {
        TwoStagePreCheck::Proceed(p) => p,
        other => panic!("expected Proceed, got {other:?}"),
    };
    // Header in Submission.lean is:
    // 1: import TargetStatement
    // 2: open Real
    // 3: (blank)
    // 4: (blank from proof line 2)
    // 5: theorem proof : statementProp := by (proof line 3)
    // 6:   exact missing_lemma               (proof line 4)
    assert_eq!(plan.submission_line_delta, -2);

    let lean_stderr = "\
/tmp/work/Submission.lean:6:8: error: unknown identifier 'missing_lemma'
/tmp/work/Submission.lean:5:34: error: unsolved goals
⊢ True
/tmp/work/Check.lean:4:1: warning: unused variable
";
    let diags = parse_lean_diagnostics(lean_stderr, plan.submission_line_delta);
    assert_eq!(diags.len(), 3);
    assert_eq!(diags[0].file, "Submission.lean");
    assert_eq!(diags[0].line, 4);
    assert_eq!(diags[0].column, 8);
    assert_eq!(diags[0].severity, "error");
    assert_eq!(diags[0].message, "unknown identifier 'missing_lemma'");

    assert_eq!(diags[1].line, 3);
    assert!(diags[1].message.contains("unsolved goals"));
    assert!(diags[1].message.contains("⊢ True"));

    // Non-Submission files are NOT line-shifted.
    assert_eq!(diags[2].file, "Check.lean");
    assert_eq!(diags[2].line, 4);
    assert_eq!(diags[2].severity, "warning");
}

#[test]
fn inspect_lean4export_extracts_used_swarm_proofs_from_kernel_dag() {
    let ndjson = r#"{"meta":{"format":{"version":"3.1.0"}}}
{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"in":4,"str":{"pre":0,"str":"SwarmProofs"}}
{"in":5,"str":{"pre":4,"str":"Generated"}}
{"in":6,"str":{"pre":5,"str":"LemmaB"}}
{"in":7,"str":{"pre":6,"str":"proof"}}
{"in":8,"str":{"pre":5,"str":"LemmaA"}}
{"in":9,"str":{"pre":8,"str":"proof"}}
{"in":10,"str":{"pre":0,"str":"Prop"}}
{"ie":1,"sort":0}
{"ie":2,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":1,"value":1,"hints":{"opaque":null},"safety":"safe"}}
{"thm":{"name":7,"levelParams":[],"type":1,"value":1}}
{"thm":{"name":9,"levelParams":[],"type":1,"value":1}}
{"thm":{"name":3,"levelParams":[],"type":2,"value":2}}
"#;
    let allowlist = vec!["propext".to_string()];
    let ins = inspect_lean4export(ndjson, &allowlist).expect("valid export");
    assert_eq!(
        ins.used_swarm_proofs,
        vec![
            "SwarmProofs.Generated.LemmaA.proof".to_string(),
            "SwarmProofs.Generated.LemmaB.proof".to_string(),
        ]
    );
}

#[test]
fn phase3_evaluate_con_checker_output_covers_all_verdict_branches_and_spoofs() {
    // 1. Upstream con-leche --compare exit 0 with justified swarm_verify_guard -> Accepted:
    let leche_ok = "\
con-leche: accepted 142 declarations, 1 axioms justified by the solution /tmp/solution.ndjson (58912 declarations accepted) (--verified)
con-leche: theorem swarm_verify_guard justified by the solution
";
    assert_eq!(
        evaluate_con_checker_output("con-leche", Some(0), leche_ok, "", GUARD_THEOREM),
        ConCheckerVerdict::Accepted {
            declarations: 142,
            justified_count: 1,
        }
    );

    // 2. Upstream con-ron --compare exit 0 -> Accepted:
    let ron_ok = "\
con-ron: accepted 15 declarations, 1 axioms justified by the solution /tmp/sol.ndjson (1024 declarations accepted) (--verified)
con-ron: theorem swarm_verify_guard justified by the solution
";
    assert_eq!(
        evaluate_con_checker_output("con-ron", Some(0), ron_ok, "", GUARD_THEOREM),
        ConCheckerVerdict::Accepted {
            declarations: 15,
            justified_count: 1,
        }
    );

    // 3. Exit 0 missing `swarm_verify_guard` per-hole justified line -> Error (fail closed!):
    let missing_guard = "\
con-leche: accepted 142 declarations, 1 axioms justified by the solution /tmp/swarm_verify_guard.ndjson (58912 declarations accepted) (--verified)
con-leche: theorem other_lemma justified by the solution
";
    assert!(
        matches!(
            evaluate_con_checker_output("con-leche", Some(0), missing_guard, "", GUARD_THEOREM),
            ConCheckerVerdict::Error(msg) if msg.contains("swarm_verify_guard")
        ),
        "solution path containing guard name must NEVER satisfy per-hole justification"
    );

    // 4. Exit 0 with substring-only symbol name (`fake_swarm_verify_guard`) -> Error:
    let substr_guard = "\
con-leche: accepted 10 declarations, 1 axioms justified by the solution /tmp/sol.ndjson
con-leche: theorem fake_swarm_verify_guard justified by the solution
";
    assert!(matches!(
        evaluate_con_checker_output("con-leche", Some(0), substr_guard, "", GUARD_THEOREM),
        ConCheckerVerdict::Error(_)
    ));

    // 5. Exit 0 missing `accepted ... justified` summary -> Error:
    assert!(matches!(
        evaluate_con_checker_output(
            "con-leche",
            Some(0),
            "con-leche: theorem swarm_verify_guard justified by the solution\n",
            "",
            GUARD_THEOREM
        ),
        ConCheckerVerdict::Error(_)
    ));

    // 6. Exit 1 -> Rejected:
    assert!(matches!(
        evaluate_con_checker_output(
            "con-leche",
            Some(1),
            "",
            "con-leche: theorem swarm_verify_guard: type mismatch",
            GUARD_THEOREM
        ),
        ConCheckerVerdict::Rejected(msg) if msg.contains("type mismatch")
    ));

    // 7. Exit 2 -> Declined (e.g. con-ron 32-bit handle table overflow):
    assert!(matches!(
        evaluate_con_checker_output(
            "con-ron",
            Some(2),
            "",
            "con-ron: declined: arena handle table capacity exceeded",
            GUARD_THEOREM
        ),
        ConCheckerVerdict::Declined(msg) if msg.contains("arena handle table")
    ));

    // 8. Exit 3 malformed NDJSON -> deterministic Rejected; unexpected exit code / signal (`None`) -> Error:
    assert!(matches!(
        evaluate_con_checker_output(
            "con-ron",
            Some(3),
            "",
            "con-ron: malformed JSON on line 42",
            GUARD_THEOREM
        ),
        ConCheckerVerdict::Rejected(msg) if msg.contains("malformed JSON")
    ));
    assert!(matches!(
        evaluate_con_checker_output("con-ron", Some(137), "", "killed", GUARD_THEOREM),
        ConCheckerVerdict::Error(_)
    ));
    assert!(matches!(
        evaluate_con_checker_output("con-ron", None, "", "killed by SIGABRT", GUARD_THEOREM),
        ConCheckerVerdict::Error(_)
    ));
}

#[test]
fn phase0_rejects_duplicate_expr_level_and_decl_names_globally() {
    let allow = allowlist();

    // 1. Duplicate non-tracked `"ie"` record (two `"ie": 7` records) MUST be rejected:
    let dup_ie = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"ie":7,"sort":0}
{"ie":7,"sort":0}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":3,"levelParams":[],"type":1,"value":0}}
"#;
    let err_ie = inspect_lean4export(dup_ie, &allow)
        .expect_err("duplicate non-tracked ie=7 must be rejected");
    assert!(
        err_ie.contains("duplicate lean4export expr index 7"),
        "{err_ie}"
    );

    // 2. Duplicate `"il"` level index MUST be rejected (including overriding implicit level 0):
    let dup_il = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"il":1,"succ":0}
{"il":1,"succ":0}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":3,"levelParams":[],"type":1,"value":0}}
"#;
    let err_il = inspect_lean4export(dup_il, &allow).expect_err("duplicate il=1 must be rejected");
    assert!(
        err_il.contains("duplicate lean4export level index 1"),
        "{err_il}"
    );

    // 3. Duplicate non-guard declaration name (two `"thm"` records named `"helper"`) MUST be rejected:
    let dup_thm = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"in":4,"str":{"pre":0,"str":"helper"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":4,"levelParams":[],"type":0,"value":0}}
{"thm":{"name":4,"levelParams":[],"type":0,"value":0}}
{"thm":{"name":3,"levelParams":[],"type":1,"value":0}}
"#;
    let err_thm =
        inspect_lean4export(dup_thm, &allow).expect_err("duplicate thm helper must be rejected");
    assert!(
        err_thm.contains("duplicate lean4export declaration `helper`"),
        "{err_thm}"
    );

    // 4. Cross-kind duplicate (`def` + `thm` sharing name `"helper"` via distinct `"in"` indices) MUST be rejected:
    let dup_cross_kind = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"in":4,"str":{"pre":0,"str":"helper"}}
{"in":5,"str":{"pre":0,"str":"helper"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"def":{"name":4,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":5,"levelParams":[],"type":0,"value":0}}
{"thm":{"name":3,"levelParams":[],"type":1,"value":0}}
"#;
    let err_cross = inspect_lean4export(dup_cross_kind, &allow)
        .expect_err("cross-kind duplicate helper must be rejected");
    assert!(
        err_cross.contains("duplicate lean4export declaration `helper`"),
        "{err_cross}"
    );

    // 5. Duplicate inductive declaration colliding with an earlier `def` MUST be rejected:
    let dup_inductive = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"in":4,"str":{"pre":0,"str":"Foo"}}
{"in":5,"str":{"pre":4,"str":"mk"}}
{"in":6,"str":{"pre":4,"str":"rec"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"def":{"name":5,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"inductive":{"types":[{"name":4}],"ctors":[{"name":5}],"recs":[{"name":6}]}}
{"thm":{"name":3,"levelParams":[],"type":1,"value":0}}
"#;
    let err_ind = inspect_lean4export(dup_inductive, &allow)
        .expect_err("inductive ctor colliding with def must be rejected");
    assert!(
        err_ind.contains("duplicate lean4export declaration `Foo.mk`"),
        "{err_ind}"
    );

    // 6. Legitimate inductive with distinct `types`/`ctors`/`recs` (`Foo`, `Foo.mk`, `Foo.rec`) PASSES:
    let valid_inductive = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"in":4,"str":{"pre":0,"str":"Foo"}}
{"in":5,"str":{"pre":4,"str":"mk"}}
{"in":6,"str":{"pre":4,"str":"rec"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"inductive":{"types":[{"name":4}],"ctors":[{"name":5}],"recs":[{"name":6}]}}
{"thm":{"name":3,"levelParams":[],"type":1,"value":0}}
"#;
    let ins_ok = inspect_lean4export(valid_inductive, &allow)
        .expect("distinct inductive type/ctor/rec names must pass");
    assert_eq!(ins_ok.declaration_count, 5);
}

#[test]
fn compact_id_set_handles_dense_duplicates_sparse_jumps_and_u64_max() {
    use crate::kernel::CompactIdSet;

    // 1. Dense sequential IDs stay 100% in the compact bitset with zero overflow entries.
    let mut dense = CompactIdSet::new();
    for id in 0..10_000u64 {
        assert!(!dense.contains(id));
        assert!(dense.insert(id), "first insert of {id} must succeed");
        assert!(dense.contains(id));
        assert!(
            !dense.insert(id),
            "duplicate insert of {id} must return false"
        );
    }
    assert_eq!(dense.overflow_len(), 0);
    assert_eq!(dense.dense_word_count(), (9_999 / 64) + 1);
    assert!(!dense.contains(10_000));

    // 2. Large adversarial jump (`1_000_000_000`) spills to overflow without growing `words`.
    let mut sparse = CompactIdSet::new();
    assert!(sparse.insert(1_000_000_000));
    assert_eq!(
        sparse.dense_word_count(),
        0,
        "large sparse jump must not allocate dense bitset"
    );
    assert_eq!(sparse.overflow_len(), 1);
    assert!(sparse.contains(1_000_000_000));
    assert!(!sparse.insert(1_000_000_000));

    // 3. `u64::MAX` and exact dense-limit boundary (`1 << 30`) use overflow cleanly.
    let dense_limit = 1u64 << 30;
    assert!(sparse.insert(dense_limit));
    assert!(!sparse.insert(dense_limit));
    assert!(sparse.contains(dense_limit));
    assert!(sparse.insert(u64::MAX));
    assert!(!sparse.insert(u64::MAX));
    assert!(sparse.contains(u64::MAX));
    assert_eq!(sparse.dense_word_count(), 0);
    assert_eq!(sparse.overflow_len(), 3);

    // 4. Overflow ID later overtaken by dense frontier still deduplicates accurately.
    let mut overtake = CompactIdSet::new();
    let target = 2_000_000u64;
    assert!(overtake.insert(target));
    assert_eq!(overtake.dense_word_count(), 0);
    assert_eq!(overtake.overflow_len(), 1);
    for step in [0u64, 500_000, 1_000_000, 1_500_000, 2_000_064] {
        assert!(overtake.insert(step));
    }
    assert!(overtake.dense_word_count() > (target / 64) as usize);
    assert!(overtake.contains(target));
    assert!(
        !overtake.insert(target),
        "duplicate must still be caught after dense frontier overtakes overflow entry"
    );
    assert!(overtake.insert(target + 1));
    assert!(!overtake.insert(target + 1));
}

#[test]
fn inspect_lean4export_reader_compact_id_set_dense_sparse_and_u64_max() {
    let allow = allowlist();

    // 1. Dense sequential `"ie"` (0..200) and `"il"` (1..130) pass, while duplicate dense `"ie"` fails.
    let mut dense_ndjson = String::from(
        "{\"meta\":{\"format\":{\"version\":\"3.1.0\"}}}\n\
         {\"in\":1,\"str\":{\"pre\":0,\"str\":\"SwarmVerifyTarget\"}}\n\
         {\"in\":2,\"str\":{\"pre\":1,\"str\":\"statementProp\"}}\n\
         {\"in\":3,\"str\":{\"pre\":0,\"str\":\"swarm_verify_guard\"}}\n",
    );
    for il in 1..=130u64 {
        dense_ndjson.push_str(&format!("{{\"il\":{il},\"succ\":0}}\n"));
    }
    dense_ndjson.push_str("{\"ie\":0,\"sort\":0}\n");
    dense_ndjson.push_str("{\"ie\":1,\"const\":{\"name\":2,\"us\":[]}}\n");
    for ie in 2..200u64 {
        dense_ndjson.push_str(&format!("{{\"ie\":{ie},\"sort\":0}}\n"));
    }
    let tail =
        "{\"def\":{\"name\":2,\"levelParams\":[],\"type\":0,\"value\":0,\"safety\":\"safe\"}}\n\
                {\"thm\":{\"name\":3,\"levelParams\":[],\"type\":1,\"value\":0}}\n";

    let valid_dense = format!("{dense_ndjson}{tail}");
    let ins = inspect_lean4export_reader_with_polarity(
        std::io::Cursor::new(valid_dense.as_bytes()),
        &allow,
        false,
    )
    .expect("dense sequential export must pass");
    assert_eq!(ins.declaration_count, 2);

    let dup_dense = format!("{dense_ndjson}{{\"ie\":137,\"sort\":0}}\n{tail}");
    let err_dup_dense = inspect_lean4export_reader_with_polarity(
        std::io::Cursor::new(dup_dense.as_bytes()),
        &allow,
        false,
    )
    .expect_err("duplicate dense ie=137 must be rejected");
    assert!(
        err_dup_dense.contains("duplicate lean4export expr index 137"),
        "{err_dup_dense}"
    );

    // 2. Implicit level 0 redefinition must still be rejected.
    let dup_il0 = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"il":0,"succ":0}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":3,"levelParams":[],"type":1,"value":0}}
"#;
    let err_il0 = inspect_lean4export_reader_with_polarity(
        std::io::Cursor::new(dup_il0.as_bytes()),
        &allow,
        false,
    )
    .expect_err("redefining implicit il=0 must be rejected");
    assert!(
        err_il0.contains("duplicate lean4export level index 0"),
        "{err_il0}"
    );

    // 3. Adversarial large jump `1_000_000_000` passes once and fails when duplicated.
    let jump_ok = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"il":1000000000,"succ":0}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"ie":1000000000,"sort":0}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":3,"levelParams":[],"type":1,"value":0}}
"#;
    assert!(inspect_lean4export_reader_with_polarity(
        std::io::Cursor::new(jump_ok.as_bytes()),
        &allow,
        false,
    )
    .is_ok());

    let jump_dup = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"ie":1000000000,"sort":0}
{"ie":1000000000,"sort":0}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":3,"levelParams":[],"type":1,"value":0}}
"#;
    let err_jump = inspect_lean4export_reader_with_polarity(
        std::io::Cursor::new(jump_dup.as_bytes()),
        &allow,
        false,
    )
    .expect_err("duplicate sparse ie=1000000000 must be rejected");
    assert!(
        err_jump.contains("duplicate lean4export expr index 1000000000"),
        "{err_jump}"
    );

    // 4. `u64::MAX` overflow ID passes once and fails when duplicated.
    let max_id = u64::MAX;
    let max_ok = format!(
        "{{\"in\":1,\"str\":{{\"pre\":0,\"str\":\"SwarmVerifyTarget\"}}}}\n\
         {{\"in\":2,\"str\":{{\"pre\":1,\"str\":\"statementProp\"}}}}\n\
         {{\"in\":3,\"str\":{{\"pre\":0,\"str\":\"swarm_verify_guard\"}}}}\n\
         {{\"il\":{max_id},\"succ\":0}}\n\
         {{\"ie\":0,\"sort\":0}}\n\
         {{\"ie\":1,\"const\":{{\"name\":2,\"us\":[]}}}}\n\
         {{\"ie\":{max_id},\"sort\":0}}\n\
         {tail}"
    );
    assert!(inspect_lean4export_reader_with_polarity(
        std::io::Cursor::new(max_ok.as_bytes()),
        &allow,
        false,
    )
    .is_ok());

    let max_dup = format!(
        "{{\"in\":1,\"str\":{{\"pre\":0,\"str\":\"SwarmVerifyTarget\"}}}}\n\
         {{\"in\":2,\"str\":{{\"pre\":1,\"str\":\"statementProp\"}}}}\n\
         {{\"in\":3,\"str\":{{\"pre\":0,\"str\":\"swarm_verify_guard\"}}}}\n\
         {{\"il\":{max_id},\"succ\":0}}\n\
         {{\"il\":{max_id},\"succ\":0}}\n\
         {{\"ie\":0,\"sort\":0}}\n\
         {{\"ie\":1,\"const\":{{\"name\":2,\"us\":[]}}}}\n\
         {tail}"
    );
    let err_max = inspect_lean4export_reader_with_polarity(
        std::io::Cursor::new(max_dup.as_bytes()),
        &allow,
        false,
    )
    .expect_err("duplicate u64::MAX level ID must be rejected");
    assert!(
        err_max.contains(&format!("duplicate lean4export level index {max_id}")),
        "{err_max}"
    );
}

#[test]
fn evaluate_con_checker_output_classifies_exit_3_malformed_ndjson_as_rejected() {
    // Malformed hints field (Solver 1 live Mainnet incident) -> deterministic Rejected, NOT Error
    let verdict = evaluate_con_checker_output(
        "con-leche",
        Some(3),
        "",
        "error: malformed hints field (byte 74)\n",
        GUARD_THEOREM,
    );
    match verdict {
        ConCheckerVerdict::Rejected(detail) => {
            assert!(
                detail.contains("malformed hints field (byte 74)"),
                "{detail}"
            );
            assert!(
                detail.contains("lean4export --export-unsafe Check"),
                "{detail}"
            );
        }
        other => panic!("expected Rejected for con-leche exit 3 malformed NDJSON, got {other:?}"),
    }

    // Genuine missing-file I/O error on exit 3 remains Error (infra issue, not solver rejection)
    let io_verdict = evaluate_con_checker_output(
        "con-leche",
        Some(3),
        "",
        "con-leche: cannot open /tmp/missing.ndjson: No such file or directory\n",
        GUARD_THEOREM,
    );
    assert!(
        matches!(io_verdict, ConCheckerVerdict::Error(_)),
        "expected Error for missing file I/O failure, got {io_verdict:?}"
    );
}

#[test]
fn inspect_lean4export_validates_def_hints_and_resolves_guard_const_name() {
    let allow = allowlist();

    // 1. Hand-patched string `"hints": "regular"` (missing integer height) must be rejected in Stage A
    let bad_hints = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"hints":"regular","safety":"safe"}}
{"thm":{"name":3,"levelParams":[],"type":1,"value":0}}
"#;
    let err_hints =
        inspect_lean4export(bad_hints, &allow).expect_err("invalid def.hints must fail");
    assert!(err_hints.contains("malformed `def.hints`"), "{err_hints}");
    assert!(err_hints.contains("line 6"), "{err_hints}");

    // Valid hints shapes (`"opaque"`, `"abbrev"`, `{"opaque":null}`, `{"regular":7}`) all pass
    for hints_json in [
        r#""opaque""#,
        r#""abbrev""#,
        r#"{"opaque":null}"#,
        r#"{"regular":7}"#,
    ] {
        let ok_ndjson = format!(
            "{{\"in\":1,\"str\":{{\"pre\":0,\"str\":\"SwarmVerifyTarget\"}}}}\n\
             {{\"in\":2,\"str\":{{\"pre\":1,\"str\":\"statementProp\"}}}}\n\
             {{\"in\":3,\"str\":{{\"pre\":0,\"str\":\"swarm_verify_guard\"}}}}\n\
             {{\"ie\":0,\"sort\":0}}\n\
             {{\"ie\":1,\"const\":{{\"name\":2,\"us\":[]}}}}\n\
             {{\"def\":{{\"name\":2,\"levelParams\":[],\"type\":0,\"value\":0,\"hints\":{hints_json},\"safety\":\"safe\"}}}}\n\
             {{\"thm\":{{\"name\":3,\"levelParams\":[],\"type\":1,\"value\":0}}}}\n"
        );
        inspect_lean4export(&ok_ndjson, &allow)
            .unwrap_or_else(|e| panic!("valid hints {hints_json} failed: {e}"));
    }

    // 2. Wrong guard theorem type (`RiemannHypothesis` instead of `SwarmVerifyTarget.statementProp`)
    // resolves the constant name AND prints Check.lean + lean4export remediation guidance.
    let wrong_guard_type = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"in":4,"str":{"pre":0,"str":"RiemannHypothesis"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"ie":2,"const":{"name":4,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"hints":{"regular":1},"safety":"safe"}}
{"thm":{"name":3,"levelParams":[],"type":2,"value":0}}
"#;
    let err_guard =
        inspect_lean4export(wrong_guard_type, &allow).expect_err("wrong guard type must fail");
    assert!(
        err_guard.contains("const `RiemannHypothesis`"),
        "expected resolved constant name in error, got: {err_guard}"
    );
    assert!(
        err_guard.contains("Check.lean")
            && err_guard
                .contains("lake env lean4export --export-unsafe Check -- swarm_verify_guard"),
        "expected Check.lean + lean4export remediation hint, got: {err_guard}"
    );
}

#[test]
fn high13_inspect_lean4export_enforces_line_size_and_name_table_caps() {
    use crate::kernel::{
        inspect_lean4export_reader_with_limits, MAX_EXPORT_LINE_BYTES, MAX_EXPORT_NAME_BYTES,
        MAX_EXPORT_NAME_DEPTH, MAX_EXPORT_NAME_TABLE_BYTES,
    };
    use std::io::{BufReader, Cursor, Read};

    assert_eq!(MAX_EXPORT_LINE_BYTES, 16 * 1024 * 1024);
    assert_eq!(MAX_EXPORT_NAME_DEPTH, 64);
    assert_eq!(MAX_EXPORT_NAME_BYTES, 4 * 1024);
    assert_eq!(MAX_EXPORT_NAME_TABLE_BYTES, 64 * 1024 * 1024);

    let allow = allowlist();

    // 1. Oversized line (> 16 MiB) without newline fails fast via bounded reader
    //    (both on line 1 and on a subsequent line).
    let oversized_first = BufReader::new(
        Cursor::new(b"{\"meta\":\"".to_vec())
            .chain(std::io::repeat(b'a').take((MAX_EXPORT_LINE_BYTES + 128) as u64)),
    );
    let err_line1 =
        inspect_lean4export_reader(oversized_first, &allow).expect_err("line 1 > 16 MiB must fail");
    assert!(
        err_line1.contains("exceeded maximum allowed size"),
        "unexpected error: {err_line1}"
    );

    let oversized_second = BufReader::new(
        Cursor::new(b"{\"in\":1,\"str\":{\"pre\":0,\"str\":\"A\"}}\n{\"meta\":\"".to_vec())
            .chain(std::io::repeat(b'b').take((MAX_EXPORT_LINE_BYTES + 128) as u64)),
    );
    let err_line2 = inspect_lean4export_reader(oversized_second, &allow)
        .expect_err("line 2 > 16 MiB must fail");
    assert!(
        err_line2.contains("line 2 exceeded maximum allowed size"),
        "unexpected error: {err_line2}"
    );

    // 2. Hierarchical name depth > 64 fails closed; depth == 64 is accepted.
    let mut deep_chain = String::new();
    for i in 1..=(MAX_EXPORT_NAME_DEPTH as u64 + 1) {
        deep_chain.push_str(&format!(
            "{{\"in\":{i},\"str\":{{\"pre\":{},\"str\":\"a\"}}}}\n",
            i - 1
        ));
    }
    let err_depth =
        inspect_lean4export(&deep_chain, &allow).expect_err("name depth 65 must be rejected");
    assert!(
        err_depth.contains("exceeded maximum name depth"),
        "unexpected error: {err_depth}"
    );

    // Depth == 64 alongside valid target/guard succeeds.
    let mut ok_depth = String::new();
    for i in 1..=(MAX_EXPORT_NAME_DEPTH as u64) {
        ok_depth.push_str(&format!(
            "{{\"in\":{i},\"str\":{{\"pre\":{},\"str\":\"a\"}}}}\n",
            i - 1
        ));
    }
    ok_depth.push_str(
        "{\"in\":100,\"str\":{\"pre\":0,\"str\":\"SwarmVerifyTarget\"}}\n\
         {\"in\":101,\"str\":{\"pre\":100,\"str\":\"statementProp\"}}\n\
         {\"in\":102,\"str\":{\"pre\":0,\"str\":\"swarm_verify_guard\"}}\n\
         {\"ie\":0,\"sort\":0}\n\
         {\"ie\":1,\"const\":{\"name\":101,\"us\":[]}}\n\
         {\"def\":{\"name\":101,\"levelParams\":[],\"type\":0,\"value\":0,\"hints\":\"opaque\",\"safety\":\"safe\"}}\n\
         {\"thm\":{\"name\":102,\"levelParams\":[],\"type\":1,\"value\":0}}\n",
    );
    inspect_lean4export(&ok_depth, &allow).expect("depth 64 must pass");

    // 3. Materialized single name > 4 KiB fails before allocating full string.
    let seg_2048 = "x".repeat(2048);
    let long_name = format!(
        "{{\"in\":1,\"str\":{{\"pre\":0,\"str\":\"{seg_2048}\"}}}}\n\
         {{\"in\":2,\"str\":{{\"pre\":1,\"str\":\"{seg_2048}\"}}}}\n"
    );
    let err_len =
        inspect_lean4export(&long_name, &allow).expect_err("name > 4 KiB must be rejected");
    assert!(
        err_len.contains("exceeded maximum name length"),
        "unexpected error: {err_len}"
    );

    // 4. Total name-table byte budget fails closed once cumulative bytes exceed budget.
    let seg_500 = "z".repeat(500);
    let mut many_names = String::new();
    for i in 1..=10u64 {
        many_names.push_str(&format!(
            "{{\"in\":{i},\"str\":{{\"pre\":0,\"str\":\"{seg_500}\"}}}}\n"
        ));
    }
    let err_budget = inspect_lean4export_reader_with_limits(
        Cursor::new(many_names.as_bytes()),
        MAX_EXPORT_LINE_BYTES,
        2_000,
    )
    .expect_err("exceeding total name-table memory budget must fail");
    assert!(
        err_budget.contains("exceeded maximum memory budget"),
        "unexpected error: {err_budget}"
    );
}

#[test]
fn f2_6_name_entry_overhead_export_map_caps_and_flat_dot_aliasing_protection() {
    use crate::kernel::{
        inspect_lean4export_reader_with_caps, inspect_lean4export_reader_with_limits,
        EXPORT_NAME_ENTRY_OVERHEAD_BYTES, MAX_EXPORT_LINE_BYTES,
    };
    use std::io::Cursor;

    const _: () = assert!(EXPORT_NAME_ENTRY_OVERHEAD_BYTES >= 64);

    // 1. Zero-length / 1-byte name entries MUST still charge >= 64 bytes per entry
    //    so millions of empty `str: ""` names cannot bypass the name-table budget.
    let mut empty_names = String::new();
    for i in 1..=20u64 {
        empty_names.push_str(&format!(
            "{{\"in\":{i},\"str\":{{\"pre\":0,\"str\":\"\"}}}}\n"
        ));
    }
    let err_empty_budget = inspect_lean4export_reader_with_limits(
        Cursor::new(empty_names.as_bytes()),
        MAX_EXPORT_LINE_BYTES,
        512,
    )
    .expect_err("empty name entries must still trip memory budget via >=64B per-entry overhead");
    assert!(
        err_empty_budget.contains("exceeded maximum memory budget"),
        "unexpected error: {err_empty_budget}"
    );

    // 2. Flat dot-name aliasing: `Name.str(0, "SwarmVerifyTarget.statementProp")` MUST NOT
    //    alias hierarchical `SwarmVerifyTarget.statementProp`, and `Name.str(0, "Classical.choice")`
    //    MUST NOT pass the `"Classical.choice"` allowlist!
    let allow = allowlist();
    let flat_target_spoof = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget.statementProp"}}
{"in":2,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":1,"us":[]}}
{"def":{"name":1,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":2,"levelParams":[],"type":1,"value":0}}
"#;
    let err_flat_target = inspect_lean4export(flat_target_spoof, &allow).expect_err(
        "flat dot-name SwarmVerifyTarget.statementProp must not alias hierarchical name",
    );
    assert!(
        err_flat_target.contains("invalid kernel type")
            || err_flat_target.contains("missing target proposition"),
        "unexpected error: {err_flat_target}"
    );

    let flat_axiom_spoof = r#"{"in":1,"str":{"pre":0,"str":"Classical.choice"}}
{"in":2,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":3,"str":{"pre":2,"str":"statementProp"}}
{"in":4,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":3,"us":[]}}
{"axiom":{"name":1,"levelParams":[],"type":0,"isUnsafe":false}}
{"def":{"name":3,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":4,"levelParams":[],"type":1,"value":0}}
"#;
    let err_flat_ax = inspect_lean4export(flat_axiom_spoof, &allow)
        .expect_err("flat dot-name Classical.choice must not pass allowlist");
    assert!(
        err_flat_ax.contains("not in the policy allow-list"),
        "unexpected error: {err_flat_ax}"
    );

    // Empty-component parent `Name.str(Name.str(0, ""), "Not")` MUST NOT alias `"Not"`!
    let empty_parent_not_spoof = r#"{"in":1,"str":{"pre":0,"str":""}}
{"in":2,"str":{"pre":1,"str":"Not"}}
{"in":3,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":4,"str":{"pre":3,"str":"statementProp"}}
{"in":5,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":4,"us":[]}}
{"ie":2,"const":{"name":2,"us":[]}}
{"ie":3,"app":{"fn":2,"arg":1}}
{"def":{"name":4,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":5,"levelParams":[],"type":3,"value":0}}
"#;
    assert!(
        inspect_lean4export_with_polarity(empty_parent_not_spoof, &allow, true).is_err(),
        "empty-component parent `«».Not` must not alias `Not`"
    );

    // 3. Export map caps (const_exprs, declarations, sparse overflow IDs) fail closed cleanly:
    let mut many_consts = String::from("{\"in\":1,\"str\":{\"pre\":0,\"str\":\"A\"}}\n");
    for ie in 0..5u64 {
        many_consts.push_str(&format!(
            "{{\"ie\":{ie},\"const\":{{\"name\":1,\"us\":[]}}}}\n"
        ));
    }
    let err_consts = inspect_lean4export_reader_with_caps(
        Cursor::new(many_consts.as_bytes()),
        64 * 1024,
        100,
        3,
        100,
    )
    .expect_err("const_expr cap must be enforced");
    assert!(err_consts.contains("const-expr table"), "{err_consts}");

    let mut many_decls = String::from("{\"ie\":0,\"sort\":0}\n");
    for i in 1..=5u64 {
        many_decls.push_str(&format!(
            "{{\"in\":{i},\"str\":{{\"pre\":0,\"str\":\"d{i}\"}}}}\n\
             {{\"def\":{{\"name\":{i},\"levelParams\":[],\"type\":0,\"value\":0,\"safety\":\"safe\"}}}}\n"
        ));
    }
    let err_decls = inspect_lean4export_reader_with_caps(
        Cursor::new(many_decls.as_bytes()),
        64 * 1024,
        3,
        100,
        100,
    )
    .expect_err("declaration cap must be enforced");
    assert!(err_decls.contains("declaration cap"), "{err_decls}");

    let mut sparse_overflow = String::new();
    for k in 0..5u64 {
        let id = (1u64 << 31) + k;
        sparse_overflow.push_str(&format!("{{\"ie\":{id},\"sort\":0}}\n"));
    }
    let err_overflow = inspect_lean4export_reader_with_caps(
        Cursor::new(sparse_overflow.as_bytes()),
        64 * 1024,
        100,
        100,
        3,
    )
    .expect_err("sparse overflow ID cap must be enforced");
    assert!(
        err_overflow.contains("sparse ID overflow table"),
        "{err_overflow}"
    );
}

#[test]
fn s05_p1_06_ndjson_rejects_duplicate_keys_bad_safety_types_unknown_keys_and_forged_not_false() {
    let allow = allowlist();

    // 1. Duplicate JSON object keys (top-level and nested) MUST be rejected fail-closed:
    let dup_top_axiom = r#"{"in":1,"str":{"pre":0,"str":"propext"}}
{"in":2,"str":{"pre":0,"str":"sorryAx"}}
{"in":3,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":4,"str":{"pre":3,"str":"statementProp"}}
{"in":5,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":4,"us":[]}}
{"axiom":{"name":2,"levelParams":[],"type":0,"isUnsafe":false},"axiom":{"name":1,"levelParams":[],"type":0,"isUnsafe":false}}
{"def":{"name":4,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":5,"levelParams":[],"type":1,"value":0}}
"#;
    let err_dup_ax =
        inspect_lean4export(dup_top_axiom, &allow).expect_err("duplicate top-level key must fail");
    assert!(
        err_dup_ax.contains("duplicate JSON object key"),
        "{err_dup_ax}"
    );

    let dup_safety = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"unsafe","safety":"safe"}}
{"thm":{"name":3,"levelParams":[],"type":1,"value":0}}
"#;
    let err_dup_safety =
        inspect_lean4export(dup_safety, &allow).expect_err("duplicate safety key must fail");
    assert!(
        err_dup_safety.contains("duplicate JSON object key"),
        "{err_dup_safety}"
    );

    let dup_thm_type = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":3,"levelParams":[],"type":0,"type":1,"value":0}}
"#;
    assert!(inspect_lean4export(dup_thm_type, &allow).is_err());

    // 2. Non-bool `isUnsafe` and non-string `safety` MUST be rejected fail-closed:
    for bad_is_unsafe in ["1", "\"true\"", "null", "{}"] {
        let ndjson = format!(
            "{{\"in\":1,\"str\":{{\"pre\":0,\"str\":\"propext\"}}}}\n\
             {{\"in\":2,\"str\":{{\"pre\":0,\"str\":\"SwarmVerifyTarget\"}}}}\n\
             {{\"in\":3,\"str\":{{\"pre\":2,\"str\":\"statementProp\"}}}}\n\
             {{\"in\":4,\"str\":{{\"pre\":0,\"str\":\"swarm_verify_guard\"}}}}\n\
             {{\"ie\":0,\"sort\":0}}\n\
             {{\"ie\":1,\"const\":{{\"name\":3,\"us\":[]}}}}\n\
             {{\"axiom\":{{\"name\":1,\"levelParams\":[],\"type\":0,\"isUnsafe\":{bad_is_unsafe}}}}}\n\
             {{\"def\":{{\"name\":3,\"levelParams\":[],\"type\":0,\"value\":0,\"safety\":\"safe\"}}}}\n\
             {{\"thm\":{{\"name\":4,\"levelParams\":[],\"type\":1,\"value\":0}}}}\n"
        );
        let err = inspect_lean4export(&ndjson, &allow)
            .expect_err(&format!("non-bool isUnsafe={bad_is_unsafe} must fail"));
        assert!(err.contains("non-boolean `isUnsafe`"), "{err}");
    }

    for bad_safety in ["{\"unsafe\":null}", "0", "null", "true"] {
        let ndjson = format!(
            "{{\"in\":1,\"str\":{{\"pre\":0,\"str\":\"SwarmVerifyTarget\"}}}}\n\
             {{\"in\":2,\"str\":{{\"pre\":1,\"str\":\"statementProp\"}}}}\n\
             {{\"in\":3,\"str\":{{\"pre\":0,\"str\":\"swarm_verify_guard\"}}}}\n\
             {{\"ie\":0,\"sort\":0}}\n\
             {{\"ie\":1,\"const\":{{\"name\":2,\"us\":[]}}}}\n\
             {{\"def\":{{\"name\":2,\"levelParams\":[],\"type\":0,\"value\":0,\"safety\":{bad_safety}}}}}\n\
             {{\"thm\":{{\"name\":3,\"levelParams\":[],\"type\":1,\"value\":0}}}}\n"
        );
        let err = inspect_lean4export(&ndjson, &allow)
            .expect_err(&format!("non-string safety={bad_safety} must fail"));
        assert!(err.contains("non-string `safety`"), "{err}");
    }

    // 3. Unknown top-level NDJSON keys MUST be rejected fail-closed:
    let unknown_key = r#"{"evil":1}
{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":3,"levelParams":[],"type":1,"value":0}}
"#;
    let err_unknown =
        inspect_lean4export(unknown_key, &allow).expect_err("unknown top-level key must fail");
    assert!(
        err_unknown.contains("unknown lean4export NDJSON top-level key"),
        "{err_unknown}"
    );

    // 4. Forged custom `def Not` (e.g., `def Not (_ : Prop) : Prop := ∀ p : Prop, p → p`)
    //    and forged `def False` / inhabited `inductive False` MUST be rejected (`FM-P0-01` / `S05-P1-06`):
    let forged_not_def = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"Not"}}
{"in":4,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"in":5,"str":{"pre":0,"str":"a"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"ie":2,"const":{"name":3,"us":[]}}
{"ie":3,"app":{"fn":2,"arg":1}}
{"ie":4,"forallE":{"name":5,"type":0,"body":0,"binderInfo":"default"}}
{"ie":5,"lam":{"name":5,"type":0,"body":0,"binderInfo":"default"}}
{"def":{"name":3,"levelParams":[],"type":4,"value":5,"safety":"safe"}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":4,"levelParams":[],"type":3,"value":0}}
"#;
    let err_forged_not = inspect_lean4export_with_polarity(forged_not_def, &allow, true)
        .expect_err("custom `def Not` forgery must be rejected");
    assert!(
        err_forged_not.contains("core symbol `Not` cannot be redefined"),
        "{err_forged_not}"
    );

    let forged_false_def = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"False"}}
{"in":4,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"def":{"name":3,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":4,"levelParams":[],"type":1,"value":0}}
"#;
    let err_forged_false = inspect_lean4export(forged_false_def, &allow)
        .expect_err("custom `def False` forgery must be rejected");
    assert!(
        err_forged_false.contains("core symbol `False` cannot be declared as `def`"),
        "{err_forged_false}"
    );

    let forged_inhabited_false = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"False"}}
{"in":4,"str":{"pre":3,"str":"intro"}}
{"in":5,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"inductive":{"types":[{"name":3,"levelParams":[],"type":0,"numParams":0,"numIndices":0,"all":[3],"ctors":[4],"isUnsafe":false}],"ctors":[{"name":4,"levelParams":[],"type":0,"induct":3}],"recs":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":5,"levelParams":[],"type":1,"value":0}}
"#;
    let err_inhab_false = inspect_lean4export(forged_inhabited_false, &allow)
        .expect_err("inhabited `inductive False` with constructor must be rejected");
    assert!(
        err_inhab_false.contains("canonical empty `inductive False : Prop`"),
        "{err_inhab_false}"
    );

    // 5. Canonical `def Not (a : Prop) : Prop := a → False` WITHOUT `inductive False` MUST fail:
    let not_without_false = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"Not"}}
{"in":4,"str":{"pre":0,"str":"False"}}
{"in":5,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"in":6,"str":{"pre":0,"str":"a"}}
{"ie":0,"sort":0}
{"ie":1,"bvar":0}
{"ie":2,"const":{"name":4,"us":[]}}
{"ie":3,"forallE":{"name":6,"type":0,"body":0,"binderInfo":"default"}}
{"ie":4,"forallE":{"name":6,"type":1,"body":2,"binderInfo":"default"}}
{"ie":5,"lam":{"name":6,"type":0,"body":4,"binderInfo":"default"}}
{"ie":6,"const":{"name":2,"us":[]}}
{"ie":7,"const":{"name":3,"us":[]}}
{"ie":8,"app":{"fn":7,"arg":6}}
{"def":{"name":3,"levelParams":[],"type":3,"value":5,"safety":"safe"}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":5,"levelParams":[],"type":8,"value":0}}
"#;
    let err_no_false = inspect_lean4export_with_polarity(not_without_false, &allow, true)
        .expect_err("`def Not` without canonical empty `inductive False` must fail");
    assert!(
        err_no_false.contains("without canonical empty `inductive False : Prop`"),
        "{err_no_false}"
    );

    // 6. Positive: canonical empty `inductive False : Prop` + canonical `def Not (a : Prop) : Prop := a → False`
    //    passes cleanly!
    let canonical_disproof = r#"{"meta":{"format":{"version":"3.1.0"}}}
{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"Not"}}
{"in":4,"str":{"pre":0,"str":"False"}}
{"in":5,"str":{"pre":4,"str":"rec"}}
{"in":6,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"in":7,"str":{"pre":0,"str":"a"}}
{"ie":0,"sort":0}
{"ie":1,"bvar":0}
{"ie":2,"const":{"name":4,"us":[]}}
{"ie":3,"forallE":{"name":7,"type":0,"body":0,"binderInfo":"default"}}
{"ie":4,"forallE":{"name":7,"type":1,"body":2,"binderInfo":"default"}}
{"ie":5,"lam":{"name":7,"type":0,"body":4,"binderInfo":"default"}}
{"ie":6,"const":{"name":2,"us":[]}}
{"ie":7,"const":{"name":3,"us":[]}}
{"ie":8,"app":{"fn":7,"arg":6}}
{"inductive":{"types":[{"name":4,"levelParams":[],"type":0,"numParams":0,"numIndices":0,"all":[4],"ctors":[],"isUnsafe":false}],"ctors":[],"recs":[{"name":5,"levelParams":[],"type":0,"isUnsafe":false}]}}
{"def":{"name":3,"levelParams":[],"type":3,"value":5,"hints":{"regular":1},"safety":"safe"}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"hints":{"regular":1},"safety":"safe"}}
{"thm":{"name":6,"levelParams":[],"type":8,"value":0}}
"#;
    let ok_ins = inspect_lean4export_with_polarity(canonical_disproof, &allow, true)
        .expect("canonical False + Not disproof export must pass");
    assert!(ok_ins.guard_is_disproof);
    assert_eq!(ok_ins.declaration_count, 5);
}

#[test]
fn s05_p1_07_empty_axiom_allowlist_returns_err_and_fail_without_panicking() {
    let valid_export = r#"{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"ie":0,"sort":0}
{"ie":1,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":0,"value":0,"safety":"safe"}}
{"thm":{"name":3,"levelParams":[],"type":1,"value":0}}
"#;
    let nanoda_ok = LeanRun {
        timed_out: false,
        exit_ok: true,
        output: "Checked 2 declarations with no errors\n".to_string(),
    };
    let lean_ok = ok_run("'swarm_verify_guard' does not depend on any axioms\n");
    let empty: Vec<String> = Vec::new();

    assert!(inspect_lean4export(valid_export, &empty)
        .expect_err("empty allowlist must return Err")
        .contains("axiom allowlist"));

    let eval_b = evaluate_stage_b(valid_export, &nanoda_ok, &empty);
    assert!(!eval_b.passed);
    assert!(eval_b.detail.contains("axiom allowlist"));

    let eval_b_pol = evaluate_stage_b_with_polarity(valid_export, &nanoda_ok, &empty, false);
    assert!(!eval_b_pol.passed);
    assert!(eval_b_pol.detail.contains("axiom allowlist"));

    let eval_1 = evaluate_lean_output(&lean_ok, &empty);
    assert!(!eval_1.passed);
    assert!(eval_1.detail.contains("axiom allowlist"));
}

#[test]
fn p2_02_kernel_rejects_forged_and_untrusted_swarm_proof_citations() {
    let allow = vec!["propext".to_string()];

    // 1. Canonical citation matches exact trusted manifest prefix (and rejects prefix-collision/empty).
    let valid_cited = r#"{"meta":{"format":{"version":"3.1.0"}}}
{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"in":4,"str":{"pre":0,"str":"SwarmProofs"}}
{"in":5,"str":{"pre":4,"str":"Generated"}}
{"in":6,"str":{"pre":5,"str":"ArtifactH10"}}
{"in":7,"str":{"pre":6,"str":"proof"}}
{"ie":1,"sort":0}
{"ie":2,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":1,"value":1,"hints":{"opaque":null},"safety":"safe"}}
{"thm":{"name":7,"levelParams":[],"type":1,"value":1}}
{"thm":{"name":3,"levelParams":[],"type":2,"value":2}}
"#;
    assert!(is_valid_swarm_proof_symbol(
        "SwarmProofs.Generated.ArtifactH10.proof"
    ));
    assert!(!is_valid_swarm_proof_symbol(
        "SwarmProofs.Generated.Shallow"
    ));
    assert!(!is_valid_swarm_proof_symbol(
        "SwarmProofs.Generated.«Fake.X».proof"
    ));

    // Empty trusted prefix list fails closed (e.g., policy without SwarmProofs import).
    let err_empty = inspect_lean4export_with_trusted_swarm_proofs(valid_cited, &allow, &[])
        .expect_err("forged SwarmProofs.Generated citation must fail when trusted list is empty");
    assert!(err_empty.contains("untrusted or forged"));

    // Prefix collision ("ArtifactH1" must NOT match "ArtifactH10.proof").
    let err_collision = inspect_lean4export_with_trusted_swarm_proofs(
        valid_cited,
        &allow,
        &["SwarmProofs.Generated.ArtifactH1".to_string()],
    )
    .expect_err("prefix boundary attack must fail closed");
    assert!(err_collision.contains("untrusted or forged"));

    // Exact trusted module prefix succeeds.
    let ok_ins = inspect_lean4export_with_trusted_swarm_proofs(
        valid_cited,
        &allow,
        &["SwarmProofs.Generated.ArtifactH10".to_string()],
    )
    .expect("trusted manifest prefix must pass");
    assert_eq!(
        ok_ins.used_swarm_proofs,
        vec!["SwarmProofs.Generated.ArtifactH10.proof".to_string()]
    );

    // 2. Shallow SwarmProofs.Generated.<X> (fewer than 4 segments) fails in inspect_lean4export.
    let shallow_forged = r#"{"meta":{"format":{"version":"3.1.0"}}}
{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"in":4,"str":{"pre":0,"str":"SwarmProofs"}}
{"in":5,"str":{"pre":4,"str":"Generated"}}
{"in":6,"str":{"pre":5,"str":"ShallowOnly"}}
{"ie":1,"sort":0}
{"ie":2,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":1,"value":1,"hints":{"opaque":null},"safety":"safe"}}
{"thm":{"name":6,"levelParams":[],"type":1,"value":1}}
{"thm":{"name":3,"levelParams":[],"type":2,"value":2}}
"#;
    assert!(inspect_lean4export(shallow_forged, &allow)
        .expect_err("shallow SwarmProofs.Generated symbol must fail")
        .contains("malformed"));

    // 3. Guillemet/dot-spoofed SwarmProofs.Generated.«ArtifactH10.proof» fails in inspect_lean4export.
    let guillemet_forged = r#"{"meta":{"format":{"version":"3.1.0"}}}
{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"in":4,"str":{"pre":0,"str":"SwarmProofs"}}
{"in":5,"str":{"pre":4,"str":"Generated"}}
{"in":6,"str":{"pre":5,"str":"ArtifactH10.proof"}}
{"ie":1,"sort":0}
{"ie":2,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":1,"value":1,"hints":{"opaque":null},"safety":"safe"}}
{"thm":{"name":6,"levelParams":[],"type":1,"value":1}}
{"thm":{"name":3,"levelParams":[],"type":2,"value":2}}
"#;
    assert!(inspect_lean4export(guillemet_forged, &allow)
        .expect_err("guillemet-spoofed SwarmProofs.Generated symbol must fail")
        .contains("malformed"));

    // 4. Forged axiom under SwarmProofs.Generated.* fails immediately even if allowlisted.
    let axiom_forged = r#"{"meta":{"format":{"version":"3.1.0"}}}
{"in":1,"str":{"pre":0,"str":"SwarmVerifyTarget"}}
{"in":2,"str":{"pre":1,"str":"statementProp"}}
{"in":3,"str":{"pre":0,"str":"swarm_verify_guard"}}
{"in":4,"str":{"pre":0,"str":"SwarmProofs"}}
{"in":5,"str":{"pre":4,"str":"Generated"}}
{"in":6,"str":{"pre":5,"str":"ArtifactH10"}}
{"in":7,"str":{"pre":6,"str":"proof"}}
{"ie":1,"sort":0}
{"ie":2,"const":{"name":2,"us":[]}}
{"def":{"name":2,"levelParams":[],"type":1,"value":1,"hints":{"opaque":null},"safety":"safe"}}
{"axiom":{"name":7,"levelParams":[],"type":1}}
{"thm":{"name":3,"levelParams":[],"type":2,"value":2}}
"#;
    let wide_allow = vec![
        "propext".to_string(),
        "SwarmProofs.Generated.ArtifactH10.proof".to_string(),
    ];
    assert!(inspect_lean4export(axiom_forged, &wide_allow)
        .expect_err("axiom under SwarmProofs.Generated.* must fail")
        .contains("forged axiom"));
}

#[test]
fn sw1_always_forbidden_axioms_blocks_reduce_nat_and_reduce_bool_everywhere() {
    let nanoda_ok = LeanRun {
        timed_out: false,
        exit_ok: true,
        output: "Checked 4 declarations with no errors\n".to_string(),
    };
    for (parent, leaf) in [
        ("Lean", "ofReduceNat"),
        ("", "ofReduceNat"),
        ("Lean", "reduceNat"),
        ("", "reduceNat"),
        ("Lean", "reduceBool"),
        ("", "reduceBool"),
    ] {
        let full = if parent.is_empty() {
            leaf.to_string()
        } else {
            format!("{parent}.{leaf}")
        };
        assert!(
            ALWAYS_FORBIDDEN_AXIOMS.contains(&full.as_str()),
            "ALWAYS_FORBIDDEN_AXIOMS missing {full}"
        );
        // Even if misconfigured into allowlist, NanodaConfig::strict filters it and Stage B + Stage A reject it
        let mut permissive = allowlist();
        permissive.push(full.clone());
        let cfg = NanodaConfig::strict("/tmp/e.ndjson", &permissive);
        assert!(
            !cfg.permitted_axioms.contains(&full),
            "NanodaConfig::strict must strip {full}"
        );

        let run = ok_run(&format!(
            "'swarm_verify_guard' depends on axioms: [{full}]\n"
        ));
        assert!(
            !evaluate_lean_output(&run, &permissive).passed,
            "evaluate_lean_output must reject {full} even if allowlisted"
        );

        let export_bad = if parent.is_empty() {
            format!(
                r#"{{"in":1,"str":{{"pre":0,"str":"{leaf}"}}}}
{{"in":2,"str":{{"pre":0,"str":"SwarmVerifyTarget"}}}}
{{"in":3,"str":{{"pre":2,"str":"statementProp"}}}}
{{"in":4,"str":{{"pre":0,"str":"swarm_verify_guard"}}}}
{{"ie":0,"sort":0}}
{{"ie":1,"const":{{"name":3,"us":[]}}}}
{{"axiom":{{"name":1,"levelParams":[],"type":0,"isUnsafe":false}}}}
{{"def":{{"name":3,"levelParams":[],"type":0,"value":0,"safety":"safe"}}}}
{{"thm":{{"name":4,"levelParams":[],"type":1,"value":0}}}}
"#
            )
        } else {
            format!(
                r#"{{"in":1,"str":{{"pre":0,"str":"{parent}"}}}}
{{"in":2,"str":{{"pre":1,"str":"{leaf}"}}}}
{{"in":3,"str":{{"pre":0,"str":"SwarmVerifyTarget"}}}}
{{"in":4,"str":{{"pre":3,"str":"statementProp"}}}}
{{"in":5,"str":{{"pre":0,"str":"swarm_verify_guard"}}}}
{{"ie":0,"sort":0}}
{{"ie":1,"const":{{"name":4,"us":[]}}}}
{{"axiom":{{"name":2,"levelParams":[],"type":0,"isUnsafe":false}}}}
{{"def":{{"name":4,"levelParams":[],"type":0,"value":0,"safety":"safe"}}}}
{{"thm":{{"name":5,"levelParams":[],"type":1,"value":0}}}}
"#
            )
        };
        let eval = evaluate_stage_b(&export_bad, &nanoda_ok, &permissive);
        assert!(
            !eval.passed && eval.detail.contains(leaf),
            "evaluate_stage_b must reject {full} even if allowlisted, got {eval:?}"
        );
    }
}
