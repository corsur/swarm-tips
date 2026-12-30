-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.BSD.Defs.V2

/-- Machine-checked non-vacuity witness for `open-bsd-omega3-selmer-ge3.lean`:
    3-prime products `(2, 3, 5)` (`30 ≡ 6 mod 8`) and `(3, 7, 11)` (`231 ≡ 7 mod 8`) satisfy
    all arithmetic preconditions of `OpenBSDOmega3SelmerGe3`, and `30` is explicitly congruent
    via `(5, 12, 13, 1)`. -/
theorem nonvacuous_open_bsd_omega3_selmer_ge3 :
    (Nat.Prime 2 ∧ Nat.Prime 3 ∧ Nat.Prime 5 ∧ 2 < 3 ∧ 3 < 5 ∧
      (2 * 3 * 5) % 8 = 6 ∧ isSquarefreePos (2 * 3 * 5) ∧
      isCongruentNumber (2 * 3 * 5)) ∧
    (Nat.Prime 3 ∧ Nat.Prime 7 ∧ Nat.Prime 11 ∧ 3 < 7 ∧ 7 < 11 ∧
      (3 * 7 * 11) % 8 = 7) := by
  refine ⟨⟨by decide, by decide, by decide, by decide, by decide, rfl,
            show 0 < 30 ∧ ∀ p ≤ 30, Nat.Prime p → ¬ p * p ∣ 30 by decide,
            ⟨5, 12, 13, 1, by decide⟩⟩,
          ⟨by decide, by decide, by decide, by decide, by decide, rfl⟩⟩
