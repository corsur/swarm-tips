/-
Copyright 2026 Swarm Tips contributors
SPDX-License-Identifier: Apache-2.0
-/

import Mathlib.Data.Fin.Basic
import Mathlib.Data.Real.Basic
import Mathlib.Analysis.Real.Sqrt
import Mathlib.Data.Complex.Basic
import Mathlib.Analysis.Complex.Norm
import Mathlib.Data.Set.Finite.Basic
import Mathlib.Algebra.BigOperators.Group.Finset.Basic
import Mathlib.Algebra.MvPolynomial.Basic
import Mathlib.Algebra.MvPolynomial.CommRing

/-- Squared Euclidean distance `‖p - q‖²` in `ℝ^2`
    (verbatim match to `bidir-phys-smale-6th-planar-6body.lean`). -/
def distSq2 (p q : Fin 2 → ℝ) : ℝ :=
  (p 0 - q 0) ^ 2 + (p 1 - q 1) ^ 2

/-- Normalized planar central configuration of `6` point masses in `ℝ^2`
    (verbatim match to `bidir-phys-smale-6th-planar-6body.lean`). -/
def IsNormalizedPlanarCC6 (m : Fin 6 → ℝ) (x : Fin 6 → Fin 2 → ℝ) : Prop :=
  (∀ i j : Fin 6, i ≠ j → distSq2 (x i) (x j) ≠ 0) ∧
  (∀ c : Fin 2, Finset.sum Finset.univ (fun i : Fin 6 => m i * x i c) = 0) ∧
  (Finset.sum Finset.univ (fun i : Fin 6 => m i * (x i 0 ^ 2 + x i 1 ^ 2)) = 1) ∧
  (x 1 1 - x 0 1 = 0 ∧ 0 < x 1 0 - x 0 0) ∧
  (∃ lam : ℝ, 0 < lam ∧
    ∀ (i : Fin 6) (c : Fin 2),
      -lam * x i c =
        Finset.sum (Finset.univ.erase i)
          (fun j : Fin 6 => m j * (x j c - x i c) / (Real.sqrt (distSq2 (x i) (x j)) ^ 3)))

/-- Live Mainnet parent statement (`bidir-phys-smale-6th-planar-6body.lean`). -/
def Smale6Parent : Prop :=
  ∀ (m : Fin 6 → ℝ), (∀ i : Fin 6, 0 < m i) →
    Set.Finite {x : Fin 6 → Fin 2 → ℝ | IsNormalizedPlanarCC6 m x}

/-- Coordinate index in `Fin 84` for complex position `q_{i, c}` (`0..11`). -/
def akPosIdx (i : Fin 6) (c : Fin 2) : Fin 84 :=
  ⟨2 * i.val + c.val, by omega⟩

/-- Coordinate index in `Fin 84` for complex pairwise distance `r_{i, j}` (`12..47`). -/
def akDistIdx (i j : Fin 6) : Fin 84 :=
  ⟨12 + 6 * i.val + j.val, by omega⟩

/-- Coordinate index in `Fin 84` for complex reciprocal distance `s_{i, j}` (`48..83`). -/
def akInvIdx (i j : Fin 6) : Fin 84 :=
  ⟨48 + 6 * i.val + j.val, by omega⟩

/-- Defining polynomial system of the complexified Albouy–Kaloshin `λ = 1` 6-body central
    configuration affine variety in `ℂ^{84}` (`12` positions + `36` distances + `36` reciprocals). -/
noncomputable def akPolys6 (m : Fin 6 → ℝ) : Set (MvPolynomial (Fin 84) ℂ) :=
  let X := MvPolynomial.X (R := ℂ)
  let q := fun (i : Fin 6) (c : Fin 2) => X (akPosIdx i c)
  let r := fun (i j : Fin 6) => X (akDistIdx i j)
  let s := fun (i j : Fin 6) => X (akInvIdx i j)
  -- Center-of-mass polynomials (c = 0, 1)
  {f | ∃ c : Fin 2,
    f = Finset.sum Finset.univ (fun i : Fin 6 => MvPolynomial.C (m i : ℂ) * q i c)} ∪
  -- Rotation-fixing polynomial: q_{1,1} - q_{0,1} = 0
  {q 1 1 - q 0 1} ∪
  -- Distance-squared polynomials: r_{ij}² - ((q_{i0}-q_{j0})² + (q_{i1}-q_{j1})²) = 0 (i ≠ j), r_{ii} = 0
  {f | ∃ i j : Fin 6,
    f = if i = j then r i j
        else r i j ^ 2 - ((q i 0 - q j 0) ^ 2 + (q i 1 - q j 1) ^ 2)} ∪
  -- Reciprocal-distance polynomials: r_{ij} * s_{ij} - 1 = 0 (i ≠ j), s_{ii} = 0
  {f | ∃ i j : Fin 6,
    f = if i = j then s i j else r i j * s i j - 1} ∪
  -- Complexified λ = 1 Albouy–Kaloshin force-balance polynomials
  {f | ∃ (i : Fin 6) (c : Fin 2),
    f = q i c + Finset.sum (Finset.univ.erase i)
      (fun j : Fin 6 => MvPolynomial.C (m j : ℂ) * (q j c - q i c) * s i j ^ 3)}

/-- Membership in the complexified Albouy–Kaloshin `λ = 1` 6-body affine variety in `ℂ^{84}`. -/
def IsComplexAKCC6 (m : Fin 6 → ℝ) (z : Fin 84 → ℂ) : Prop :=
  ∀ f ∈ akPolys6 m, MvPolynomial.eval z f = 0

/-- Absence of complex singular sequences (unbounded sequences) on the Albouy–Kaloshin `λ = 1`
    6-body complex affine variety `V_AK(m) ⊆ ℂ^{84}`. -/
def NoComplexSingularSeqAK6 (m : Fin 6 → ℝ) : Prop :=
  ¬ ∃ (seq : ℕ → Fin 84 → ℂ),
    (∀ n : ℕ, IsComplexAKCC6 m (seq n)) ∧
    (∀ R : ℝ, ∃ (n : ℕ) (k : Fin 84), R < ‖seq n k‖)

/-- Complex algebraic geometry foundation: every bounded affine algebraic variety in `ℂ^d`
    is finite. -/
def BoundedComplexAffineVarietyIsFinite : Prop :=
  ∀ (d : ℕ) (S : Set (MvPolynomial (Fin d) ℂ)),
    (∃ R : ℝ, ∀ z : Fin d → ℂ, (∀ f ∈ S, MvPolynomial.eval z f = 0) → ∀ k : Fin d, ‖z k‖ ≤ R) →
      Set.Finite {z : Fin d → ℂ | ∀ f ∈ S, MvPolynomial.eval z f = 0}

-- Sanity checks on coordinate-layout disjointness in `Fin 84`:
#guard (akPosIdx ⟨5, by decide⟩ ⟨1, by decide⟩).val = 11
#guard (akDistIdx ⟨0, by decide⟩ ⟨0, by decide⟩).val = 12
#guard (akDistIdx ⟨5, by decide⟩ ⟨5, by decide⟩).val = 47
#guard (akInvIdx ⟨0, by decide⟩ ⟨0, by decide⟩).val = 48
#guard (akInvIdx ⟨5, by decide⟩ ⟨5, by decide⟩).val = 83
