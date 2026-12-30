-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.BSD.Defs.V2

/-- Machine-checked non-vacuity witness for `chain-bsd-m2-two-descent-rank-zero.lean`:
    `n = 1` and `n = 2` are squarefree positive integers with empty `oddPrimeList`, hence
    `monskySelmerRank 1 = 0` and `monskySelmerRank 2 = 0`. -/
theorem nonvacuous_chain_bsd_m2_two_descent_rank_zero :
    (isSquarefreePos 1 ∧ monskySelmerRank 1 = 0) ∧
    (isSquarefreePos 2 ∧ monskySelmerRank 2 = 0) := by
  refine ⟨⟨show 0 < 1 ∧ ∀ p ≤ 1, Nat.Prime p → ¬ p * p ∣ 1 by decide, ?_⟩,
          ⟨show 0 < 2 ∧ ∀ p ≤ 2, Nat.Prime p → ¬ p * p ∣ 2 by decide, ?_⟩⟩
  · unfold monskySelmerRank
    have h1 : oddPrimeList 1 = [] := by simp [oddPrimeList]
    simp [h1]
  · unfold monskySelmerRank
    have h2 : oddPrimeList 2 = [] := by
      simp [oddPrimeList, Nat.primeFactorsList_prime (by decide : Nat.Prime 2)]
    simp [h2]
