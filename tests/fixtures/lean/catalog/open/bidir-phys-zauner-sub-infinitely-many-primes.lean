-- @lean-policy: 4
-- swarm:polarity=bidirectional
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Data.Complex.Basic
import Mathlib.Data.Nat.Prime.Basic
import Mathlib.Algebra.BigOperators.Group.Finset.Basic

/-!
# Accord v2 Intermediate Sub-Lemma (Prove OR Disprove): Quantum Foundations & QBism — Zauner's Conjecture for Infinitely Many Prime Dimensions

Accord v2 Level-1 sub-lemma sitting strictly between `bidir-phys-zauner-sic-povm`
(SIC-POVM in every dimension `d ≥ 2`) and `bidir-phys-zauner-sub-infinitely-many`
(SIC-POVM in infinitely many dimensions `d ≥ 2`): asks whether a rank-1 Symmetric,
Informationally Complete Positive Operator-Valued Measure (SIC-POVM) exists in **infinitely many
prime dimensions** `p` (`∀ N, ∃ p ≥ N, Nat.Prime p ∧ ∃ ψ, IsSicPovm p ψ`).

Prime dimensions occupy a distinguished role in Zauner's conjecture and Weyl–Heisenberg fiducial
constructions (where `p`-dimensional Galois extensions and Stark-unit constructions have minimal
ramification structure, e.g. `p = d^2 - 3` real-quadratic families). Yet even existence in
infinitely many prime dimensions remains unconditionally open as of December 2026. Full Zauner
(`∀ d ≥ 2`) directly implies this prime-dimension sub-lemma via Euclid's theorem on infinitely
many primes (`Nat.exists_infinite_primes`), and this sub-lemma directly implies weak Zauner
(infinitely many `d ≥ 2`) since every prime satisfies `2 ≤ p`. Conversely, proving that only
finitely many prime dimensions admit a SIC-POVM immediately refutes Zauner's Conjecture.

Because this campaign carries `-- swarm:polarity=bidirectional`, a solver wins either by proving
`theorem proof : statementProp` (SIC-POVMs exist in infinitely many prime dimensions `p`) or by
proving `theorem disproof : ¬ statementProp` (showing an upper bound `N` beyond which no prime
dimension `p ≥ N` admits a SIC-POVM).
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

/-- Accord v2 Level-1 Sub-Lemma (`bidir-phys-zauner-sic-povm` → here →
    `bidir-phys-zauner-sub-infinitely-many`):
    Zauner's Conjecture for infinitely many prime dimensions: for every `N : ℕ`, there exists a
    prime `p ≥ N` such that `ℂ^p` admits a SIC-POVM of `p^2` unit vectors.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`. -/
def statementProp : Prop :=
  ∀ (N : ℕ), ∃ (p : ℕ), N ≤ p ∧ Nat.Prime p ∧
    ∃ (ψ : Fin (p * p) → Fin p → ℂ), IsSicPovm p ψ
