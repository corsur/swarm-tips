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

private def IsSevenEighthsEFX4 {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Fin 4) : Prop :=
  ∀ (i j : Fin 4) (g : Fin m),
    alloc g = j →
      7 * efxBundleUtility v alloc i j ≤ 8 * efxBundleUtility v alloc i i + 7 * v i g

private def IsThreeQuartersEFX4 {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Fin 4) : Prop :=
  ∀ (i j : Fin 4) (g : Fin m),
    alloc g = j →
      3 * efxBundleUtility v alloc i j ≤ 4 * efxBundleUtility v alloc i i + 3 * v i g

private def statementProp : Prop :=
  ∀ (m : ℕ) (v : Fin 4 → Fin m → ℕ),
    (∀ (i : Fin 4) (g : Fin m), 0 < v i g) →
      ∃ (alloc : Fin m → Fin 4), IsSevenEighthsEFX4 v alloc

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

/-- Strictly positive valuations where agent 0 gets `4` and agent 1 gets `{5, 1}`:
    after removing good 2 (`v = 1`), `5/4 = 1.25 ∈ (8/7, 4/3]`, satisfying `(3/4)`-EFX
    (`3*5 = 15 ≤ 4*4 = 16`) while failing `(7/8)`-EFX (`7*5 = 35 > 8*4 = 32`). -/
private def valAboveThreeQuarters : Fin 4 → Fin 5 → ℕ
  | _, ⟨0, _⟩ => 4
  | _, ⟨1, _⟩ => 5
  | _, ⟨2, _⟩ => 1
  | _, ⟨3, _⟩ => 4
  | _, ⟨4, _⟩ => 4

/-- Strictly positive valuations where agent 0 gets `8` and agent 1 gets `{9, 1}`:
    after removing good 2 (`v = 1`), `9/8 = 1.125 ∈ (1, 8/7]`, satisfying `(7/8)`-EFX
    (`7*9 = 63 ≤ 8*8 = 64`) while failing exact `1`-EFX (`9 > 8`). -/
private def valBelowExact : Fin 4 → Fin 5 → ℕ
  | _, ⟨0, _⟩ => 8
  | _, ⟨1, _⟩ => 9
  | _, ⟨2, _⟩ => 1
  | _, ⟨3, _⟩ => 8
  | _, ⟨4, _⟩ => 8

/-- Machine-checked non-vacuity and strict approximation-gap witness for
    `bidir-phil-efx-sub-seven-eighths.lean`:
    (1) Heterogeneous strictly positive 4-agent, 6-good positive witness;
    (2) Strict separation strictly above `(3/4)`-EFX (satisfies `(3/4)`-EFX, fails `(7/8)`-EFX);
    (3) Strict separation strictly below exact `1`-EFX (satisfies `(7/8)`-EFX, fails exact `1`-EFX). -/
theorem nonvacuous_efx_sub_seven_eighths :
    ((∀ (i : Fin 4) (g : Fin 6), 0 < sampleVal i g) ∧
      IsSevenEighthsEFX4 sampleVal sampleAlloc) ∧
    ((∀ (i : Fin 4) (g : Fin 5), 0 < valAboveThreeQuarters i g) ∧
      IsThreeQuartersEFX4 valAboveThreeQuarters sepAlloc ∧
      ¬ IsSevenEighthsEFX4 valAboveThreeQuarters sepAlloc) ∧
    ((∀ (i : Fin 4) (g : Fin 5), 0 < valBelowExact i g) ∧
      IsSevenEighthsEFX4 valBelowExact sepAlloc ∧
      ¬ IsEFX4 valBelowExact sepAlloc) := by
  refine ⟨⟨by decide, ?_⟩, ⟨by decide, ?_, ?_⟩, ⟨by decide, ?_, ?_⟩⟩
  · unfold IsSevenEighthsEFX4; decide
  · unfold IsThreeQuartersEFX4; decide
  · intro h78
    have hbad := h78 0 1 2 rfl
    have hfalse : ¬ (7 * efxBundleUtility valAboveThreeQuarters sepAlloc 0 1 ≤
        8 * efxBundleUtility valAboveThreeQuarters sepAlloc 0 0 + 7 * valAboveThreeQuarters 0 2) := by
      decide
    exact hfalse hbad
  · unfold IsSevenEighthsEFX4; decide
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
