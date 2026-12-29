-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Collatz.Defs.V1

/-- Machine-checked non-vacuity witness for `open-erdos-straus-mordell-840.lean`:
    Mordell residue classes `121` (`4/121 = 1/33 + 1/726 + 1/726`) and `169`
    (`4/169 = 1/52 + 1/338 + 1/676`) both satisfy all preconditions and explicit positive
    Egyptian-fraction decompositions. -/
theorem nonvacuous_open_erdos_straus_mordell_840 :
    (2 ≤ 121 ∧ 121 % 840 = 121 ∧
      ∃ a b c : ℕ, 0 < a ∧ 0 < b ∧ 0 < c ∧ 4 * (a * b * c) = 121 * (b * c + a * c + a * b)) ∧
    (2 ≤ 169 ∧ 169 % 840 = 169 ∧
      ∃ a b c : ℕ, 0 < a ∧ 0 < b ∧ 0 < c ∧ 4 * (a * b * c) = 169 * (b * c + a * c + a * b)) := by
  refine ⟨⟨by decide, rfl, ⟨33, 726, 726, by decide⟩⟩,
          ⟨by decide, rfl, ⟨52, 338, 676, by decide⟩⟩⟩
