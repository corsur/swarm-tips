-- @lean-policy: 4
import Mathlib.Data.Nat.Prime.Basic

/-!
# Twin Primes Stepping Stone [Level 1]: Infinitely Many Prime Pairs with Gap ≤ 6

Level-1 stepping stone sitting strictly between the Twin Prime Conjecture (`twin-primes.lean`,
gap `= 2`) and `open-twin-primes-sub-gap-le-12.lean` (gap `≤ 12`): asserts that
`liminf (p_{n+1} - p_n) ≤ 6`, i.e., for every `N : ℕ`, there exist primes `N ≤ p < q` with
`q - p ≤ 6`.

Following Zhang (2013), Maynard (2013), Tao, Polymath8b (`≤ 246`), Stadlmann (2024, `≤ 240`), and
Song–Yue (December 2026, `H₁ ≤ 168`), the best unconditional upper bound on `liminf (p_{n+1} - p_n)`
remains `168`. Achieving `H₁ ≤ 6` is known only conditionally under the generalized Elliott–Halberstam
conjecture (Polymath8b) and remains unconditionally open as of December 2026.
Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion.
-/

/-- Twin Primes Stepping Stone [Level 1: `twin-primes` → here → `open-twin-primes-sub-gap-le-12`]:
    For every `N : ℕ`, there exist primes `p` and `q` with `N ≤ p < q` and `q - p ≤ 6`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ∀ N : ℕ, ∃ p q : ℕ, N ≤ p ∧ Nat.Prime p ∧ Nat.Prime q ∧ p < q ∧ q - p ≤ 6
