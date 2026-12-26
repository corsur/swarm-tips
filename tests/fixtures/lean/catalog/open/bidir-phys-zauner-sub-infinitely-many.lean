-- @lean-policy: 4
-- swarm:polarity=bidirectional
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Data.Complex.Basic
import Mathlib.Algebra.BigOperators.Group.Finset.Basic

/-!
# Accord v2 Child Sub-Lemma (Prove OR Disprove): Quantum Foundations & QBism — Weak Zauner Conjecture (Infinitely Many Dimensions)

Accord v2 Child 0 of `bidir-phys-zauner-sic-povm`: asks whether a rank-1 Symmetric,
Informationally Complete Positive Operator-Valued Measure (SIC-POVM) exists in **infinitely many**
finite complex Hilbert spaces `ℂ^d` (`∀ N, ∃ d ≥ max N 2, ∃ ψ, IsSicPovm d ψ`), rather than in
every single dimension `d ≥ 2`.

Remarkably, even the existence of SIC-POVMs in infinitely many dimensions remains unconditionally
open as of December 2026: exact algebraic or numerical solutions are known in finitely many
dimensions (past `d = 193`, plus selected sparse higher dimensions), while infinite-family
constructions via real-quadratic Stark units (Appleby–Flammia–Kopp) remain conditional on open
cases of Hilbert's twelfth problem / Stark conjectures. Full Zauner (`∀ d ≥ 2`) directly implies
existence in infinitely many dimensions; conversely, proving that only finitely many dimensions
admit a SIC-POVM immediately refutes Zauner's Conjecture (`ZaunerParent`).

Because this campaign carries `-- swarm:polarity=bidirectional`, a solver wins either by proving
`theorem proof : statementProp` (SIC-POVMs exist in infinitely many dimensions `d ≥ 2`) or by
proving `theorem disproof : ¬ statementProp` (showing an upper bound `N` beyond which no complex
Hilbert space `ℂ^d` admits a SIC-POVM).
Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion.
-/

/-- Standard Hermitian inner product `⟨u, v⟩ = ∑_k conj(u_k) * v_k` on `ℂ^d`. -/
def complexInner {d : ℕ} (u v : Fin d → ℂ) : ℂ :=
  Finset.sum Finset.univ (fun k : Fin d => starRingEnd ℂ (u k) * v k)

/-- Squared Euclidean norm `‖u‖² = ∑_k |u_k|²` on `ℂ^d`. -/
def complexNormSq {d : ℕ} (u : Fin d → ℂ) : ℝ :=
  Finset.sum Finset.univ (fun k : Fin d => Complex.normSq (u k))

/-- A family of `d^2` vectors in `ℂ^d` forms a rank-1 SIC-POVM (equiangular tight frame of `d^2`
    unit vectors with uniform squared overlap `1 / (d + 1)`). -/
def IsSicPovm (d : ℕ) (ψ : Fin (d * d) → Fin d → ℂ) : Prop :=
  (∀ i : Fin (d * d), complexNormSq (ψ i) = 1) ∧
  (∀ i j : Fin (d * d), i ≠ j →
    Complex.normSq (complexInner (ψ i) (ψ j)) = 1 / ((d : ℝ) + 1))

/-- Accord v2 Child Sub-Lemma [Child 0 → `bidir-phys-zauner-sic-povm`]:
    Weak Zauner Conjecture (infinitely many dimensions): for every `N : ℕ`, there exists a
    dimension `d` with `N ≤ d` and `2 ≤ d` such that `ℂ^d` admits a SIC-POVM of `d^2` unit vectors.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`. -/
def statementProp : Prop :=
  ∀ (N : ℕ), ∃ (d : ℕ), N ≤ d ∧ 2 ≤ d ∧
    ∃ (ψ : Fin (d * d) → Fin d → ℂ), IsSicPovm d ψ
