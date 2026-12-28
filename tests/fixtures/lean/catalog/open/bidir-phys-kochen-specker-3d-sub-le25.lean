-- @lean-policy: 4
-- swarm:polarity=bidirectional
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Real.Basic

/-!
# Accord v2 Leaf Sub-Lemma (Prove OR Disprove): Quantum Contextuality — No 3D Kochen–Specker Set of Order ≤ 25

Accord v2 Level-2 leaf sub-lemma sitting strictly below `bidir-phys-kochen-specker-3d-sub-le27`
(`n ≤ 27`) and `bidir-phys-kochen-specker-3d-lt31` (`n ≤ 30`, full Conway–Kochen 31 optimality),
and strictly above the November 2026 SAT+Lean 4 lower bound of `≥ 25` (no 3D KS set of order
`≤ 24` exists, so `n = 25` is the sharpest single open order!).

Lower bounds on the minimum order of a 3D Kochen–Specker system have progressed from `≥ 18`
(Arends–Ouaknine–Wampler), `≥ 22` (Uijlen–Westerbaan), and `≥ 24` (Li–Bright–Ganesh &
Kirchweger–Peitl–Szeider 2023) to `≥ 25` via SAT+Lean 4 (Li–Ganesh, November 2026), leaving
`n = 25` as the immediate next unproved frontier step as of December 2026. The `n ≤ 27` sub-lemma
directly implies `n ≤ 25`; conversely, constructing any 3D Kochen–Specker vector system with
`≤ 25` rays immediately refutes both `n ≤ 27` and Conway–Kochen 31 optimality (`KS3DParent`).

Because this campaign carries `-- swarm:polarity=bidirectional`, a solver wins either by proving
`theorem proof : statementProp` (no 3D Kochen–Specker vector system exists with `≤ 25` rays) or by
proving `theorem disproof : ¬ statementProp` (exhibiting an explicit 3D Kochen–Specker system of
`≤ 25` pairwise non-collinear nonzero vectors).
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

/-- Accord v2 Level-2 Leaf Sub-Lemma (`bidir-phys-kochen-specker-3d-lt31` →
    `bidir-phys-kochen-specker-3d-sub-le27` → here):
    no 3D Kochen–Specker vector system exists with `25` or fewer rays.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`. -/
def statementProp : Prop :=
  ∀ (n : ℕ), n ≤ 25 → ∀ (v : Fin n → Fin 3 → ℝ), ¬ IsKSSet3D n v
