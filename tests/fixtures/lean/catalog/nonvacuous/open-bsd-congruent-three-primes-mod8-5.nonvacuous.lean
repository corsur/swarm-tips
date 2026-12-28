-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Nat.Prime.Basic
import SwarmProofs.Chains.BSD.Defs.V1

/-- Machine-checked non-vacuity witness for `open-bsd-congruent-three-primes-mod8-5.lean`:
    exhibits the concrete distinct prime triple `3 < 5 < 11` with `3 * 5 * 11 = 165 ≡ 5 (mod 8)`
    and verifies `isCongruentNumber (3 * 5 * 11)` via the rational right triangle
    `(135/12, 352/12, 377/12)`. -/
theorem nonvacuous_bsd_congruent_three_primes_mod8_5 :
    Nat.Prime 3 ∧ Nat.Prime 5 ∧ Nat.Prime 11 ∧
    3 < 5 ∧ 5 < 11 ∧ (3 * 5 * 11) % 8 = 5 ∧
    isCongruentNumber (3 * 5 * 11) := by
  refine ⟨by decide, by decide, by decide,
          by decide, by decide, by decide,
          ⟨135, 352, 377, 12, by decide⟩⟩
