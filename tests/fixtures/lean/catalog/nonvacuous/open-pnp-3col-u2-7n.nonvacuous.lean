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

/-- Machine-checked non-vacuity witness for `open-pnp-3col-u2-7n.lean`:
    proves `K₃` is 3-colorable, `K₄` is not 3-colorable, and exhibits a concrete
    De Morgan (`isDeMorganOp`) gate family satisfying every hypothesis of `statementProp`
    strictly below the `7n` bound. -/
theorem nonvacuous_pnp_3col_u2_7n :
    Is3ColorableW 3 (fun _ => true) ∧
    ¬ Is3ColorableW 4 (fun _ => true) ∧
    (∃ (s : ℕ) (gates : ℕ → Gate),
      0 < s ∧ s < 7 * edgeCountW 4 ∧
      (∀ k : ℕ, k < s → isDeMorganOp (gates k).op)) := by
  refine ⟨?_, ?_, ⟨3, xor3DeMorganGates, by decide, by decide, ?_⟩⟩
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
  · intro k hk
    match k, hk with
    | 0, _ => exact ⟨⟨true, true, by decide⟩, ⟨false, false, by decide⟩⟩
    | 1, _ => exact ⟨⟨false, false, by decide⟩, ⟨true, true, by decide⟩⟩
    | 2, _ => exact ⟨⟨true, false, by decide⟩, ⟨false, false, by decide⟩⟩
