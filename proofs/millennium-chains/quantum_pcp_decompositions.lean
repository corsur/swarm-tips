-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Finset.Basic
import Mathlib.Data.Complex.Basic
import Mathlib.Data.Matrix.Basic
import Mathlib.Analysis.Real.Sqrt
import Mathlib.Analysis.SpecialFunctions.Log.Basic
import Mathlib.Analysis.Complex.ExponentialBounds
import Mathlib.Algebra.BigOperators.Group.Finset.Basic
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.NormNum
import Mathlib.Tactic.Ring
import SwarmProofs.Chains.QuantumInfo.Defs.V1

/-!
# Master Reduction Verification: Quantum PCP Beyond-NLTS Depth Hierarchy

Zero-`sorry` Lean 4 kernel verification linking the 3-level Quantum PCP circuit-depth lower bound
hierarchy for frustration-free `q`-local bounded-degree projector Hamiltonians:
1. `QPCPSqrtDepth` (`open-qpcp-sqrt-depth-nlts.lean`):
   polynomial `Ω(√n)` low-energy circuit depth (strictly beyond ABN-2022's `2^d` light-cone barrier).
2. `QPCPSuperLogDepth` (`open-qpcp-superlog-depth-nlts.lean`):
   super-logarithmic `Ω((log n)²)` low-energy circuit depth.
3. `NLTSLogDepth` (`chain-quantum-info-4-nlts-quantum-pcp-gap.lean`):
   logarithmic `Ω(log n)` NLTS low-energy circuit depth (Anshu–Breuckmann–Nirkhe 2022).

Proves:
- `QPCPSqrtDepth → QPCPSuperLogDepth` via `(log x)² ≤ 16 √x` for all `x ≥ 1`,
- `QPCPSuperLogDepth → NLTSLogDepth` via `1 ≤ log n` for all `n ≥ 3` (re-indexing `N₀ ↦ max N₀ 3`),
- Contrapositives `¬ NLTSLogDepth → ¬ QPCPSuperLogDepth → ¬ QPCPSqrtDepth`.
-/

/-- Bit `j` (`0` or `1`) of computational-basis index `x : Fin (2^n)`. -/
def qubitBit (n : ℕ) (x : Fin (2 ^ n)) (j : Fin n) : ℕ :=
  (x.val / (2 ^ j.val)) % 2

/-- Two-qubit computational-basis index `(x_a, x_b) ∈ Fin 4` extracted from `x : Fin (2^n)`. -/
def twoQubitIdx (n : ℕ) (a b : Fin n) (x : Fin (2 ^ n)) : Fin 4 :=
  ⟨2 * qubitBit n x a + qubitBit n x b, by
    have ha : qubitBit n x a < 2 := Nat.mod_lt _ (by decide)
    have hb : qubitBit n x b < 2 := Nat.mod_lt _ (by decide)
    omega⟩

/-- Lift a `4 × 4` two-qubit gate `U` acting on qubits `(a, b)` to an `n`-qubit operator on `ℂ^{2^n}`. -/
def lift2Qubit (n : ℕ) (a b : Fin n) (U : Matrix (Fin 4) (Fin 4) ℂ) :
    Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ :=
  fun x y =>
    if (List.finRange n).all (fun j => j == a || j == b || qubitBit n x j == qubitBit n y j) then
      U (twoQubitIdx n a b x) (twoQubitIdx n a b y)
    else
      0

/-- A valid single parallel layer of disjoint `4 × 4` two-qubit unitary gates on `n` qubits. -/
def IsValid2QubitLayer (n : ℕ) (L : List (Fin n × Fin n × Matrix (Fin 4) (Fin 4) ℂ)) : Prop :=
  (L.flatMap (fun g => [g.1, g.2.1])).Nodup ∧
  ∀ g ∈ L, g.1 ≠ g.2.1 ∧ g.2.2.conjTranspose * g.2.2 = 1

/-- Unitary matrix of a single parallel 2-qubit gate layer. -/
def eval2QubitLayer (n : ℕ) (L : List (Fin n × Fin n × Matrix (Fin 4) (Fin 4) ℂ)) :
    Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ :=
  L.foldl (fun acc g => acc * lift2Qubit n g.1 g.2.1 g.2.2) 1

/-- Computational basis product state `|0^n⟩ ∈ ℂ^{2^n}`. -/
def basisZeroState (n : ℕ) : Fin (2 ^ n) → ℂ :=
  fun x => if x.val = 0 then 1 else 0

/-- Output state `U_D ⋯ U_1 |0^n⟩` of a depth-`circ.length` all-to-all 2-qubit quantum circuit. -/
def evalCircuitState (n : ℕ)
    (circ : List (List (Fin n × Fin n × Matrix (Fin 4) (Fin 4) ℂ))) : Fin (2 ^ n) → ℂ :=
  circ.foldl (fun ψ L => Matrix.mulVec (eval2QubitLayer n L) ψ) (basisZeroState n)

/-- Exact characterization of a `q`-local operator `P = P_S ⊗ I_{S^c}` acting nontrivially only
    on a qubit subset `S` with `S.card ≤ q`. -/
def IsQLocalOperator (n q : ℕ) (P : Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ) : Prop :=
  ∃ S : Finset (Fin n), S.card ≤ q ∧
    (∀ x y : Fin (2 ^ n), (∃ j : Fin n, j ∉ S ∧ qubitBit n x j ≠ qubitBit n y j) → P x y = 0) ∧
    (∀ x y x' y' : Fin (2 ^ n),
      (∀ j ∈ S, qubitBit n x j = qubitBit n x' j ∧ qubitBit n y j = qubitBit n y' j) →
      (∀ j : Fin n, j ∉ S → qubitBit n x j = qubitBit n y j ∧ qubitBit n x' j = qubitBit n y' j) →
      P x y = P x' y')

/-- Parent statement (`open-qpcp-sqrt-depth-nlts.lean`): `Ω(√n)` low-energy circuit depth. -/
def QPCPSqrtDepth : Prop :=
  ∃ (q g : ℕ) (ε c : ℝ), 0 < ε ∧ 0 < c ∧
    ∀ (N₀ : ℕ), ∃ (n m : ℕ), max N₀ 2 ≤ n ∧ 1 ≤ m ∧
      ∃ (P : Fin m → Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ),
        IsFrustrationFree (2 ^ n) m P ∧
        (∀ i : Fin m, IsQLocalOperator n q (P i)) ∧
        (∀ i : Fin m, (Finset.univ.filter (fun j : Fin m => P i * P j ≠ P j * P i)).card ≤ g) ∧
        ∀ (circ : List (List (Fin n × Fin n × Matrix (Fin 4) (Fin 4) ℂ))),
          (∀ L ∈ circ, IsValid2QubitLayer n L) →
          (matQuadForm (2 ^ n) (localProjectorHam (2 ^ n) m P) (evalCircuitState n circ)).re ≤
            ε * (m : ℝ) →
          c * Real.sqrt (n : ℝ) ≤ (circ.length : ℝ)

/-- Child L1 statement (`open-qpcp-superlog-depth-nlts.lean`): `Ω((log n)²)` low-energy depth. -/
def QPCPSuperLogDepth : Prop :=
  ∃ (q g : ℕ) (ε c : ℝ), 0 < ε ∧ 0 < c ∧
    ∀ (N₀ : ℕ), ∃ (n m : ℕ), max N₀ 2 ≤ n ∧ 1 ≤ m ∧
      ∃ (P : Fin m → Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ),
        IsFrustrationFree (2 ^ n) m P ∧
        (∀ i : Fin m, IsQLocalOperator n q (P i)) ∧
        (∀ i : Fin m, (Finset.univ.filter (fun j : Fin m => P i * P j ≠ P j * P i)).card ≤ g) ∧
        ∀ (circ : List (List (Fin n × Fin n × Matrix (Fin 4) (Fin 4) ℂ))),
          (∀ L ∈ circ, IsValid2QubitLayer n L) →
          (matQuadForm (2 ^ n) (localProjectorHam (2 ^ n) m P) (evalCircuitState n circ)).re ≤
            ε * (m : ℝ) →
          c * (Real.log (n : ℝ)) ^ 2 ≤ (circ.length : ℝ)

/-- Foundation Rung statement (`chain-quantum-info-4-nlts-quantum-pcp-gap.lean`): `Ω(log n)` NLTS. -/
def NLTSLogDepth : Prop :=
  ∃ (q g : ℕ) (ε c : ℝ), 0 < ε ∧ 0 < c ∧
    ∀ (N₀ : ℕ), ∃ (n m : ℕ), max N₀ 2 ≤ n ∧ 1 ≤ m ∧
      ∃ (P : Fin m → Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ),
        IsFrustrationFree (2 ^ n) m P ∧
        (∀ i : Fin m, IsQLocalOperator n q (P i)) ∧
        (∀ i : Fin m, (Finset.univ.filter (fun j : Fin m => P i * P j ≠ P j * P i)).card ≤ g) ∧
        ∀ (circ : List (List (Fin n × Fin n × Matrix (Fin 4) (Fin 4) ℂ))),
          (∀ L ∈ circ, IsValid2QubitLayer n L) →
          (matQuadForm (2 ^ n) (localProjectorHam (2 ^ n) m P) (evalCircuitState n circ)).re ≤
            ε * (m : ℝ) →
          c * Real.log (n : ℝ) ≤ (circ.length : ℝ)

/-- Master Reduction Theorem for the Quantum PCP beyond-NLTS depth hierarchy. -/
def statementProp : Prop :=
  (QPCPSqrtDepth → QPCPSuperLogDepth) ∧
  (QPCPSuperLogDepth → NLTSLogDepth) ∧
  (¬ NLTSLogDepth → ¬ QPCPSuperLogDepth) ∧
  (¬ QPCPSuperLogDepth → ¬ QPCPSqrtDepth)

/-- Elementary analytic bound: `(log x)² ≤ 16 √x` for every `x ≥ 1`. -/
lemma log_sq_le_16_sqrt (x : ℝ) (hx : 1 ≤ x) :
    (Real.log x) ^ 2 ≤ 16 * Real.sqrt x := by
  have hxpos : 0 < x := by linarith
  have h4pos : 0 < Real.sqrt (Real.sqrt x) := Real.sqrt_pos.mpr (Real.sqrt_pos.mpr hxpos)
  have hlog : Real.log (Real.sqrt (Real.sqrt x)) ≤ Real.sqrt (Real.sqrt x) - 1 :=
    Real.log_le_sub_one_of_pos h4pos
  have hlog_eq : Real.log (Real.sqrt (Real.sqrt x)) = Real.log x / 4 := by
    rw [Real.log_sqrt (Real.sqrt_nonneg x), Real.log_sqrt (le_of_lt hxpos)]
    ring
  have hlog_nn : 0 ≤ Real.log x := Real.log_nonneg hx
  have hbound : Real.log x ≤ 4 * Real.sqrt (Real.sqrt x) := by linarith
  have hsq : (Real.log x) ^ 2 ≤ (4 * Real.sqrt (Real.sqrt x)) ^ 2 := by
    nlinarith
  have hrhs : (4 * Real.sqrt (Real.sqrt x)) ^ 2 = 16 * Real.sqrt x := by
    rw [mul_pow, Real.sq_sqrt (Real.sqrt_nonneg x)]
    norm_num
  linarith

/-- For every `n ≥ 3`, `1 ≤ log n` (since `e < 3`), hence `log n ≤ (log n)²`. -/
lemma log_le_log_sq_of_three_le (n : ℕ) (hn : 3 ≤ n) :
    Real.log (n : ℝ) ≤ (Real.log (n : ℝ)) ^ 2 := by
  have he3 : Real.exp 1 ≤ (3 : ℝ) := by
    have h := Real.exp_one_lt_d9
    linarith
  have h3n : (3 : ℝ) ≤ (n : ℝ) := by exact_mod_cast hn
  have hen : Real.exp 1 ≤ (n : ℝ) := le_trans he3 h3n
  have h1le : (1 : ℝ) ≤ Real.log (n : ℝ) := by
    calc
      (1 : ℝ) = Real.log (Real.exp 1) := (Real.log_exp 1).symm
      _ ≤ Real.log (n : ℝ) := Real.log_le_log (Real.exp_pos 1) hen
  nlinarith

lemma qpcp_sqrt_implies_superlog_aux : QPCPSqrtDepth → QPCPSuperLogDepth := by
  rintro ⟨q, g, ε, c, hε, hc, hSqrt⟩
  refine ⟨q, g, ε, c / 16, hε, by linarith, ?_⟩
  intro N₀
  obtain ⟨n, m, hn, hm, P, hff, hloc, hdeg, hdepth⟩ := hSqrt N₀
  refine ⟨n, m, hn, hm, P, hff, hloc, hdeg, ?_⟩
  intro circ hvalid henergy
  have hbase := hdepth circ hvalid henergy
  have hn1 : (1 : ℝ) ≤ (n : ℝ) := by
    have h2 : 2 ≤ n := le_trans (le_max_right N₀ 2) hn
    have : 1 ≤ n := by omega
    exact_mod_cast this
  have hlog := log_sq_le_16_sqrt (n : ℝ) hn1
  have hstep : (c / 16) * (Real.log (n : ℝ)) ^ 2 ≤ c * Real.sqrt (n : ℝ) := by
    nlinarith
  exact le_trans hstep hbase

lemma qpcp_superlog_implies_nlts_log_aux : QPCPSuperLogDepth → NLTSLogDepth := by
  rintro ⟨q, g, ε, c, hε, hc, hSuper⟩
  refine ⟨q, g, ε, c, hε, hc, ?_⟩
  intro N₀
  obtain ⟨n, m, hn, hm, P, hff, hloc, hdeg, hdepth⟩ := hSuper (max N₀ 3)
  have hn2 : max N₀ 2 ≤ n := by
    have h1 : max N₀ 2 ≤ max (max N₀ 3) 2 := by omega
    exact le_trans h1 hn
  have hn3 : 3 ≤ n := by omega
  refine ⟨n, m, hn2, hm, P, hff, hloc, hdeg, ?_⟩
  intro circ hvalid henergy
  have hbase := hdepth circ hvalid henergy
  have hlog := log_le_log_sq_of_three_le n hn3
  have hstep : c * Real.log (n : ℝ) ≤ c * (Real.log (n : ℝ)) ^ 2 :=
    mul_le_mul_of_nonneg_left hlog (le_of_lt hc)
  exact le_trans hstep hbase

theorem proof : statementProp :=
  ⟨qpcp_sqrt_implies_superlog_aux,
   qpcp_superlog_implies_nlts_log_aux,
   fun hnot hSuper => hnot (qpcp_superlog_implies_nlts_log_aux hSuper),
   fun hnot hSqrt => hnot (qpcp_sqrt_implies_superlog_aux hSqrt)⟩

theorem qpcp_sqrt_implies_superlog : QPCPSqrtDepth → QPCPSuperLogDepth := proof.1

theorem qpcp_superlog_implies_nlts_log : QPCPSuperLogDepth → NLTSLogDepth := proof.2.1

theorem qpcp_not_nlts_log_implies_not_superlog : ¬ NLTSLogDepth → ¬ QPCPSuperLogDepth :=
  proof.2.2.1

theorem qpcp_not_superlog_implies_not_sqrt : ¬ QPCPSuperLogDepth → ¬ QPCPSqrtDepth :=
  proof.2.2.2
