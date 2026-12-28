-- @lean-policy: 4
import Mathlib.Data.Nat.Prime.Basic

/-!
# Twin Primes Stepping Stone [Level 2]: Infinitely Many Prime Pairs with Gap ≤ 12

Level-2 stepping stone sitting strictly below `open-twin-primes-sub-gap-le-6.lean` (gap `≤ 6`) and
`twin-primes.lean` (gap `= 2`), and well below the unconditional Maynard–Tao / Polymath8b (`246`) /
Stadlmann (`240`) / Song–Yue (December 2026, `H₁ ≤ 168`) prime-gap frontier: asserts that
`liminf (p_{n+1} - p_n) ≤ 12`, i.e., for every `N : ℕ`, there exist primes `N ≤ p < q` with
`q - p ≤ 12`.

Even assuming the full Elliott–Halberstam conjecture (`θ = 1`), the Maynard–Tao sieve attains
`H₁ ≤ 12` (Polymath8b), so proving `H₁ ≤ 12` unconditionally remains a major open frontier target
as of December 2026.
Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion.
-/

/-- Twin Primes Stepping Stone [Level 2: `twin-primes` → `open-twin-primes-sub-gap-le-6` → here]:
    For every `N : ℕ`, there exist primes `p` and `q` with `N ≤ p < q` and `q - p ≤ 12`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ∀ N : ℕ, ∃ p q : ℕ, N ≤ p ∧ Nat.Prime p ∧ Nat.Prime q ∧ p < q ∧ q - p ≤ 12
