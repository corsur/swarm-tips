/-
Copyright 2026 Swarm Tips contributors
SPDX-License-Identifier: Apache-2.0
-/

import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Data.Complex.Basic
import Mathlib.Analysis.SpecialFunctions.Complex.Circle
import Mathlib.Algebra.BigOperators.Group.Finset.Basic

/-- Standard Hermitian inner product `⟨u, v⟩ = ∑_k conj(u_k) * v_k` on `ℂ^d`
    (verbatim match to `bidir-phys-zauner-sic-povm.lean`). -/
def complexInner {d : ℕ} (u v : Fin d → ℂ) : ℂ :=
  Finset.sum Finset.univ (fun k : Fin d => starRingEnd ℂ (u k) * v k)

/-- Squared Euclidean norm `‖u‖² = ∑_k |u_k|²` on `ℂ^d`
    (verbatim match to `bidir-phys-zauner-sic-povm.lean`). -/
def complexNormSq {d : ℕ} (u : Fin d → ℂ) : ℝ :=
  Finset.sum Finset.univ (fun k : Fin d => Complex.normSq (u k))

/-- Rank-1 SIC-POVM predicate on `ℂ^d` (verbatim match to `bidir-phys-zauner-sic-povm.lean`). -/
def IsSicPovm (d : ℕ) (ψ : Fin (d * d) → Fin d → ℂ) : Prop :=
  (∀ i : Fin (d * d), complexNormSq (ψ i) = 1) ∧
  (∀ i j : Fin (d * d), i ≠ j →
    Complex.normSq (complexInner (ψ i) (ψ j)) = 1 / ((d : ℝ) + 1))

/-- Live Mainnet parent statement (`bidir-phys-zauner-sic-povm.lean`). -/
def ZaunerParent : Prop :=
  ∀ (d : ℕ), 2 ≤ d → ∃ (ψ : Fin (d * d) → Fin d → ℂ), IsSicPovm d ψ

/-- Primitive `d`-th root of unity `ω_d = exp(2πi / d)`. -/
noncomputable def omegaD (d : ℕ) : ℂ :=
  Complex.exp (2 * Real.pi * Complex.I / (d : ℂ))

/-- Untwisted Weyl–Heisenberg displacement operator `(D_{p,q} v)_k = ω_d^{q k} v_{(k + p) mod d}`
    on `ℂ^d`. -/
noncomputable def whDisplace (d : ℕ) (p q : Fin d) (v : Fin d → ℂ) : Fin d → ℂ :=
  fun k => (omegaD d) ^ (q.val * k.val) *
    v ⟨(k.val + p.val) % d, Nat.mod_lt _ (Nat.zero_lt_of_lt k.isLt)⟩

/-- Weyl–Heisenberg SIC fiducial vector: unit vector `v ∈ ℂ^d` whose untwisted WH overlaps
    satisfy `|⟨v, D_{p,q} v⟩|² = 1 / (d + 1)` for all `(p, q) ≠ (0, 0)`. -/
def IsWHFiducial (d : ℕ) (v : Fin d → ℂ) : Prop :=
  complexNormSq v = 1 ∧
  ∀ (p q : Fin d), (p.val ≠ 0 ∨ q.val ≠ 0) →
    Complex.normSq (complexInner v (whDisplace d p q v)) = 1 / ((d : ℝ) + 1)

/-- Modular negation on `Fin d`: `-x mod d`. -/
def finNeg {d : ℕ} (x : Fin d) : Fin d :=
  ⟨(d - x.val) % d, Nat.mod_lt _ (Nat.zero_lt_of_lt x.isLt)⟩

/-- Modular subtraction on `Fin d`: `(x - y) mod d`. -/
def finSub {d : ℕ} (x y : Fin d) : Fin d :=
  ⟨(x.val + d - y.val) % d, Nat.mod_lt _ (Nat.zero_lt_of_lt x.isLt)⟩

/-- Appleby–Flammia–Kopp (2025, `arXiv:2501.03970`) overlap-phase matrix `c : Fin d → Fin d → ℂ`
    characterizing a rank-1 Weyl–Heisenberg SIC projector `P(c) = (1/d) ∑_{p,q} c(p,q) D_{p,q}†`:
    (1) `c(0,0) = 1` (unit trace);
    (2) `|c(p,q)|² = 1 / (d + 1)` for `(p,q) ≠ (0,0)` (equiangularity);
    (3) `conj(c(p,q)) = ω_d^{pq} c(-p, -q)` (Hermiticity `P† = P`);
    (4) twisted convolution `c(r,s) = (1/d) ∑_{p,q} ω_d^{-q(r-p)} c(p,q) c(r-p, s-q)`
        (idempotency `P² = P`). -/
def IsAFKOverlapMatrix (d : ℕ) (c : Fin d → Fin d → ℂ) : Prop :=
  (∀ (h0 : 0 < d), c ⟨0, h0⟩ ⟨0, h0⟩ = 1) ∧
  (∀ (p q : Fin d), (p.val ≠ 0 ∨ q.val ≠ 0) →
    Complex.normSq (c p q) = 1 / ((d : ℝ) + 1)) ∧
  (∀ (p q : Fin d),
    starRingEnd ℂ (c p q) = (omegaD d) ^ (p.val * q.val) * c (finNeg p) (finNeg q)) ∧
  (∀ (r s : Fin d),
    c r s = ((1 : ℂ) / (d : ℂ)) *
      Finset.sum Finset.univ (fun p : Fin d =>
        Finset.sum Finset.univ (fun q : Fin d =>
          starRingEnd ℂ ((omegaD d) ^ (q.val * (finSub r p).val)) *
            c p q * c (finSub r p) (finSub s q))))

/-- Universal existence of a Weyl–Heisenberg SIC fiducial vector in every dimension `d ≥ 2`. -/
def ExistsWHFiducial : Prop :=
  ∀ (d : ℕ), 2 ≤ d → ∃ (v : Fin d → ℂ), IsWHFiducial d v

/-- Universal existence of an Appleby–Flammia–Kopp overlap-phase matrix in every dimension `d ≥ 2`. -/
def ExistsAFKOverlapPhases : Prop :=
  ∀ (d : ℕ), 2 ≤ d → ∃ (c : Fin d → Fin d → ℂ), IsAFKOverlapMatrix d c

-- Sanity checks on modular arithmetic helpers:
#guard (finNeg (⟨0, by decide⟩ : Fin 3)).val = 0
#guard (finNeg (⟨1, by decide⟩ : Fin 3)).val = 2
#guard (finSub (⟨1, by decide⟩ : Fin 3) ⟨2, by decide⟩).val = 2
#guard (finSub (⟨2, by decide⟩ : Fin 3) ⟨1, by decide⟩).val = 1
