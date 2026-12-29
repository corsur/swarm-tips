-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.BSD.Defs.V2

/-- Machine-checked non-vacuity witness for `open-bsd-parity-conjecture-congruent.lean`:
    `n = 5` and `n = 7` are squarefree positive congruent numbers with explicit right-triangle
    witnesses `(9, 40, 41, 6)` and `(175, 288, 337, 60)` and computable odd-prime lists. -/
theorem nonvacuous_open_bsd_parity_conjecture_congruent :
    (isSquarefreePos 5 ∧ isCongruentNumber 5 ∧ oddPrimeList 5 = [5]) ∧
    (isSquarefreePos 7 ∧ isCongruentNumber 7 ∧ oddPrimeList 7 = [7]) := by
  have h5p : oddPrimeList 5 = [5] := by
    simp [oddPrimeList, Nat.primeFactorsList_prime (by decide : Nat.Prime 5)]
  have h7p : oddPrimeList 7 = [7] := by
    simp [oddPrimeList, Nat.primeFactorsList_prime (by decide : Nat.Prime 7)]
  refine ⟨⟨show 0 < 5 ∧ ∀ p ≤ 5, Nat.Prime p → ¬ p * p ∣ 5 by decide,
            ⟨9, 40, 41, 6, by decide⟩, h5p⟩,
          ⟨show 0 < 7 ∧ ∀ p ≤ 7, Nat.Prime p → ¬ p * p ∣ 7 by decide,
            ⟨175, 288, 337, 60, by decide⟩, h7p⟩⟩
