/-
Copyright 2026 Swarm Tips contributors
SPDX-License-Identifier: Apache-2.0
-/

import Mathlib.Data.Fin.Basic
import Mathlib.Data.Real.Basic
import Mathlib.Data.Finset.Card
import Mathlib.Combinatorics.SimpleGraph.Basic

/-- Standard Euclidean dot product in `ℝ^3`
    (verbatim match to `bidir-phys-kochen-specker-3d-lt31.lean`). -/
def dot3 (u v : Fin 3 → ℝ) : ℝ :=
  u 0 * v 0 + u 1 * v 1 + u 2 * v 2

/-- Squared norm of the Euclidean cross product `‖u × v‖²` in `ℝ^3`
    (verbatim match to `bidir-phys-kochen-specker-3d-lt31.lean`). -/
def cross3Sq (u v : Fin 3 → ℝ) : ℝ :=
  (u 1 * v 2 - u 2 * v 1) ^ 2 +
  (u 2 * v 0 - u 0 * v 2) ^ 2 +
  (u 0 * v 1 - u 1 * v 0) ^ 2

/-- A `010`-coloring of the orthogonality graph of `v : Fin n → Fin 3 → ℝ`
    (verbatim match to `bidir-phys-kochen-specker-3d-lt31.lean`). -/
def Is010Coloring {n : ℕ} (v : Fin n → Fin 3 → ℝ) (c : Fin n → Bool) : Prop :=
  (∀ i j : Fin n, i ≠ j → dot3 (v i) (v j) = 0 → (c i = true ∨ c j = true)) ∧
  (∀ i j k : Fin n, i ≠ j → i ≠ k → j ≠ k →
    dot3 (v i) (v j) = 0 → dot3 (v i) (v k) = 0 → dot3 (v j) (v k) = 0 →
      (c i = false ∨ c j = false ∨ c k = false))

/-- A 3D Kochen–Specker vector system of order `n`
    (verbatim match to `bidir-phys-kochen-specker-3d-lt31.lean`). -/
def IsKSSet3D (n : ℕ) (v : Fin n → Fin 3 → ℝ) : Prop :=
  (∀ i : Fin n, dot3 (v i) (v i) ≠ 0) ∧
  (∀ i j : Fin n, i ≠ j → cross3Sq (v i) (v j) ≠ 0) ∧
  ¬ ∃ (c : Fin n → Bool), Is010Coloring v c

/-- Absence of any 3D Kochen–Specker vector system of order `≤ N`.
    At `N = 30`, verbatim matches `bidir-phys-kochen-specker-3d-lt31.lean`;
    at `N = 25`, verbatim matches `bidir-phys-kochen-specker-3d-sub-le25.lean`. -/
def NoKSSet3DLe (N : ℕ) : Prop :=
  ∀ (n : ℕ), n ≤ N → ∀ (v : Fin n → Fin 3 → ℝ), ¬ IsKSSet3D n v

/-- Abstract graph `010`-coloring: no adjacent `(false, false)` edge and no `(true, true, true)`
    triangle. -/
def HasGraph010Coloring {n : ℕ} (G : SimpleGraph (Fin n)) : Prop :=
  ∃ (c : Fin n → Bool),
    (∀ i j : Fin n, G.Adj i j → (c i = true ∨ c j = true)) ∧
    (∀ i j k : Fin n, G.Adj i j → G.Adj i k → G.Adj j k →
      (c i = false ∨ c j = false ∨ c k = false))

/-- `C_4`-freeness (no 4-cycle): necessary geometric condition for any faithful 3D orthogonal
    representation of non-collinear rays. -/
def SquareFreeGraph {n : ℕ} (G : SimpleGraph (Fin n)) : Prop :=
  ∀ (a b c d : Fin n), a ≠ c → b ≠ d →
    ¬ (G.Adj a b ∧ G.Adj b c ∧ G.Adj c d ∧ G.Adj d a)

/-- Existence of a 3D non-collinear orthogonal representation of `G`: nonzero pairwise
    non-collinear vectors `v : Fin n → Fin 3 → ℝ` sending edges of `G` to orthogonal pairs. -/
def HasOrthogonalRep3D {n : ℕ} (G : SimpleGraph (Fin n)) : Prop :=
  ∃ (v : Fin n → Fin 3 → ℝ),
    (∀ i : Fin n, dot3 (v i) (v i) ≠ 0) ∧
    (∀ i j : Fin n, i ≠ j → cross3Sq (v i) (v j) ≠ 0) ∧
    (∀ i j : Fin n, G.Adj i j → dot3 (v i) (v j) = 0)

/-- Vertex degree at most `k` in `G` (stated without `[DecidableRel G.Adj]`). -/
def graphDegLe {n : ℕ} (G : SimpleGraph (Fin n)) (v : Fin n) (k : ℕ) : Prop :=
  ∀ S : Finset (Fin n), (∀ w ∈ S, G.Adj v w) → S.card ≤ k

/-- Vertex degree at least `k` in `G` (stated without `[DecidableRel G.Adj]`). -/
def graphDegGe {n : ℕ} (G : SimpleGraph (Fin n)) (v : Fin n) (k : ℕ) : Prop :=
  ∃ S : Finset (Fin n), k ≤ S.card ∧ ∀ w ∈ S, G.Adj v w

/-- A minimal 3D-embeddable Kochen–Specker graph of order `n`:
    (1) non-010-colorable,
    (2) `C_4`-free (`SquareFreeGraph`),
    (3) admits a 3D non-collinear orthogonal representation (`HasOrthogonalRep3D`),
    (4) every vertex has degree `≥ 3` (automatic from vertex-criticality!). -/
def IsMinimalEmbeddableKSGraph (n : ℕ) (G : SimpleGraph (Fin n)) : Prop :=
  ¬ HasGraph010Coloring G ∧
  SquareFreeGraph G ∧
  HasOrthogonalRep3D G ∧
  (∀ v : Fin n, graphDegGe G v 3)

/-- Sparse branch (`Δ(G) ≤ 5`) of the minimal 3D KS graph search up to order `N`:
    no minimal 3D-embeddable KS graph of order `≤ N` has maximum degree `≤ 5`. -/
def KS3D_MaxDegLe5 (N : ℕ) : Prop :=
  ∀ (n : ℕ), n ≤ N → ∀ (G : SimpleGraph (Fin n)),
    IsMinimalEmbeddableKSGraph n G → (∀ v : Fin n, graphDegLe G v 5) → False

/-- Hub branch (`Δ(G) ≥ 6`) of the minimal 3D KS graph search up to order `N`:
    no minimal 3D-embeddable KS graph of order `≤ N` has a vertex of degree `≥ 6`. -/
def KS3D_MaxDegGe6 (N : ℕ) : Prop :=
  ∀ (n : ℕ), n ≤ N → ∀ (G : SimpleGraph (Fin n)),
    IsMinimalEmbeddableKSGraph n G → (∃ v : Fin n, graphDegGe G v 6) → False

/-- Arends–Ouaknine–Wampler (2011) 18-vertex lower bound: no minimal 3D-embeddable KS graph
    exists on `≤ 17` vertices (equivalently `NoKSSet3DLe 17`). -/
def KS3D_GraphBound_18 : Prop :=
  ∀ (n : ℕ), n ≤ 17 → ∀ (G : SimpleGraph (Fin n)), ¬ IsMinimalEmbeddableKSGraph n G

-- Sanity check: standard basis orthogonal triad in `ℝ^3` has `010`-coloring `(false, true, true)`.
private def basis3 (i j : Fin 3) : ℝ :=
  if i = j then 1 else 0

example : dot3 (basis3 0) (basis3 1) = 0 := by
  simp [dot3, basis3]

example : cross3Sq (basis3 0) (basis3 1) = 1 := by
  simp [cross3Sq, basis3]
