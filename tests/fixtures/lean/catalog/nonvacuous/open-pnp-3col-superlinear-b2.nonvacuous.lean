-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import Mathlib.Tactic.FinCases
import SwarmProofs.Chains.Circuits.Defs.V1

private def edgeCountW (v : ℕ) : ℕ :=
  v * (v - 1) / 2

private def edgeIdxW (i j : ℕ) : ℕ :=
  j * (j - 1) / 2 + i

private def hasEdgeW (v : ℕ) (x : Fin (edgeCountW v) → Bool) (i j : Fin v) : Bool :=
  if i.val < j.val then
    if hlt : edgeIdxW i.val j.val < edgeCountW v then
      x ⟨edgeIdxW i.val j.val, hlt⟩
    else
      false
  else
    false

private def Is3ColorableW (v : ℕ) (x : Fin (edgeCountW v) → Bool) : Prop :=
  ∃ (c : Fin v → Fin 3),
    ∀ (i j : Fin v), i.val < j.val → hasEdgeW v x i j = true → c i ≠ c j

private lemma edgeIdxW_lt (v i j : ℕ) (hij : i < j) (hjv : j < v) :
    edgeIdxW i j < edgeCountW v := by
  unfold edgeIdxW edgeCountW
  have h1 : j * (j - 1) / 2 + i < j * (j - 1) / 2 + j := Nat.add_lt_add_left hij _
  have h2 : j * (j - 1) / 2 + j = (j + 1) * j / 2 := by
    cases j with
    | zero => omega
    | succ m =>
        simp only [Nat.add_sub_cancel]
        have hmul : (m + 1) * m + 2 * (m + 1) = (m + 2) * (m + 1) := by
          calc
            (m + 1) * m + 2 * (m + 1) = m * (m + 1) + 2 * (m + 1) := by rw [Nat.mul_comm]
            _ = (m + 2) * (m + 1) := by rw [Nat.add_mul]
        have hdiv : (m + 1) * m / 2 + (m + 1) = ((m + 1) * m + 2 * (m + 1)) / 2 := by
          rw [Nat.add_mul_div_left _ _ (by decide : 0 < 2)]
        rw [hdiv, hmul]
  have h3 : (j + 1) * j ≤ v * (v - 1) := by
    have hv1 : j ≤ v - 1 := by omega
    have hv2 : j + 1 ≤ v := by omega
    exact Nat.mul_le_mul hv2 hv1
  have h4 : (j + 1) * j / 2 ≤ v * (v - 1) / 2 := Nat.div_le_div_right h3
  omega

/-- Machine-checked non-vacuity witness for `open-pnp-3col-superlinear-b2.lean`:
    proves `edgeIdx < edgeCount v` for all `i < j < v`, proves `K₃` is 3-colorable,
    and proves `K₄` is NOT 3-colorable (ruling out any constant/degenerate predicate bug). -/
theorem nonvacuous_pnp_3col_superlinear_b2 :
    (∀ v i j, i < j → j < v → edgeIdxW i j < edgeCountW v) ∧
    Is3ColorableW 3 (fun _ => true) ∧
    ¬ Is3ColorableW 4 (fun _ => true) := by
  refine ⟨edgeIdxW_lt, ?_, ?_⟩
  · refine ⟨id, ?_⟩
    intro i j hij _ hEq
    exact Nat.ne_of_lt hij (congrArg Fin.val hEq)
  · rintro ⟨c, hc⟩
    have h01 : (c 0).val ≠ (c 1).val := Fin.val_ne_of_ne (hc 0 1 (by decide) (by decide))
    have h02 : (c 0).val ≠ (c 2).val := Fin.val_ne_of_ne (hc 0 2 (by decide) (by decide))
    have h03 : (c 0).val ≠ (c 3).val := Fin.val_ne_of_ne (hc 0 3 (by decide) (by decide))
    have h12 : (c 1).val ≠ (c 2).val := Fin.val_ne_of_ne (hc 1 2 (by decide) (by decide))
    have h13 : (c 1).val ≠ (c 3).val := Fin.val_ne_of_ne (hc 1 3 (by decide) (by decide))
    have h23 : (c 2).val ≠ (c 3).val := Fin.val_ne_of_ne (hc 2 3 (by decide) (by decide))
    have b0 := (c 0).isLt
    have b1 := (c 1).isLt
    have b2 := (c 2).isLt
    have b3 := (c 3).isLt
    omega
