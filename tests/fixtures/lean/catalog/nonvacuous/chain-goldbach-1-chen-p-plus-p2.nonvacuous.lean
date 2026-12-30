-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Collatz.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-goldbach-1-chen-p-plus-p2.lean`:
    even integers `4 = 2 + 2` (prime + prime) and `14 = 5 + 3 * 3` (prime + semiprime) witness
    both branches of Chen's `p + P₂` decomposition. -/
theorem nonvacuous_chain_goldbach_1_chen_p_plus_p2 :
    (Even 4 ∧ ∃ p m : ℕ, Nat.Prime p ∧
      (Nat.Prime m ∨ ∃ q₁ q₂ : ℕ, Nat.Prime q₁ ∧ Nat.Prime q₂ ∧ m = q₁ * q₂) ∧ 4 = p + m) ∧
    (Even 14 ∧ ∃ p m : ℕ, Nat.Prime p ∧
      (Nat.Prime m ∨ ∃ q₁ q₂ : ℕ, Nat.Prime q₁ ∧ Nat.Prime q₂ ∧ m = q₁ * q₂) ∧ 14 = p + m) := by
  refine ⟨⟨⟨2, rfl⟩, 2, 2, by decide, Or.inl (by decide), rfl⟩,
          ⟨⟨7, rfl⟩, 5, 9, by decide, Or.inr ⟨3, 3, by decide, by decide, rfl⟩, rfl⟩⟩
