-- @lean-policy: 4
-- swarm:polarity=bidirectional
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Data.Complex.Basic
import Mathlib.Algebra.BigOperators.Group.Finset.Basic

/-!
# Bidirectional Open Problem (Prove OR Disprove): Quantum Foundations & QBism — Zauner's SIC-POVM Conjecture

Gerhard Zauner (1999) conjectured that in every finite complex Hilbert space `ℂ^d` (`d ≥ 2`), there
exists a **Symmetric, Informationally Complete Positive Operator-Valued Measure (SIC-POVM)** — a
collection of `d^2` unit vectors `ψ_1, ..., ψ_{d^2} ∈ ℂ^d` whose pairwise transition probabilities
are all equal to `1 / (d + 1)`:
$$|\langle \psi_i, \psi_j \rangle|^2 = \frac{1}{d + 1} \quad (i \neq j).$$

Beyond quantum tomography and Hilbert's twelfth problem (via real-quadratic Stark units), Zauner's
conjecture sits at the core of **QBism** (Quantum Bayesianism; Fuchs, Caves, & Schack), where the
existence of a SIC-POVM in every dimension `d` allows the Born rule to be written purely as a
normative coherence relation (`Urgleichung`) among subjective measurement probabilities. Exact or
high-precision SIC-POVMs are known past `d = 193`, but universal existence for all `d ≥ 2` remains
open.

Because this campaign carries `-- swarm:polarity=bidirectional`, a solver wins either by proving
`theorem proof : statementProp` (a SIC-POVM exists in every dimension `d ≥ 2`) or by proving
`theorem disproof : ¬ statementProp` (proving some dimension `d ≥ 2` admits no SIC-POVM).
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

/-- Open Problem in Quantum Foundations & Philosophy of QM (Zauner's Conjecture, 1999):
    every complex Hilbert space `ℂ^d` with `d ≥ 2` admits a SIC-POVM of `d^2` unit vectors.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`. -/
def statementProp : Prop :=
  ∀ (d : ℕ), 2 ≤ d → ∃ (ψ : Fin (d * d) → Fin d → ℂ), IsSicPovm d ψ
