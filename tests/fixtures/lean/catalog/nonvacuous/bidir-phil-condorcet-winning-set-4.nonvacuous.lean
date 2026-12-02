-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Data.Finset.Card
import Mathlib.GroupTheory.Perm.Basic
import Mathlib.Tactic.FinCases

private def IsCondorcetWinningSet {m n : ℕ}
    (rank : Fin n → Equiv.Perm (Fin m)) (S : Finset (Fin m)) : Prop :=
  S.Nonempty ∧
  ∀ (c : Fin m), c ∉ S →
    2 * (Finset.univ.filter (fun i : Fin n => ∀ s ∈ S, (rank i c).val < (rank i s).val)).card < n

private def rot3 : Equiv.Perm (Fin 3) :=
  { toFun := fun x => ⟨(x.val + 1) % 3, Nat.mod_lt _ (by decide)⟩
    invFun := fun x => ⟨(x.val + 2) % 3, Nat.mod_lt _ (by decide)⟩
    left_inv := by intro x; fin_cases x <;> decide
    right_inv := by intro x; fin_cases x <;> decide }

/-- Classic Condorcet 3-voter, 3-candidate cycle:
    - Voter 0: 0 ≻ 1 ≻ 2
    - Voter 1: 2 ≻ 0 ≻ 1
    - Voter 2: 1 ≻ 2 ≻ 0 -/
private def condorcetCycle3 : Fin 3 → Equiv.Perm (Fin 3)
  | ⟨0, _⟩ => Equiv.refl (Fin 3)
  | ⟨1, _⟩ => rot3
  | ⟨2, _⟩ => rot3.symm

/-- Machine-checked non-vacuity witness for `bidir-phil-condorcet-winning-set-4.lean`:
    exhibits Condorcet's 3-voter, 3-candidate paradox cycle where NO singleton candidate is a
    Condorcet winning set, yet `{0, 1}` is a valid Condorcet winning set of size `2 ≤ 4`. -/
theorem nonvacuous_condorcet_winning_set_4 :
    (∀ a : Fin 3, ¬ IsCondorcetWinningSet condorcetCycle3 {a}) ∧
    (({(0 : Fin 3), 1} : Finset (Fin 3)).card ≤ 4 ∧
      IsCondorcetWinningSet condorcetCycle3 {0, 1}) := by
  refine ⟨?_, ?_, ?_⟩
  · intro a hCWS
    fin_cases a
    · have h2 := hCWS.2 2 (by decide)
      dsimp only at h2
      have hcard :
          (Finset.univ.filter (fun i : Fin 3 =>
            ∀ s ∈ ({(0 : Fin 3)} : Finset (Fin 3)),
              (condorcetCycle3 i 2).val < (condorcetCycle3 i s).val)).card = 2 := by
        decide
      change 2 * (Finset.univ.filter (fun i : Fin 3 =>
        ∀ s ∈ ({(0 : Fin 3)} : Finset (Fin 3)),
          (condorcetCycle3 i 2).val < (condorcetCycle3 i s).val)).card < 3 at h2
      omega
    · have h0 := hCWS.2 0 (by decide)
      dsimp only at h0
      have hcard :
          (Finset.univ.filter (fun i : Fin 3 =>
            ∀ s ∈ ({(1 : Fin 3)} : Finset (Fin 3)),
              (condorcetCycle3 i 0).val < (condorcetCycle3 i s).val)).card = 2 := by
        decide
      change 2 * (Finset.univ.filter (fun i : Fin 3 =>
        ∀ s ∈ ({(1 : Fin 3)} : Finset (Fin 3)),
          (condorcetCycle3 i 0).val < (condorcetCycle3 i s).val)).card < 3 at h0
      omega
    · have h1 := hCWS.2 1 (by decide)
      dsimp only at h1
      have hcard :
          (Finset.univ.filter (fun i : Fin 3 =>
            ∀ s ∈ ({(2 : Fin 3)} : Finset (Fin 3)),
              (condorcetCycle3 i 1).val < (condorcetCycle3 i s).val)).card = 2 := by
        decide
      change 2 * (Finset.univ.filter (fun i : Fin 3 =>
        ∀ s ∈ ({(2 : Fin 3)} : Finset (Fin 3)),
          (condorcetCycle3 i 1).val < (condorcetCycle3 i s).val)).card < 3 at h1
      omega
  · decide
  · refine ⟨⟨0, by decide⟩, ?_⟩
    intro c hc
    fin_cases c
    · exact absurd (by decide) hc
    · exact absurd (by decide) hc
    · decide
