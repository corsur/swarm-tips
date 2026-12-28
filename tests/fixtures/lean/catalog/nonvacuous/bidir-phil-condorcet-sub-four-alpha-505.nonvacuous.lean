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

private def IsAlpha505WinningSet {m n : ℕ}
    (rank : Fin n → Equiv.Perm (Fin m)) (S : Finset (Fin m)) : Prop :=
  S.Nonempty ∧
  ∀ (c : Fin m), c ∉ S →
    200 * (Finset.univ.filter (fun i : Fin n => ∀ s ∈ S, (rank i c).val < (rank i s).val)).card <
      101 * n

private def IsAlpha51WinningSet {m n : ℕ}
    (rank : Fin n → Equiv.Perm (Fin m)) (S : Finset (Fin m)) : Prop :=
  S.Nonempty ∧
  ∀ (c : Fin m), c ∉ S →
    100 * (Finset.univ.filter (fun i : Fin n => ∀ s ∈ S, (rank i c).val < (rank i s).val)).card <
      51 * n

private def statementProp : Prop :=
  ∀ (m n : ℕ), 0 < m → 0 < n →
    ∀ (rank : Fin n → Equiv.Perm (Fin m)),
      ∃ (S : Finset (Fin m)), S.card ≤ 4 ∧ IsAlpha505WinningSet rank S

private def rot3 : Equiv.Perm (Fin 3) :=
  { toFun := fun x => ⟨(x.val + 1) % 3, Nat.mod_lt _ (by decide)⟩
    invFun := fun x => ⟨(x.val + 2) % 3, Nat.mod_lt _ (by decide)⟩
    left_inv := by intro x; fin_cases x <;> decide
    right_inv := by intro x; fin_cases x <;> decide }

/-- Classic Condorcet 3-voter, 3-candidate cycle. -/
private def condorcetCycle3 : Fin 3 → Equiv.Perm (Fin 3)
  | ⟨0, _⟩ => Equiv.refl (Fin 3)
  | ⟨1, _⟩ => rot3
  | ⟨2, _⟩ => rot3.symm

private def swap2 : Equiv.Perm (Fin 2) :=
  { toFun := fun x => ⟨(x.val + 1) % 2, Nat.mod_lt _ (by decide)⟩
    invFun := fun x => ⟨(x.val + 1) % 2, Nat.mod_lt _ (by decide)⟩
    left_inv := by intro x; fin_cases x <;> decide
    right_inv := by intro x; fin_cases x <;> decide }

/-- 2-voter tie over 2 candidates (`50%` opposition): satisfies `IsAlpha505WinningSet` (`200 < 202`)
    while failing exact `IsCondorcetWinningSet` (`2 < 2` is false). -/
private def tie2 : Fin 2 → Equiv.Perm (Fin 2)
  | ⟨0, _⟩ => Equiv.refl (Fin 2)
  | ⟨1, _⟩ => swap2

/-- 51-voter 26-to-25 split (`26/51 ≈ 50.9804%` opposition against `{0}`):
    satisfies `IsAlpha51WinningSet` (`100 * 26 = 2600 < 51 * 51 = 2601`) while strictly
    failing `IsAlpha505WinningSet` (`200 * 26 = 5200 ≥ 101 * 51 = 5151`). -/
private def split51 : Fin 51 → Equiv.Perm (Fin 2) :=
  fun i => if i.val < 25 then Equiv.refl (Fin 2) else swap2

/-- Machine-checked non-vacuity and threshold-separation witness for
    `bidir-phil-condorcet-sub-four-alpha-505.lean`:
    (1) Condorcet 3-cycle: no singleton `{a}` satisfies `IsAlpha505WinningSet`, while `{0, 1}`
        is a valid size-`2 ≤ 4` winning set;
    (2) Strict separation below `50%`: 2-voter tie satisfies `IsAlpha505WinningSet` on `{0}`
        while failing exact `IsCondorcetWinningSet`;
    (3) Strict separation inside `[50.5%, 51%)`: 51-voter 26–25 split satisfies
        `IsAlpha51WinningSet` on `{0}` while failing `IsAlpha505WinningSet`. -/
theorem nonvacuous_condorcet_sub_four_alpha_505 :
    ((∀ a : Fin 3, ¬ IsAlpha505WinningSet condorcetCycle3 {a}) ∧
      (({(0 : Fin 3), 1} : Finset (Fin 3)).card ≤ 4 ∧
        IsAlpha505WinningSet condorcetCycle3 {0, 1})) ∧
    (IsAlpha505WinningSet tie2 {0} ∧ ¬ IsCondorcetWinningSet tie2 {0}) ∧
    (IsAlpha51WinningSet split51 {0} ∧ ¬ IsAlpha505WinningSet split51 {0}) := by
  refine ⟨⟨?_, by decide, ?_⟩, ⟨?_, ?_⟩, ⟨?_, ?_⟩⟩
  · intro a h505
    fin_cases a
    · have h2 := h505.2 2 (by decide)
      dsimp only at h2
      have hcard :
          (Finset.univ.filter (fun i : Fin 3 =>
            ∀ s ∈ ({(0 : Fin 3)} : Finset (Fin 3)),
              (condorcetCycle3 i 2).val < (condorcetCycle3 i s).val)).card = 2 := by
        decide
      change 200 * (Finset.univ.filter (fun i : Fin 3 =>
        ∀ s ∈ ({(0 : Fin 3)} : Finset (Fin 3)),
          (condorcetCycle3 i 2).val < (condorcetCycle3 i s).val)).card < 101 * 3 at h2
      omega
    · have h0 := h505.2 0 (by decide)
      dsimp only at h0
      have hcard :
          (Finset.univ.filter (fun i : Fin 3 =>
            ∀ s ∈ ({(1 : Fin 3)} : Finset (Fin 3)),
              (condorcetCycle3 i 0).val < (condorcetCycle3 i s).val)).card = 2 := by
        decide
      change 200 * (Finset.univ.filter (fun i : Fin 3 =>
        ∀ s ∈ ({(1 : Fin 3)} : Finset (Fin 3)),
          (condorcetCycle3 i 0).val < (condorcetCycle3 i s).val)).card < 101 * 3 at h0
      omega
    · have h1 := h505.2 1 (by decide)
      dsimp only at h1
      have hcard :
          (Finset.univ.filter (fun i : Fin 3 =>
            ∀ s ∈ ({(2 : Fin 3)} : Finset (Fin 3)),
              (condorcetCycle3 i 1).val < (condorcetCycle3 i s).val)).card = 2 := by
        decide
      change 200 * (Finset.univ.filter (fun i : Fin 3 =>
        ∀ s ∈ ({(2 : Fin 3)} : Finset (Fin 3)),
          (condorcetCycle3 i 1).val < (condorcetCycle3 i s).val)).card < 101 * 3 at h1
      omega
  · refine ⟨⟨0, by decide⟩, ?_⟩
    intro c hc
    fin_cases c
    · exact absurd (by decide) hc
    · exact absurd (by decide) hc
    · decide
  · refine ⟨⟨0, by decide⟩, ?_⟩
    intro c hc
    fin_cases c
    · exact absurd (by decide) hc
    · decide
  · intro hExact
    have h1 := hExact.2 1 (by decide)
    have hcard :
        (Finset.univ.filter (fun i : Fin 2 =>
          ∀ s ∈ ({(0 : Fin 2)} : Finset (Fin 2)),
            (tie2 i 1).val < (tie2 i s).val)).card = 1 := by
      decide
    change 2 * (Finset.univ.filter (fun i : Fin 2 =>
      ∀ s ∈ ({(0 : Fin 2)} : Finset (Fin 2)),
        (tie2 i 1).val < (tie2 i s).val)).card < 2 at h1
    omega
  · refine ⟨⟨0, by decide⟩, ?_⟩
    intro c hc
    fin_cases c
    · exact absurd (by decide) hc
    · decide
  · intro h505
    have h1 := h505.2 1 (by decide)
    have hcard :
        (Finset.univ.filter (fun i : Fin 51 =>
          ∀ s ∈ ({(0 : Fin 2)} : Finset (Fin 2)),
            (split51 i 1).val < (split51 i s).val)).card = 26 := by
      decide
    change 200 * (Finset.univ.filter (fun i : Fin 51 =>
      ∀ s ∈ ({(0 : Fin 2)} : Finset (Fin 2)),
        (split51 i 1).val < (split51 i s).val)).card < 101 * 51 at h1
    omega

/-- Check #4 triviality probe: neither `statementProp` nor `¬ statementProp` closes by `simp`. -/
theorem check4_nontrivial : True := by
  fail_if_success (have _ : statementProp := by simp)
  fail_if_success (have _ : ¬ statementProp := by simp)
  trivial
