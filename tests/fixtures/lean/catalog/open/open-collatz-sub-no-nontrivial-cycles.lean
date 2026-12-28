-- @lean-policy: 4
import Mathlib.Logic.Function.Iterate

/-!
# Collatz Conjecture Decomposition [Conjunct 1]: No Nontrivial Positive Cycles

One half of the exact conjunctive equivalence for the Collatz (`3n + 1`) conjecture (`collatz.lean`):
every positive integer `n > 0` lying on a periodic Collatz orbit (`∃ k > 0, collatz^[k] n = n`)
must belong to the trivial `{1, 4, 2}` cycle, i.e., must reach `1` in finitely many steps.

Combined with `open-collatz-sub-all-orbits-bounded.lean` (every positive orbit is bounded), this
statement is **logically equivalent** to the full Collatz conjecture (`Collatz ↔ NoNontrivialCycles
∧ AllOrbitsBounded`), verified zero-`sorry` in
`proofs/millennium-chains/number_theory_frontier_decompositions.lean`. While Eliahou (1993) and
Barina / Hercher ruled out nontrivial cycles below massive length/minimum thresholds, the full
absence of nontrivial positive cycles remains open.
Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion.
-/

/-- The Collatz map `T(n) = n / 2` for even `n` and `3n + 1` for odd `n`. -/
def collatz (n : ℕ) : ℕ := if n % 2 = 0 then n / 2 else 3 * n + 1

/-- Collatz Sub-Lemma [Conjunct 1 → `collatz`]:
    No nontrivial positive Collatz cycles exist: any positive integer `n > 0` that returns to
    itself after `k > 0` iterations reaches `1` in finitely many steps (hence lies in `{1, 2, 4}`).
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ∀ n : ℕ, 0 < n → (∃ k : ℕ, 0 < k ∧ collatz^[k] n = n) → ∃ j : ℕ, collatz^[j] n = 1
