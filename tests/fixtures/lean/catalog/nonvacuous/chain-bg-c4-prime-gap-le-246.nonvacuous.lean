-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.BoundedGaps.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-bg-c4-prime-gap-le-246.lean`:
    exhibits concrete prime pairs `(2, 3)` (gap `1 ≤ 246`) and `(101, 103)` (gap `2 ≤ 246`). -/
theorem nonvacuous_bg_c4_prime_gap_le_246 :
    (Nat.Prime 2 ∧ Nat.Prime 3 ∧ 2 < 3 ∧ 3 - 2 ≤ 246) ∧
    (Nat.Prime 101 ∧ Nat.Prime 103 ∧ 101 < 103 ∧ 103 - 101 ≤ 246) := by
  decide
