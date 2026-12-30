-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.FinCases
import SwarmProofs.Chains.BoundedGaps.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-bg-1-admissible-5tuple.lean`:
    directly verifies injectivity, missed residues at `p = 2, 3, 5`, and `tupleDiam = 12`
    for `![0, 2, 6, 8, 12]`. -/
theorem nonvacuous_bg_1_admissible_5tuple :
    Function.Injective (![0, 2, 6, 8, 12] : Fin 5 → ℕ) ∧
    (∀ i : Fin 5, (![0, 2, 6, 8, 12] : Fin 5 → ℕ) i % 2 ≠ 1) ∧
    (∀ i : Fin 5, (![0, 2, 6, 8, 12] : Fin 5 → ℕ) i % 3 ≠ 1) ∧
    (∀ i : Fin 5, (![0, 2, 6, 8, 12] : Fin 5 → ℕ) i % 5 ≠ 4) ∧
    tupleDiam (![0, 2, 6, 8, 12] : Fin 5 → ℕ) = 12 := by
  refine ⟨fun i j h => by fin_cases i <;> fin_cases j <;> simp_all,
          fun i => by fin_cases i <;> decide,
          fun i => by fin_cases i <;> decide,
          fun i => by fin_cases i <;> decide,
          by decide⟩
