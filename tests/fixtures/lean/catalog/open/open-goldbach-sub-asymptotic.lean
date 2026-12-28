-- @lean-policy: 4
import Mathlib.Data.Nat.Prime.Basic

/-!
# Goldbach Conjecture Stepping Stone: Asymptotic Binary Goldbach Conjecture

Asymptotic relaxation of the full binary Goldbach conjecture (`goldbach.lean`): asserts that there
exists a threshold `N₀ : ℕ` such that every even integer `n ≥ N₀` is the sum of two primes.

While Helfgott (2013) settled the ternary Goldbach conjecture for all odd integers `≥ 7`, and
Chen's theorem (1973) shows every sufficiently large even integer is `p + P₂` (a prime plus a
semiprime), even the asymptotic binary Goldbach conjecture remains unconditionally open as of
December 2026. The full binary Goldbach conjecture (`n > 2`) implies this statement immediately
with `N₀ = 4`.
Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion.
-/

/-- Asymptotic Binary Goldbach Conjecture [Child → `goldbach`]:
    There exists a threshold `N₀ : ℕ` such that every even integer `n ≥ N₀` is expressible as
    the sum of two prime numbers.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ∃ N₀ : ℕ, ∀ n : ℕ, N₀ ≤ n → Even n → ∃ p q : ℕ, Nat.Prime p ∧ Nat.Prime q ∧ n = p + q
