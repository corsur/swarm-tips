-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Algebra.BigOperators.Group.Finset.Basic

private def efxBundleUtility {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Fin 4) (i j : Fin 4) : ℕ :=
  Finset.sum (Finset.univ.filter (fun g : Fin m => alloc g = j)) (fun g => v i g)

private def IsEFX4 {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Fin 4) : Prop :=
  ∀ (i j : Fin 4) (g : Fin m),
    alloc g = j →
      efxBundleUtility v alloc i j ≤ efxBundleUtility v alloc i i + v i g

private def IsTwoThirdsEFX4 {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Fin 4) : Prop :=
  ∀ (i j : Fin 4) (g : Fin m),
    alloc g = j →
      2 * efxBundleUtility v alloc i j ≤ 3 * efxBundleUtility v alloc i i + 2 * v i g

private def IsThreeQuartersEFX4 {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Fin 4) : Prop :=
  ∀ (i j : Fin 4) (g : Fin m),
    alloc g = j →
      3 * efxBundleUtility v alloc i j ≤ 4 * efxBundleUtility v alloc i i + 3 * v i g

private def statementProp : Prop :=
  ∀ (m : ℕ) (v : Fin 4 → Fin m → ℕ),
    (∀ (i : Fin 4) (g : Fin m), 0 < v i g) →
      ∃ (alloc : Fin m → Fin 4), IsThreeQuartersEFX4 v alloc

private def sampleVal : Fin 4 → Fin 6 → ℕ :=
  fun i g => 1 + (i.val + 1) * (g.val + 1)

private def sampleAlloc : Fin 6 → Fin 4
  | ⟨0, _⟩ => 2
  | ⟨1, _⟩ => 3
  | ⟨2, _⟩ => 3
  | ⟨3, _⟩ => 2
  | ⟨4, _⟩ => 1
  | ⟨5, _⟩ => 0

private def sepAlloc : Fin 5 → Fin 4
  | ⟨0, _⟩ => 0
  | ⟨1, _⟩ => 1
  | ⟨2, _⟩ => 1
  | ⟨3, _⟩ => 2
  | ⟨4, _⟩ => 3

/-- Strictly positive valuations where agent 0 gets `5` and agent 1 gets `{7, 1}`:
    after removing good 2 (`v = 1`), `7/5 = 1.4 ∈ (4/3, 3/2]`, satisfying `2/3`-EFX
    (`2*7 = 14 ≤ 3*5 = 15`) while failing `(3/4)`-EFX (`3*7 = 21 > 4*5 = 20`). -/
private def valAboveTwoThirds : Fin 4 → Fin 5 → ℕ
  | _, ⟨0, _⟩ => 5
  | _, ⟨1, _⟩ => 7
  | _, ⟨2, _⟩ => 1
  | _, ⟨3, _⟩ => 5
  | _, ⟨4, _⟩ => 5

/-- Strictly positive valuations where agent 0 gets `4` and agent 1 gets `{5, 1}`:
    after removing good 2 (`v = 1`), `5/4 = 1.25 ∈ (1, 4/3]`, satisfying `(3/4)`-EFX
    (`3*5 = 15 ≤ 4*4 = 16`) while failing exact `1`-EFX (`5 > 4`). -/
private def valBelowExact : Fin 4 → Fin 5 → ℕ
  | _, ⟨0, _⟩ => 4
  | _, ⟨1, _⟩ => 5
  | _, ⟨2, _⟩ => 1
  | _, ⟨3, _⟩ => 4
  | _, ⟨4, _⟩ => 4

/-- Machine-checked non-vacuity and strict approximation-gap witness for
    `bidir-phil-efx-sub-three-quarters.lean`:
    (1) Heterogeneous strictly positive 4-agent, 6-good positive witness;
    (2) Strict separation strictly above `2/3`-EFX (satisfies `2/3`-EFX, fails `(3/4)`-EFX);
    (3) Strict separation strictly below exact `1`-EFX (satisfies `(3/4)`-EFX, fails exact `1`-EFX). -/
theorem nonvacuous_efx_sub_three_quarters :
    ((∀ (i : Fin 4) (g : Fin 6), 0 < sampleVal i g) ∧
      IsThreeQuartersEFX4 sampleVal sampleAlloc) ∧
    ((∀ (i : Fin 4) (g : Fin 5), 0 < valAboveTwoThirds i g) ∧
      IsTwoThirdsEFX4 valAboveTwoThirds sepAlloc ∧
      ¬ IsThreeQuartersEFX4 valAboveTwoThirds sepAlloc) ∧
    ((∀ (i : Fin 4) (g : Fin 5), 0 < valBelowExact i g) ∧
      IsThreeQuartersEFX4 valBelowExact sepAlloc ∧
      ¬ IsEFX4 valBelowExact sepAlloc) := by
  refine ⟨⟨by decide, ?_⟩, ⟨by decide, ?_, ?_⟩, ⟨by decide, ?_, ?_⟩⟩
  · unfold IsThreeQuartersEFX4; decide
  · unfold IsTwoThirdsEFX4; decide
  · intro h34
    have hbad := h34 0 1 2 rfl
    have hfalse : ¬ (3 * efxBundleUtility valAboveTwoThirds sepAlloc 0 1 ≤
        4 * efxBundleUtility valAboveTwoThirds sepAlloc 0 0 + 3 * valAboveTwoThirds 0 2) := by
      decide
    exact hfalse hbad
  · unfold IsThreeQuartersEFX4; decide
  · intro h1
    have hbad := h1 0 1 2 rfl
    have hfalse : ¬ (efxBundleUtility valBelowExact sepAlloc 0 1 ≤
        efxBundleUtility valBelowExact sepAlloc 0 0 + valBelowExact 0 2) := by
      decide
    exact hfalse hbad

/-- Check #4 triviality probe: neither `statementProp` nor `¬ statementProp` closes by `simp`. -/
theorem check4_nontrivial : True := by
  fail_if_success (have _ : statementProp := by simp)
  fail_if_success (have _ : ¬ statementProp := by simp)
  trivial
