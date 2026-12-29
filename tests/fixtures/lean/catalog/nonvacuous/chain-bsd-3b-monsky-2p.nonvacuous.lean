-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.BSD.Defs.V2

/-- Machine-checked non-vacuity witness for `chain-bsd-3b-monsky-2p.lean`:
    primes `q = 3` (`3 % 8 = 3`) and `q = 7` (`7 % 8 = 7`) satisfy all hypotheses of
    `Monsky2PTheorem`, and `2 * 3 = 6`, `2 * 7 = 14` are explicitly congruent numbers
    witnessed by `(3, 4, 5, 1)` and `(16, 63, 65, 6)`. -/
theorem nonvacuous_chain_bsd_3b_monsky_2p :
    (Nat.Prime 3 ∧ (3 % 8 = 3 ∨ 3 % 8 = 7) ∧ isCongruentNumber (2 * 3)) ∧
    (Nat.Prime 7 ∧ (7 % 8 = 3 ∨ 7 % 8 = 7) ∧ isCongruentNumber (2 * 7)) := by
  refine ⟨⟨by decide, Or.inl rfl, ⟨3, 4, 5, 1, by decide⟩⟩,
          ⟨by decide, Or.inr rfl, ⟨16, 63, 65, 6, by decide⟩⟩⟩
