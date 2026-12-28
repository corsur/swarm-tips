-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Nat.Prime.Basic
import SwarmProofs.Chains.BSD.Defs.V1

/-- Machine-checked non-vacuity witness for `open-bsd-congruent-three-primes-mod8-6.lean`:
    exhibits the concrete distinct odd primes `2 < 3 < 5` with `2 * 3 * 5 = 30 ≡ 6 (mod 8)`
    and verifies `isCongruentNumber (2 * 3 * 5)` via the `(5, 12, 13)` right triangle. -/
theorem nonvacuous_bsd_congruent_three_primes_mod8_6 :
    Nat.Prime 3 ∧ Nat.Prime 5 ∧
    2 < 3 ∧ 3 < 5 ∧ (2 * 3 * 5) % 8 = 6 ∧
    isCongruentNumber (2 * 3 * 5) := by
  refine ⟨by decide, by decide,
          by decide, by decide, by decide,
          ⟨5, 12, 13, 1, by decide⟩⟩
