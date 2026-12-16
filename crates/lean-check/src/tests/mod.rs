mod kernel;
mod lexer;
mod policy_matrix;
mod precheck;
mod types;

use crate::{CheckMode, CheckRequest, LeanRun};

pub(super) fn allowlist() -> Vec<String> {
    vec![
        "propext".to_string(),
        "Classical.choice".to_string(),
        "Quot.sound".to_string(),
    ]
}

pub(super) fn ok_run(output: &str) -> LeanRun {
    LeanRun {
        timed_out: false,
        exit_ok: true,
        output: output.to_string(),
    }
}

pub(super) fn req(statement: &str, proof: &str, mode: CheckMode) -> CheckRequest {
    CheckRequest {
        statement: statement.to_string(),
        proof: proof.to_string(),
        statement_def: "statementProp".to_string(),
        entry_theorem: "proof".to_string(),
        axiom_allowlist: allowlist(),
        max_build_secs: 120,
        max_build_mem_mb: 4096,
        mode,
        import_allowlist: if mode == CheckMode::Mathlib {
            vec!["Mathlib".to_string()]
        } else {
            Vec::new()
        },
    }
}
