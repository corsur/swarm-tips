-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Nat.Prime.Basic
import SwarmProofs.Chains.BSD.Defs.V1

/-- Machine-checked non-vacuity witness for `open-bsd-congruent-three-primes-mod8-7.lean`:
    exhibits the concrete distinct prime triple `3 < 7 < 11` with `3 * 7 * 11 = 231 ≡ 7 (mod 8)`
    and verifies `isCongruentNumber (3 * 7 * 11)` via the rational right triangle
    `(33/2, 56/2, 65/2)`. -/
theorem nonvacuous_bsd_congruent_three_primes_mod8_7 :
    Nat.Prime 3 ∧ Nat.Prime 7 ∧ Nat.Prime 11 ∧
    3 < 7 ∧ 7 < 11 ∧ (3 * 7 * 11) % 8 = 7 ∧
    isCongruentNumber (3 * 7 * 11) := by
  refine ⟨by decide, by decide, by decide,
          by decide, by decide, by decide,
          ⟨33, 56, 65, 2, by decide⟩⟩
