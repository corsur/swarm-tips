-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.BSD.Defs.V2
import Mathlib.Tactic.NormNum

/-- Machine-checked non-vacuity witness for `chain-bsd-m3-omega2-selmer1-classification.lean`:
    exhibits both semiprime branches of `Omega2SelmerRank1Criterion`:
    `(2, 3)` (`2 * 3 = 6 ≡ 6 mod 8`) and `(5, 41)` (`5 * 41 = 205 ≡ 5 mod 8`, `2 < 5`,
    `41 ≡ 1 mod 8`, `5 ≡ 5 mod 8`, `(5 / 41) = +1`). -/
theorem nonvacuous_chain_bsd_m3_omega2_selmer1_classification :
    (Nat.Prime 2 ∧ Nat.Prime 3 ∧ 2 < 3 ∧
      ((2 * 3) % 8 = 5 ∨ (2 * 3) % 8 = 6 ∨ (2 * 3) % 8 = 7)) ∧
    (Nat.Prime 5 ∧ Nat.Prime 41 ∧ 5 < 41 ∧
      ((5 * 41) % 8 = 5 ∨ (5 * 41) % 8 = 6 ∨ (5 * 41) % 8 = 7) ∧
      2 < 5 ∧ (41 % 8 = 1 ∧ (5 % 8 = 5 ∨ 5 % 8 = 7)) ∧
      jacobiSym (5 : ℤ) 41 = 1) := by
  have hJ : jacobiSym (5 : ℤ) 41 = 1 := by
    change jacobiSym ((5 : ℕ) : ℤ) 41 = 1
    rw [jacobiSym.quadratic_reciprocity_one_mod_four (by decide : 5 % 4 = 1) (by decide : Odd 41)]
    rw [jacobiSym.mod_left]
    norm_num
  refine ⟨⟨by decide, by decide, by decide, Or.inr (Or.inl rfl)⟩,
          ⟨by decide, by decide, by decide, Or.inl rfl, by decide, ⟨rfl, Or.inl rfl⟩, hJ⟩⟩
