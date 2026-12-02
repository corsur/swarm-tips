-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Algebra.BigOperators.Group.Finset.Basic
import Mathlib.Algebra.Order.BigOperators.Group.Finset

private def efxBundleUtility {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Fin 4) (i j : Fin 4) : ℕ :=
  Finset.sum (Finset.univ.filter (fun g : Fin m => alloc g = j)) (fun g => v i g)

private def IsEFX4 {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Fin 4) : Prop :=
  ∀ (i j : Fin 4) (g : Fin m),
    alloc g = j →
      efxBundleUtility v alloc i j ≤ efxBundleUtility v alloc i i + v i g

private def sampleVal : Fin 4 → Fin 6 → ℕ :=
  fun i g => 1 + (i.val + 1) * (g.val + 1)

private def sampleAlloc : Fin 6 → Fin 4
  | ⟨0, _⟩ => 2
  | ⟨1, _⟩ => 3
  | ⟨2, _⟩ => 3
  | ⟨3, _⟩ => 2
  | ⟨4, _⟩ => 1
  | ⟨5, _⟩ => 0

/-- Machine-checked non-vacuity witness for `bidir-phil-efx-four-agents.lean`:
    (1) Exhibits a heterogeneous, strictly positive 4-agent, 6-good instance with an explicit
        complete EFX allocation;
    (2) Proves that exact envy-freeness fails for 4 agents and 3 strictly positive identical goods
        (confirming EFX is a genuinely non-trivial relaxation). -/
theorem nonvacuous_efx_four_agents :
    ((∀ (i : Fin 4) (g : Fin 6), 0 < sampleVal i g) ∧
      IsEFX4 sampleVal sampleAlloc) ∧
    (¬ ∃ (alloc : Fin 3 → Fin 4),
      ∀ (i j : Fin 4),
        efxBundleUtility (fun _ _ => 1) alloc i j ≤ efxBundleUtility (fun _ _ => 1) alloc i i) := by
  refine ⟨⟨?_, ?_⟩, ?_⟩
  · decide
  · unfold IsEFX4; decide
  · intro ⟨alloc, hEF⟩
    have hcard :
        (Finset.univ.image alloc).card ≤ (Finset.univ : Finset (Fin 3)).card :=
      Finset.card_image_le
    have hlt : (Finset.univ.image alloc).card < (Finset.univ : Finset (Fin 4)).card := by
      simpa using Nat.lt_of_le_of_lt hcard (by decide : 3 < 4)
    have hne : Finset.univ.image alloc ≠ (Finset.univ : Finset (Fin 4)) := by
      intro heq
      rw [heq] at hlt
      exact Nat.lt_irrefl _ hlt
    have hex : ∃ i : Fin 4, i ∉ Finset.univ.image alloc := by
      by_contra hall
      apply hne
      ext x
      simp only [Finset.mem_univ, iff_true]
      by_contra hx
      exact hall ⟨x, hx⟩
    rcases hex with ⟨i, hi⟩
    have hi_zero : efxBundleUtility (fun _ _ => 1) alloc i i = 0 := by
      unfold efxBundleUtility
      have hempty : Finset.univ.filter (fun g : Fin 3 => alloc g = i) = ∅ := by
        ext g
        simp only [Finset.mem_filter, Finset.mem_univ, true_and, Finset.notMem_empty, iff_false]
        intro hgi
        exact hi (Finset.mem_image.mpr ⟨g, Finset.mem_univ g, hgi⟩)
      simp [hempty]
    have h0_pos : 1 ≤ efxBundleUtility (fun _ _ => 1) alloc i (alloc 0) := by
      unfold efxBundleUtility
      have hmem : (0 : Fin 3) ∈ Finset.univ.filter (fun g : Fin 3 => alloc g = alloc 0) := by
        simp
      have hle := Finset.single_le_sum (f := fun _ : Fin 3 => (1 : ℕ)) (fun _ _ => Nat.zero_le _) hmem
      exact hle
    have hle := hEF i (alloc 0)
    omega
