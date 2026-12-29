-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.BSD.Defs.V2

/-- Machine-checked non-vacuity witness for `chain-bsd-m4-selmer1-implies-congruent.lean`:
    `n = 5` and `n = 7` are squarefree positive congruent numbers with explicit rational
    right-triangle witnesses `(9, 40, 41, 6)` and `(175, 288, 337, 60)`. -/
theorem nonvacuous_chain_bsd_m4_selmer1_implies_congruent :
    (isSquarefreePos 5 ∧ oddPrimeList 5 = [5] ∧ isCongruentNumber 5) ∧
    (isSquarefreePos 7 ∧ oddPrimeList 7 = [7] ∧ isCongruentNumber 7) := by
  have h5p : oddPrimeList 5 = [5] := by
    simp [oddPrimeList, Nat.primeFactorsList_prime (by decide : Nat.Prime 5)]
  have h7p : oddPrimeList 7 = [7] := by
    simp [oddPrimeList, Nat.primeFactorsList_prime (by decide : Nat.Prime 7)]
  refine ⟨⟨show 0 < 5 ∧ ∀ p ≤ 5, Nat.Prime p → ¬ p * p ∣ 5 by decide, h5p,
            ⟨9, 40, 41, 6, by decide⟩⟩,
          ⟨show 0 < 7 ∧ ∀ p ≤ 7, Nat.Prime p → ¬ p * p ∣ 7 by decide, h7p,
            ⟨175, 288, 337, 60, by decide⟩⟩⟩
