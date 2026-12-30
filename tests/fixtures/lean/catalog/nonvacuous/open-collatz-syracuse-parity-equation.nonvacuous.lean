-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Collatz.Defs.V1

/-- Machine-checked non-vacuity witness for `open-collatz-syracuse-parity-equation.lean`:
    nonempty positive exponent lists `[2]` and `[2, 2]` satisfy the Syracuse cycle equation
    at the trivial solution `x = 1` (`2^2 * 1 = 3^1 * 1 + 1` and `2^4 * 1 = 3^2 * 1 + 7`). -/
theorem nonvacuous_open_collatz_syracuse_parity_equation :
    (([2] : List ℕ) ≠ [] ∧ (∀ v ∈ ([2] : List ℕ), 1 ≤ v) ∧
      0 < 1 ∧ 2 ^ ([2] : List ℕ).sum * 1 = 3 ^ ([2] : List ℕ).length * 1 + syrNum [2]) ∧
    (([2, 2] : List ℕ) ≠ [] ∧ (∀ v ∈ ([2, 2] : List ℕ), 1 ≤ v) ∧
      0 < 1 ∧ 2 ^ ([2, 2] : List ℕ).sum * 1 = 3 ^ ([2, 2] : List ℕ).length * 1 + syrNum [2, 2]) := by
  refine ⟨⟨by decide, by decide, by decide, by decide⟩,
          ⟨by decide, by decide, by decide, by decide⟩⟩
