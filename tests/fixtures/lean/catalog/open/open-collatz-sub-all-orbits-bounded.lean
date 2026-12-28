-- @lean-policy: 4
import Mathlib.Logic.Function.Iterate

/-!
# Collatz Conjecture Decomposition [Conjunct 2]: No Divergent Positive Orbits (All Orbits Bounded)

Second half of the exact conjunctive equivalence for the Collatz (`3n + 1`) conjecture
(`collatz.lean`): every positive integer `n > 0` has a bounded Collatz trajectory
(`∃ B : ℕ, ∀ k : ℕ, collatz^[k] n ≤ B`), ruling out divergent orbits tending to infinity.

Combined with `open-collatz-sub-no-nontrivial-cycles.lean` (no nontrivial positive cycles), this
statement is **logically equivalent** to the full Collatz conjecture (`Collatz ↔ NoNontrivialCycles
∧ AllOrbitsBounded`), verified zero-`sorry` in
`proofs/millennium-chains/number_theory_frontier_decompositions.lean`. Tao (2019) proved almost
all orbits attain almost bounded values, but ruling out every divergent positive orbit remains
open.
Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion.
-/

/-- The Collatz map `T(n) = n / 2` for even `n` and `3n + 1` for odd `n`. -/
def collatz (n : ℕ) : ℕ := if n % 2 = 0 then n / 2 else 3 * n + 1

/-- Collatz Sub-Lemma [Conjunct 2 → `collatz`]:
    Every positive integer `n > 0` has a uniformly bounded Collatz orbit.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ∀ n : ℕ, 0 < n → ∃ B : ℕ, ∀ k : ℕ, collatz^[k] n ≤ B
