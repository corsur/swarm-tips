-- @lean-policy: 4
-- swarm:polarity=bidirectional
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Real.Basic

/-!
# Bidirectional Open Problem (Prove OR Disprove): Quantum Contextuality — Minimum 3D Kochen–Specker Set (≤ 30 Vectors)

The **Kochen–Specker Theorem** (1967) is the sharpest mathematical refutation of non-contextual
hidden-variable realism in quantum mechanics (and underpins Conway and Kochen's *Free Will Theorem*):
no classical `{0, 1}` valuation can assign predetermined outcomes to spin-1 projection axes in `ℝ^3`
such that every orthogonal pair has at most one `0` and every mutually orthogonal triad has at least
one `0` (a **010-coloring** of the orthogonality graph).

Conway and Kochen constructed a 31-vector Kochen–Specker system in `ℝ^3` (`71` orthogonal pairs,
`17` orthogonal triads), which remains the smallest known 3D system. On the lower-bound side,
Arends–Ouaknine–Wampler (`≥ 18`), Uijlen–Westerbaan (`≥ 22`), Li–Bright–Ganesh &
Kirchweger–Peitl–Szeider (`≥ 24`, 2023), and recent SAT+Lean 4 work (`≥ 25`) have narrowed the
minimum order to `[24..31]`, and Trandafir & Cabello (2025) conjectured that 31 is optimal. Whether
any 3D Kochen–Specker vector system of order `n ≤ 30` exists remains open.

Because this campaign carries `-- swarm:polarity=bidirectional`, a solver wins either by proving
`theorem proof : statementProp` (no 3D Kochen–Specker vector system exists with `≤ 30` rays,
confirming Conway–Kochen 31 is minimal) or by proving `theorem disproof : ¬ statementProp`
(exhibiting an explicit 3D Kochen–Specker set of `≤ 30` pairwise non-collinear nonzero vectors).
Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion.
-/

/-- Standard Euclidean dot product in `ℝ^3`. -/
def dot3 (u v : Fin 3 → ℝ) : ℝ :=
  u 0 * v 0 + u 1 * v 1 + u 2 * v 2

/-- Squared norm of the Euclidean cross product `‖u × v‖²` in `ℝ^3`; nonzero iff `u` and `v` are
    linearly independent (both nonzero and non-collinear rays). -/
def cross3Sq (u v : Fin 3 → ℝ) : ℝ :=
  (u 1 * v 2 - u 2 * v 1) ^ 2 +
  (u 2 * v 0 - u 0 * v 2) ^ 2 +
  (u 0 * v 1 - u 1 * v 0) ^ 2

/-- A `010`-coloring (spin-1 non-contextual truth assignment, `false = 0`, `true = 1`) of the
    orthogonality graph of `v : Fin n → Fin 3 → ℝ`:
    (1) no two orthogonal rays are both colored `false` (`0`), and
    (2) no mutually orthogonal triple of rays is colored `(true, true, true)` (`1, 1, 1`). -/
def Is010Coloring {n : ℕ} (v : Fin n → Fin 3 → ℝ) (c : Fin n → Bool) : Prop :=
  (∀ i j : Fin n, i ≠ j → dot3 (v i) (v j) = 0 → (c i = true ∨ c j = true)) ∧
  (∀ i j k : Fin n, i ≠ j → i ≠ k → j ≠ k →
    dot3 (v i) (v j) = 0 → dot3 (v i) (v k) = 0 → dot3 (v j) (v k) = 0 →
      (c i = false ∨ c j = false ∨ c k = false))

/-- A 3D Kochen–Specker vector system of order `n`: `n` nonzero, pairwise non-collinear vectors in
    `ℝ^3` whose orthogonality graph admits no `010`-coloring. -/
def IsKSSet3D (n : ℕ) (v : Fin n → Fin 3 → ℝ) : Prop :=
  (∀ i : Fin n, dot3 (v i) (v i) ≠ 0) ∧
  (∀ i j : Fin n, i ≠ j → cross3Sq (v i) (v j) ≠ 0) ∧
  ¬ ∃ (c : Fin n → Bool), Is010Coloring v c

/-- Open Problem in Quantum Foundations & Philosophy of Physics (Minimum 3D Kochen–Specker Problem):
    no 3D Kochen–Specker vector system exists with `30` or fewer rays (Conway–Kochen 31 is minimal).
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`. -/
def statementProp : Prop :=
  ∀ (n : ℕ), n ≤ 30 → ∀ (v : Fin n → Fin 3 → ℝ), ¬ IsKSSet3D n v
