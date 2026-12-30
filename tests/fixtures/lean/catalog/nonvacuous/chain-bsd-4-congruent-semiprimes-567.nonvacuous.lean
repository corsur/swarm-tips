-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Nat.Prime.Basic
import SwarmProofs.Chains.BSD.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-bsd-4-congruent-semiprimes-567.lean`:
    exhibits concrete distinct prime pairs `p < q` hitting all three residue classes
    `5, 6, 7 (mod 8)` (`3*7 = 21 ≡ 5`, `2*3 = 6 ≡ 6`, `3*5 = 15 ≡ 7`) and verifies
    congruent-number right triangles for each (`(24, 7, 25)` / `d=2`, `(3, 4, 5)` / `d=1`,
    `(8, 15, 17)` / `d=2`), plus an instance of the open `s₂ = 3` Legendre-split semiprime
    case `13 * 17 = 221 ≡ 5 (mod 8)` (`13 ≡ 5`, `17 ≡ 1`, `(13/17) = +1`). -/
theorem nonvacuous_chain_bsd_4_congruent_semiprimes_567 :
    (Nat.Prime 3 ∧ Nat.Prime 7 ∧ 3 < 7 ∧ (3 * 7) % 8 = 5 ∧ isCongruentNumber (3 * 7)) ∧
    (Nat.Prime 2 ∧ Nat.Prime 3 ∧ 2 < 3 ∧ (2 * 3) % 8 = 6 ∧ isCongruentNumber (2 * 3)) ∧
    (Nat.Prime 3 ∧ Nat.Prime 5 ∧ 3 < 5 ∧ (3 * 5) % 8 = 7 ∧ isCongruentNumber (3 * 5)) ∧
    (Nat.Prime 13 ∧ Nat.Prime 17 ∧ 13 < 17 ∧ (13 * 17) % 8 = 5) := by
  refine ⟨⟨by decide, by decide, by decide, by decide, ⟨24, 7, 25, 2, by decide⟩⟩,
          ⟨by decide, by decide, by decide, by decide, ⟨3, 4, 5, 1, by decide⟩⟩,
          ⟨by decide, by decide, by decide, by decide, ⟨8, 15, 17, 2, by decide⟩⟩,
          ⟨by decide, by decide, by decide, by decide⟩⟩
