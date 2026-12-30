-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.BoundedGaps.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-bg-c2a-admissible-50tuple-246.lean`:
    verifies `tupleDiam` and admissibility mechanics on a concrete 50-tuple. -/
theorem nonvacuous_bg_c2a_admissible_50tuple_246 :
    tupleDiam (fun i : Fin 50 => 6 * i.val) = 6 * 49 ∧
    Function.Injective (fun i : Fin 50 => 6 * i.val) ∧
    (∀ i : Fin 50, (6 * i.val) % 2 ≠ 1) ∧
    (∀ i : Fin 50, (6 * i.val) % 3 ≠ 1) := by
  refine ⟨?_, ?_, fun i => by omega, fun i => by omega⟩
  · apply le_antisymm
    · unfold tupleDiam
      refine Finset.sup_le fun i _ => Finset.sup_le fun j _ => ?_
      dsimp only
      have hi := i.isLt
      omega
    · unfold tupleDiam
      have h1 : (6 * (49 : Fin 50).val - 6 * (0 : Fin 50).val) ≤
          Finset.univ.sup (fun j : Fin 50 => 6 * (49 : Fin 50).val - 6 * j.val) :=
        Finset.le_sup (f := fun j : Fin 50 => 6 * (49 : Fin 50).val - 6 * j.val) (Finset.mem_univ 0)
      have h2 : Finset.univ.sup (fun j : Fin 50 => 6 * (49 : Fin 50).val - 6 * j.val) ≤
          Finset.univ.sup (fun i : Fin 50 => Finset.univ.sup (fun j : Fin 50 => 6 * i.val - 6 * j.val)) :=
        Finset.le_sup (f := fun i : Fin 50 => Finset.univ.sup (fun j : Fin 50 => 6 * i.val - 6 * j.val))
          (Finset.mem_univ 49)
      exact le_trans (by decide) (le_trans h1 h2)
  · intro i j h
    dsimp only at h
    exact Fin.ext (by omega)
