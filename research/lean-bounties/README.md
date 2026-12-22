# Lean Bounty Policy-v1 CI Smoke Fixtures

`add-comm.lean` and `n-add-zero.lean` are minimal **Policy-v1 CI smoke fixtures** scanned by
[`tests/lean-artifacts.guard.mjs`](../../tests/lean-artifacts.guard.mjs) in
[`.github/workflows/harness-unit.yml`](../../.github/workflows/harness-unit.yml).

They verify the invariant that committed Lean bounty proof artifacts contain the **theorem proof
only** and never redeclare `statementProp` (which the verifier prepends from the campaign statement
before elaboration). Do not delete or move these files — they keep the CI artifact guard active and
100% green.

For full research formalizations, see:
- [`research/kuznetsov-topological-completeness/`](../kuznetsov-topological-completeness/) (Kuznetsov's Problem spatial disproof & point-free localic extension, Lean `v4.33.0-rc2`)
- [`research/wide-but-shallow/proofs/`](../wide-but-shallow/proofs/) (algorithmic recursion-scheme certificates & hardened `Gate.lean`, Lean `v4.30.0`)
