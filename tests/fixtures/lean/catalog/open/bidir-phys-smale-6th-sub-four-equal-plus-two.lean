-- @lean-policy: 4
-- swarm:polarity=bidirectional
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Real.Basic
import Mathlib.Analysis.Real.Sqrt
import Mathlib.Data.Set.Finite.Basic
import Mathlib.Algebra.BigOperators.Group.Finset.Basic

/-!
# Accord v2 Intermediate Sub-Lemma (Prove OR Disprove): Smale's 6th Problem on the `(1, 1, 1, 1, μ₁, μ₂)` Mass Family

Accord v2 Level-1 sub-lemma sitting strictly between `bidir-phys-smale-6th-planar-6body`
(all positive 6-body masses) and `bidir-phys-smale-6th-sub-five-equal-plus-one`
(`(1, 1, 1, 1, 1, μ)`, recovered at `μ₁ = 1, μ₂ = μ`): restricts the universal 6-body positive-mass
planar central-configuration finiteness conjecture (Smale's 6th Problem, `N = 6`) to the
2-parameter family of four equal unit masses and two varying positive masses `μ₁, μ₂ > 0`.

Even on this symmetric 2-parameter slice `m = (1, 1, 1, 1, μ₁, μ₂)`, unconditional finiteness of
normalized planar 6-body central configurations for every `μ₁, μ₂ > 0` remains open as of
December 2026 (generic finiteness for `N = 6` holds only outside an exceptional algebraic
hypersurface of masses, which a priori can intersect symmetric 2-parameter slices).
A positive proof of the parent conjecture implies this intermediate sub-lemma directly, which in
turn implies the `(1, 1, 1, 1, 1, μ)` leaf; conversely, any refutation exhibiting `μ₁, μ₂ > 0`
with infinitely many normalized planar central configurations immediately refutes `Smale6Parent`.

Because this campaign carries `-- swarm:polarity=bidirectional`, a solver wins either by proving
`theorem proof : statementProp` (finitely many normalized planar central configurations for every
`μ₁, μ₂ > 0` in the `(1, 1, 1, 1, μ₁, μ₂)` family) or by proving `theorem disproof : ¬ statementProp`
(exhibiting `μ₁, μ₂ > 0` with infinitely many normalized planar central configurations).
Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion.
-/

/-- Squared Euclidean distance `‖p - q‖²` in `ℝ^2`. -/
def distSq2 (p q : Fin 2 → ℝ) : ℝ :=
  (p 0 - q 0) ^ 2 + (p 1 - q 1) ^ 2

/-- Normalized planar central configuration of `6` point masses `m : Fin 6 → ℝ` in `ℝ^2`:
    - Collision-free (`distSq2 (x i) (x j) ≠ 0` for `i ≠ j`);
    - Center of mass fixed at the origin (removes translation symmetry);
    - Unit moment of inertia `∑ m_i ‖x_i‖² = 1` (removes positive scaling symmetry);
    - `x 1 - x 0` aligned along the positive x-axis (removes `SO(2)` rotation symmetry without
      excluding configurations that place a body at the origin);
    - Satisfies the Newtonian central configuration equation for some `lam > 0`. -/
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

/-- Six-body mass vector with four equal unit masses (`i = 0, 1, 2, 3`) and two varying
    positive masses `μ₁` (`i = 4`) and `μ₂` (`i = 5`). -/
def massFourPlusTwo (μ₁ μ₂ : ℝ) (i : Fin 6) : ℝ :=
  if i.val = 4 then μ₁ else if i.val = 5 then μ₂ else 1

/-- Accord v2 Level-1 Sub-Lemma (`bidir-phys-smale-6th-planar-6body` → here →
    `bidir-phys-smale-6th-sub-five-equal-plus-one`):
    Smale's 6th Problem restricted to the `(1, 1, 1, 1, μ₁, μ₂)` mass family (`μ₁, μ₂ > 0`):
    for every pair of strictly positive masses `μ₁, μ₂`, the set of normalized planar 6-body
    central configurations for `massFourPlusTwo μ₁ μ₂` is finite.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`. -/
def statementProp : Prop :=
  ∀ (μ₁ μ₂ : ℝ), 0 < μ₁ → 0 < μ₂ →
    Set.Finite {x : Fin 6 → Fin 2 → ℝ | IsNormalizedPlanarCC6 (massFourPlusTwo μ₁ μ₂) x}
