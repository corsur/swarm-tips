-- @lean-policy: 4
-- swarm:polarity=bidirectional
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Real.Basic
import Mathlib.Analysis.Real.Sqrt
import Mathlib.Data.Set.Finite.Basic
import Mathlib.Algebra.BigOperators.Group.Finset.Basic

/-!
# Bidirectional Open Problem (Prove OR Disprove): Classical Mechanics — Smale's 6th Problem for 6 Bodies (All Positive Masses)

In Newtonian celestial mechanics, a **planar central configuration** is an arrangement of `N` point
masses `m_1, ..., m_N > 0` at distinct positions `x_1, ..., x_N ∈ ℝ^2` where the net gravitational
acceleration on every body points radially toward the center of mass in direct proportion to its
displacement:
$$-\lambda (x_i - c) = \sum_{j \neq i} m_j \frac{x_j - x_i}{\|x_j - x_i\|^3} \quad (\lambda > 0).$$
Central configurations generate every homographic / rigid-rotation relative equilibrium solution
and govern total-collision asymptotics.

Chazy (1918), Wintner (1941), and Stephen Smale (1998, *Mathematical Problems for the Next Century*,
Problem 6) asked whether the number of planar central configurations (up to translation, rotation,
and scaling) is always finite for every choice of positive masses. Finiteness was proved for `N = 3`
(Euler/Lagrange), `N = 4` (Hampton–Moeckel 2006), and `N = 5` for all positive masses (completed
October 2026). For `N = 6`, finiteness has been established only for generic masses outside an
exceptional algebraic hypersurface; unconditional finiteness for **all** positive masses at `N = 6`
remains open.

Because this campaign carries `-- swarm:polarity=bidirectional`, a solver wins either by proving
`theorem proof : statementProp` (finitely many similarity classes for every 6-tuple of positive masses)
or by proving `theorem disproof : ¬ statementProp` (exhibiting 6 positive masses with infinitely
many normalized planar central configurations).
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

/-- Open Problem in Classical & Celestial Mechanics (Smale's 6th Problem, `N = 6`, All Positive Masses):
    for every choice of `6` strictly positive masses, the set of normalized planar central
    configurations is finite.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`. -/
def statementProp : Prop :=
  ∀ (m : Fin 6 → ℝ), (∀ i : Fin 6, 0 < m i) →
    Set.Finite {x : Fin 6 → Fin 2 → ℝ | IsNormalizedPlanarCC6 m x}
