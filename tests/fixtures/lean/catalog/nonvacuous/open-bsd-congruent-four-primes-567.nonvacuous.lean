-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Nat.Prime.Basic
import SwarmProofs.Chains.BSD.Defs.V1

/-- Machine-checked non-vacuity witness for `open-bsd-congruent-four-primes-567.lean`:
    exhibits concrete distinct prime quadruples `p < q < r < s` hitting all three residue
    classes `5, 6, 7 (mod 8)` (`3*5*7*13 = 1365 ≡ 5`, `2*3*5*13 = 390 ≡ 6`,
    `3*5*11*19 = 3135 ≡ 7`) and verifies `isCongruentNumber` for every one of them via
    explicit rational right triangles `(351, 280, 449)/6`, `(39, 80, 89)/2`, and
    `(209, 120, 241)/2`. -/
theorem nonvacuous_bsd_congruent_four_primes_567 :
    (Nat.Prime 3 ∧ Nat.Prime 5 ∧ Nat.Prime 7 ∧ Nat.Prime 13 ∧
      3 < 5 ∧ 5 < 7 ∧ 7 < 13 ∧ (3 * 5 * 7 * 13) % 8 = 5 ∧
      isCongruentNumber (3 * 5 * 7 * 13)) ∧
    (Nat.Prime 2 ∧ Nat.Prime 3 ∧ Nat.Prime 5 ∧ Nat.Prime 13 ∧
      2 < 3 ∧ 3 < 5 ∧ 5 < 13 ∧ (2 * 3 * 5 * 13) % 8 = 6 ∧
      isCongruentNumber (2 * 3 * 5 * 13)) ∧
    (Nat.Prime 3 ∧ Nat.Prime 5 ∧ Nat.Prime 11 ∧ Nat.Prime 19 ∧
      3 < 5 ∧ 5 < 11 ∧ 11 < 19 ∧ (3 * 5 * 11 * 19) % 8 = 7 ∧
      isCongruentNumber (3 * 5 * 11 * 19)) := by
  refine ⟨⟨by decide, by decide, by decide, by decide,
            by decide, by decide, by decide, by decide,
            ⟨351, 280, 449, 6, by decide⟩⟩,
          ⟨by decide, by decide, by decide, by decide,
            by decide, by decide, by decide, by decide,
            ⟨39, 80, 89, 2, by decide⟩⟩,
          ⟨by decide, by decide, by decide, by decide,
            by decide, by decide, by decide, by decide,
            ⟨209, 120, 241, 2, by decide⟩⟩⟩
