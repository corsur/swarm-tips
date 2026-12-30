-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.BSD.Defs.V2

/-- Machine-checked non-vacuity witness for `chain-bsd-m1-monsky-parity.lean`:
    `n = 5` and `n = 7` satisfy `isSquarefreePos n` and `n % 8 ∈ {5, 6, 7}`, with
    exact odd-prime lists and nonzero Monsky `ZMod 2` matrix entries. -/
theorem nonvacuous_chain_bsd_m1_monsky_parity :
    (isSquarefreePos 5 ∧ (5 % 8 = 5 ∨ 5 % 8 = 6 ∨ 5 % 8 = 7) ∧
      oddPrimeList 5 = [5] ∧
      monskyMatrixOdd [5] (Sum.inl ⟨0, by decide⟩) (Sum.inl ⟨0, by decide⟩) = 1) ∧
    (isSquarefreePos 7 ∧ (7 % 8 = 5 ∨ 7 % 8 = 6 ∨ 7 % 8 = 7) ∧
      oddPrimeList 7 = [7] ∧
      monskyMatrixOdd [7] (Sum.inr ⟨0, by decide⟩) (Sum.inr ⟨0, by decide⟩) = 1) := by
  have h5p : oddPrimeList 5 = [5] := by
    simp [oddPrimeList, Nat.primeFactorsList_prime (by decide : Nat.Prime 5)]
  have h7p : oddPrimeList 7 = [7] := by
    simp [oddPrimeList, Nat.primeFactorsList_prime (by decide : Nat.Prime 7)]
  have hm5 : monskyMatrixOdd [5] (Sum.inl ⟨0, by decide⟩) (Sum.inl ⟨0, by decide⟩) = 1 := by
    simp [monskyMatrixOdd, monskyBlockA, monskyDiagTwo, legendreBit,
      jacobiSym.at_two (by decide : Odd 5)]
  have hm7 : monskyMatrixOdd [7] (Sum.inr ⟨0, by decide⟩) (Sum.inr ⟨0, by decide⟩) = 1 := by
    simp [monskyMatrixOdd, monskyBlockA, monskyDiagNeg1, monskyDiagTwo, legendreBit,
      jacobiSym.at_neg_one (by decide : Odd 7), jacobiSym.at_two (by decide : Odd 7)]
  refine ⟨⟨show 0 < 5 ∧ ∀ p ≤ 5, Nat.Prime p → ¬ p * p ∣ 5 by decide,
           Or.inl rfl, h5p, hm5⟩,
          ⟨show 0 < 7 ∧ ∀ p ≤ 7, Nat.Prime p → ¬ p * p ∣ 7 by decide,
           Or.inr (Or.inr rfl), h7p, hm7⟩⟩
