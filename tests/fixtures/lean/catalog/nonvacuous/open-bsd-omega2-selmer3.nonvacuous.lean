-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.BSD.Defs.V2
import Mathlib.Tactic.NormNum

/-- Machine-checked non-vacuity witness for `open-bsd-omega2-selmer3.lean`:
    semiprime `(5, 41)` satisfies the Selmer-rank-3 arithmetic signature (`5 * 41 = 205 ≡ 5 mod 8`,
    `(5 / 41) = +1`), and semiprime `(3, 7)` (`21 ≡ 5 mod 8`) is explicitly congruent via
    `(7, 24, 25, 2)`. -/
theorem nonvacuous_open_bsd_omega2_selmer3 :
    (Nat.Prime 5 ∧ Nat.Prime 41 ∧ 5 < 41 ∧ (5 * 41) % 8 = 5 ∧ jacobiSym (5 : ℤ) 41 = 1) ∧
    (Nat.Prime 3 ∧ Nat.Prime 7 ∧ 3 < 7 ∧ (3 * 7) % 8 = 5 ∧
      isSquarefreePos (3 * 7) ∧ isCongruentNumber (3 * 7)) := by
  have hJ : jacobiSym (5 : ℤ) 41 = 1 := by
    change jacobiSym ((5 : ℕ) : ℤ) 41 = 1
    rw [jacobiSym.quadratic_reciprocity_one_mod_four (by decide : 5 % 4 = 1) (by decide : Odd 41)]
    rw [jacobiSym.mod_left]
    norm_num
  refine ⟨⟨by decide, by decide, by decide, rfl, hJ⟩,
          ⟨by decide, by decide, by decide, rfl,
            show 0 < 21 ∧ ∀ p ≤ 21, Nat.Prime p → ¬ p * p ∣ 21 by decide,
            ⟨7, 24, 25, 2, by decide⟩⟩⟩
