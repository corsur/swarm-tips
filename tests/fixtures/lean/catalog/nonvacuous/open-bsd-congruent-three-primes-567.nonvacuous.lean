-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Nat.Prime.Basic
import SwarmProofs.Chains.BSD.Defs.V1

/-- Machine-checked non-vacuity witness for `open-bsd-congruent-three-primes-567.lean`:
    exhibits concrete distinct prime triples `p < q < r` hitting all three residue classes
    `5, 6, 7 (mod 8)` (`3*5*11 = 165 ≡ 5`, `2*3*5 = 30 ≡ 6`, `3*7*11 = 231 ≡ 7`) and
    verifies `isCongruentNumber 30` via the `(5, 12, 13)` right triangle. -/
theorem nonvacuous_bsd_congruent_three_primes_567 :
    (Nat.Prime 3 ∧ Nat.Prime 5 ∧ Nat.Prime 11 ∧ 3 < 5 ∧ 5 < 11 ∧ (3 * 5 * 11) % 8 = 5) ∧
    (Nat.Prime 2 ∧ Nat.Prime 3 ∧ Nat.Prime 5 ∧ 2 < 3 ∧ 3 < 5 ∧ (2 * 3 * 5) % 8 = 6 ∧
      isCongruentNumber (2 * 3 * 5)) ∧
    (Nat.Prime 3 ∧ Nat.Prime 7 ∧ Nat.Prime 11 ∧ 3 < 7 ∧ 7 < 11 ∧ (3 * 7 * 11) % 8 = 7) := by
  refine ⟨⟨by decide, by decide, by decide, by decide, by decide, by decide⟩,
          ⟨by decide, by decide, by decide, by decide, by decide, by decide,
            ⟨5, 12, 13, 1, by decide⟩⟩,
          ⟨by decide, by decide, by decide, by decide, by decide, by decide⟩⟩
