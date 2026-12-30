/-
Copyright 2026 Swarm Tips contributors
SPDX-License-Identifier: Apache-2.0
-/

import Mathlib.Data.Fin.Basic
import Mathlib.Data.Finset.Basic
import Mathlib.Data.Finset.Card
import Mathlib.Data.Fintype.BigOperators
import Mathlib.Data.Complex.Basic
import Mathlib.Data.Matrix.Basic
import Mathlib.Analysis.Real.Sqrt
import Mathlib.Analysis.SpecialFunctions.Log.Basic
import Mathlib.Analysis.SpecialFunctions.ExpDeriv
import Mathlib.Algebra.BigOperators.Group.Finset.Basic
import Mathlib.Algebra.BigOperators.Fin
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.Ring
import SwarmProofs.Chains.QuantumInfo.Defs.V1

/-!
# Track 1 Definitions: Quantum PCP, Ancilla-Enabled Circuits & Beyond-NLTS (V1)

Canonical frozen definitions for the v2 Quantum PCP / Beyond-NLTS hierarchy:
1. True qubit-support and qubit-participation-degree boundedness (`SupportedOnQubits`,
   `IsBoundedDegreeLocal`), closing the v1 commuting-code zero-degree loophole.
2. Ancilla-enabled low-energy circuit depth (`joinIdx`, `ancSlice`, `ancillaQuadForm`,
   `LowEnergyDepthLB`), evaluating `⟨ψ|(H ⊗ I_{2^a})|ψ⟩` for arbitrary ancilla counts `a : ℕ`
   and closing the v1 ancilla-free Clifford/stabilizer loophole.
3. Exact Anshu–Breuckmann–Nirkhe (2022) 3-pillar vocabulary: Hamming distances, Z-basis and
   Walsh–Hadamard X-basis probability masses, CSS codes & projector Hamiltonians, Light-Cone
   Concentration (Q1), Fourier/Cluster Uncertainty (Q2), Clustered Good CSS Codes (Q3),
   Constant-Soundness qLTCs, Stabilizer Log-Depth Barrier, NLStab v2, and Shallow Decoder
   composition.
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

/-- Pad a layer of 2-qubit gates on `n` qubits by appending `b` untouched ancilla qubits. -/
def padLayer (n b : ℕ) (L : List (Fin n × Fin n × Matrix (Fin 4) (Fin 4) ℂ)) :
    List (Fin (n + b) × Fin (n + b) × Matrix (Fin 4) (Fin 4) ℂ) :=
  L.map (fun g => (Fin.castAdd b g.1, Fin.castAdd b g.2.1, g.2.2))

/-- Pad an entire 2-qubit circuit on `n` qubits by appending `b` untouched ancilla qubits. -/
def padCircuit (n b : ℕ)
    (circ : List (List (Fin n × Fin n × Matrix (Fin 4) (Fin 4) ℂ))) :
    List (List (Fin (n + b) × Fin (n + b) × Matrix (Fin 4) (Fin 4) ℂ)) :=
  circ.map (padLayer n b)

/-- Exact characterization of an operator `P = P_S ⊗ I_{S^c}` acting nontrivially only on
    the explicit qubit support `S : Finset (Fin n)`. -/
def SupportedOnQubits (n : ℕ) (S : Finset (Fin n))
    (P : Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ) : Prop :=
  (∀ x y : Fin (2 ^ n), (∃ j : Fin n, j ∉ S ∧ qubitBit n x j ≠ qubitBit n y j) → P x y = 0) ∧
  (∀ x y x' y' : Fin (2 ^ n),
    (∀ j ∈ S, qubitBit n x j = qubitBit n x' j ∧ qubitBit n y j = qubitBit n y' j) →
    (∀ j : Fin n, j ∉ S → qubitBit n x j = qubitBit n y j ∧ qubitBit n x' j = qubitBit n y' j) →
    P x y = P x' y')

/-- True bounded-degree `q`-local interaction structure: there exists a support assignment
    `supp : Fin m → Finset (Fin n)` such that every term `P i` has nonempty support of size `≤ q`,
    acts trivially outside `supp i`, and every qubit `j : Fin n` participates in at most `g`
    interaction supports (fixing the v1 commuting-code zero-degree loophole). -/
def IsBoundedDegreeLocal (n m q g : ℕ)
    (P : Fin m → Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ) : Prop :=
  ∃ supp : Fin m → Finset (Fin n),
    (∀ i : Fin m, (supp i).Nonempty ∧ (supp i).card ≤ q ∧ SupportedOnQubits n (supp i) (P i)) ∧
    (∀ j : Fin n, (Finset.univ.filter (fun i : Fin m => j ∈ supp i)).card ≤ g)

/-- Combine a system-register index `s : Fin (2^n)` and an ancilla-register index `t : Fin (2^a)`
    into a joint computational-basis index `s + 2^n · t : Fin (2^(n+a))`. -/
def joinIdx (n a : ℕ) (s : Fin (2 ^ n)) (t : Fin (2 ^ a)) : Fin (2 ^ (n + a)) :=
  ⟨s.val + 2 ^ n * t.val, by
    have hs : s.val < 2 ^ n := s.isLt
    have ht : t.val + 1 ≤ 2 ^ a := t.isLt
    have hmul : 2 ^ n * (t.val + 1) ≤ 2 ^ n * 2 ^ a := Nat.mul_le_mul_left (2 ^ n) ht
    rw [Nat.pow_add]
    nlinarith⟩

/-- Extract the `n`-qubit system slice `s ↦ ψ(s, t)` for a fixed ancilla basis state `t`. -/
def ancSlice (n a : ℕ) (ψ : Fin (2 ^ (n + a)) → ℂ) (t : Fin (2 ^ a)) : Fin (2 ^ n) → ℂ :=
  fun s => ψ (joinIdx n a s t)

/-- Ancilla-extended quadratic form `⟨ψ | (A ⊗ I_{2^a}) | ψ⟩ = ∑_t ⟨ψ_t | A | ψ_t⟩`. -/
def ancillaQuadForm (n a : ℕ) (A : Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ)
    (ψ : Fin (2 ^ (n + a)) → ℂ) : ℂ :=
  Finset.sum Finset.univ (fun t : Fin (2 ^ a) => matQuadForm (2 ^ n) A (ancSlice n a ψ t))

/-- General low-energy circuit depth lower bound `Ω(f n)` for frustration-free bounded-degree
    `q`-local projector Hamiltonians against arbitrary ancilla-assisted 2-qubit circuits. -/
def LowEnergyDepthLB (f : ℕ → ℝ) : Prop :=
  ∃ (q g : ℕ) (ε c : ℝ), 0 < ε ∧ 0 < c ∧
    ∀ (N₀ : ℕ), ∃ (n m : ℕ), max N₀ 2 ≤ n ∧ 1 ≤ m ∧
      ∃ (P : Fin m → Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ),
        IsFrustrationFree (2 ^ n) m P ∧
        IsBoundedDegreeLocal n m q g P ∧
        ∀ (a : ℕ) (circ : List (List (Fin (n + a) × Fin (n + a) × Matrix (Fin 4) (Fin 4) ℂ))),
          (∀ L ∈ circ, IsValid2QubitLayer (n + a) L) →
          (ancillaQuadForm n a (localProjectorHam (2 ^ n) m P)
            (evalCircuitState (n + a) circ)).re ≤ ε * (m : ℝ) →
          c * f n ≤ (circ.length : ℝ)

/-- v2 NLTS Theorem (Anshu–Breuckmann–Nirkhe 2022): `Ω(log n)` ancilla-assisted low-energy depth. -/
def NLTSLogDepthV2 : Prop :=
  LowEnergyDepthLB (fun n => Real.log (n : ℝ))

/-- v2 Super-Logarithmic Beyond-NLTS Conjecture: `Ω((log n)²)` ancilla-assisted low-energy depth. -/
def QPCPSuperLogDepthV2 : Prop :=
  LowEnergyDepthLB (fun n => (Real.log (n : ℝ)) ^ 2)

/-- v2 Polynomial Beyond-NLTS Conjecture: `Ω(√n)` ancilla-assisted low-energy depth. -/
def QPCPSqrtDepthV2 : Prop :=
  LowEnergyDepthLB (fun n => Real.sqrt (n : ℝ))

/-- Hamming distance between `n`-bit computational-basis indices `x, y : Fin (2^n)`. -/
def qubitHammingDist (n : ℕ) (x y : Fin (2 ^ n)) : ℕ :=
  (Finset.univ.filter (fun j : Fin n => qubitBit n x j ≠ qubitBit n y j)).card

/-- Hamming weight of an `n`-bit computational-basis index `x : Fin (2^n)`. -/
def hammingWeight (n : ℕ) (x : Fin (2 ^ n)) : ℕ :=
  (Finset.univ.filter (fun j : Fin n => qubitBit n x j = 1)).card

/-- Minimum Hamming distance between two subsets `S₁, S₂ ⊆ {0, 1}^n` (defaulting to `n` when empty). -/
def setHammingDist (n : ℕ) (S₁ S₂ : Finset (Fin (2 ^ n))) : ℕ :=
  ((S₁ ×ˢ S₂).image (fun p => qubitHammingDist n p.1 p.2)).min.untopD n

/-- Minimum Hamming distance from a string `x` to a subset `S ⊆ {0, 1}^n` (defaulting to `n` when empty). -/
def pointSetHammingDist (n : ℕ) (x : Fin (2 ^ n)) (S : Finset (Fin (2 ^ n))) : ℕ :=
  (S.image (fun y => qubitHammingDist n x y)).min.untopD n

/-- Bitwise dot product `∑_j x_j · y_j` of two `n`-bit computational-basis indices. -/
def bitInnerProd (n : ℕ) (x y : Fin (2 ^ n)) : ℕ :=
  Finset.sum Finset.univ (fun j : Fin n => qubitBit n x j * qubitBit n y j)

/-- Bitwise XOR of two `n`-bit indices `x, y : Fin (2^n)`. -/
def bitXor (n : ℕ) (x y : Fin (2 ^ n)) : Fin (2 ^ n) :=
  ⟨Nat.xor x.val y.val, Nat.xor_lt_two_pow x.isLt y.isLt⟩

/-- `n`-qubit Walsh–Hadamard unitary matrix `H^{⊗n}` on `ℂ^{2^n}`. -/
noncomputable def walshHadamardMat (n : ℕ) : Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ :=
  fun y x => ((Real.sqrt (2 ^ n : ℝ) : ℂ)⁻¹) * ((-1 : ℂ) ^ bitInnerProd n x y)

/-- Action of `H^{⊗n}` on an `n`-qubit state vector `v : Fin (2^n) → ℂ`. -/
noncomputable def walshHadamardVec (n : ℕ) (v : Fin (2 ^ n) → ℂ) : Fin (2 ^ n) → ℂ :=
  Matrix.mulVec (walshHadamardMat n) v

/-- Single-string Z-basis marginal probability `p_Z(x) = ∑_t |ψ(x, t)|²`. -/
def zBasisProb (n a : ℕ) (ψ : Fin (2 ^ (n + a)) → ℂ) (x : Fin (2 ^ n)) : ℝ :=
  Finset.sum Finset.univ (fun t : Fin (2 ^ a) => Complex.normSq (ancSlice n a ψ t x))

/-- Z-basis probability mass `p_Z(S) = ∑_{x ∈ S} p_Z(x)` of a subset `S ⊆ {0, 1}^n`. -/
def zBasisMass (n a : ℕ) (ψ : Fin (2 ^ (n + a)) → ℂ) (S : Finset (Fin (2 ^ n))) : ℝ :=
  Finset.sum S (fun x => zBasisProb n a ψ x)

/-- Single-string X-basis marginal probability `p_X(y) = ∑_t |(H^{⊗n} ψ_t)(y)|²`. -/
noncomputable def xBasisProb (n a : ℕ) (ψ : Fin (2 ^ (n + a)) → ℂ) (y : Fin (2 ^ n)) : ℝ :=
  Finset.sum Finset.univ (fun t : Fin (2 ^ a) =>
    Complex.normSq (walshHadamardVec n (ancSlice n a ψ t) y))

/-- X-basis probability mass `p_X(S) = ∑_{y ∈ S} p_X(y)` of a subset `S ⊆ {0, 1}^n`. -/
noncomputable def xBasisMass (n a : ℕ) (ψ : Fin (2 ^ (n + a)) → ℂ)
    (S : Finset (Fin (2 ^ n))) : ℝ :=
  Finset.sum S (fun y => xBasisProb n a ψ y)

/-- Parity `(∑_{k ∈ S} x_k) mod 2` of an `n`-bit string `x` on check support `S`. -/
def checkParity (n : ℕ) (S : Finset (Fin n)) (x : Fin (2 ^ n)) : ℕ :=
  (Finset.sum S (fun k => qubitBit n x k)) % 2

/-- Z-basis check violation projector `(I - Z_S) / 2` (diagonal in the computational basis). -/
def zCheckProj (n : ℕ) (S : Finset (Fin n)) : Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ :=
  fun x y => if x = y ∧ checkParity n S x = 1 then 1 else 0

/-- X-basis check violation projector `(I - X_S) / 2 = H^{⊗n} ((I - Z_S)/2) H^{⊗n}`. -/
noncomputable def xCheckProj (n : ℕ) (S : Finset (Fin n)) :
    Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ :=
  walshHadamardMat n * zCheckProj n S * walshHadamardMat n

/-- A Calderbank–Shor–Steane (CSS) quantum error-correcting code on `n` qubits defined by
    `mX` X-checks and `mZ` Z-checks with mutually even overlaps (`H_X H_Z^T = 0` over `𝔽₂`). -/
structure CSSCode (n : ℕ) where
  mX : ℕ
  mZ : ℕ
  xChecks : Fin mX → Finset (Fin n)
  zChecks : Fin mZ → Finset (Fin n)
  commutes : ∀ (i : Fin mX) (j : Fin mZ), Even (xChecks i ∩ zChecks j).card

/-- Local projector family `H(C) = ∑_i (I - X_{a_i})/2 + ∑_j (I - Z_{b_j})/2` of a CSS code. -/
noncomputable def cssProjectorFamily {n : ℕ} (C : CSSCode n) :
    Fin (C.mX + C.mZ) → Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ :=
  fun idx =>
    if h : idx.val < C.mX then
      xCheckProj n (C.xChecks ⟨idx.val, h⟩)
    else
      zCheckProj n (C.zChecks ⟨idx.val - C.mX, by omega⟩)

/-- Number of Z-checks violated by a Z-basis string `x : Fin (2^n)`. -/
def zSyndromeWeight {n : ℕ} (C : CSSCode n) (x : Fin (2 ^ n)) : ℕ :=
  (Finset.univ.filter (fun j : Fin C.mZ => checkParity n (C.zChecks j) x = 1)).card

/-- Number of X-checks violated by an X-basis string `y : Fin (2^n)`. -/
def xSyndromeWeight {n : ℕ} (C : CSSCode n) (y : Fin (2 ^ n)) : ℕ :=
  (Finset.univ.filter (fun i : Fin C.mX => checkParity n (C.xChecks i) y = 1)).card

/-- Low-Z-syndrome strings `{ x | w_Z(x) ≤ thresh }`. -/
noncomputable def lowZSyndromeSet {n : ℕ} (C : CSSCode n) (thresh : ℝ) : Finset (Fin (2 ^ n)) :=
  Finset.univ.filter (fun x => (zSyndromeWeight C x : ℝ) ≤ thresh)

/-- Low-X-syndrome strings `{ y | w_X(y) ≤ thresh }`. -/
noncomputable def lowXSyndromeSet {n : ℕ} (C : CSSCode n) (thresh : ℝ) : Finset (Fin (2 ^ n)) :=
  Finset.univ.filter (fun y => (xSyndromeWeight C y : ℝ) ≤ thresh)

/-- Z-codewords `ker(H_Z) = { x | w_Z(x) = 0 }`. -/
def zCodewords {n : ℕ} (C : CSSCode n) : Finset (Fin (2 ^ n)) :=
  Finset.univ.filter (fun x => zSyndromeWeight C x = 0)

/-- X-codewords `ker(H_X) = { y | w_X(y) = 0 }`. -/
def xCodewords {n : ℕ} (C : CSSCode n) : Finset (Fin (2 ^ n)) :=
  Finset.univ.filter (fun y => xSyndromeWeight C y = 0)

/-- Indicator bitstring `v_S ∈ {0, 1}^n` of a qubit subset `S : Finset (Fin n)`. -/
def indicatorIdx (n : ℕ) (S : Finset (Fin n)) : Fin (2 ^ n) :=
  ⟨Finset.sum S (fun j => 2 ^ j.val), by
    have hle : Finset.sum S (fun j : Fin n => 2 ^ j.val) ≤
        Finset.sum (Finset.univ : Finset (Fin n)) (fun j => 2 ^ j.val) :=
      Finset.sum_le_univ_sum_of_nonneg (fun _ => Nat.zero_le _)
    have huniv : Finset.sum (Finset.univ : Finset (Fin n)) (fun j => 2 ^ j.val) + 1 = 2 ^ n := by
      clear hle S
      induction n with
      | zero => simp
      | succ k ih =>
        rw [Fin.sum_univ_castSucc]
        simp only [Fin.val_castSucc, Fin.val_last]
        have hpow : 2 ^ (k + 1) = 2 ^ k + 2 ^ k := by ring
        omega
    omega⟩

/-- XOR-linear combination of a list of check subsets indexed by a bitmask `mask : Fin m → Bool`. -/
def checkSpanVec (n m : ℕ) (checks : Fin m → Finset (Fin n)) (mask : Fin m → Bool) :
    Fin (2 ^ n) :=
  (List.finRange m).foldl
    (fun acc i => if mask i then bitXor n acc (indicatorIdx n (checks i)) else acc)
    ⟨0, Nat.two_pow_pos n⟩

/-- Rowspace `rowspace(H_X) ⊆ {0, 1}^n` generated by X-checks of a CSS code `C`. -/
def xRowspace {n : ℕ} (C : CSSCode n) : Finset (Fin (2 ^ n)) :=
  Finset.univ.image (checkSpanVec n C.mX C.xChecks)

/-- Rowspace `rowspace(H_Z) ⊆ {0, 1}^n` generated by Z-checks of a CSS code `C`. -/
def zRowspace {n : ℕ} (C : CSSCode n) : Finset (Fin (2 ^ n)) :=
  Finset.univ.image (checkSpanVec n C.mZ C.zChecks)

/-- Logical Z-coset `u ⊕ rowspace(H_X)` of a Z-codeword `u ∈ ker(H_Z)`. -/
def zLogicalCoset {n : ℕ} (C : CSSCode n) (u : Fin (2 ^ n)) : Finset (Fin (2 ^ n)) :=
  (xRowspace C).image (fun s => bitXor n u s)

/-- Logical X-coset `v ⊕ rowspace(H_Z)` of an X-codeword `v ∈ ker(H_X)`. -/
def xLogicalCoset {n : ℕ} (C : CSSCode n) (v : Fin (2 ^ n)) : Finset (Fin (2 ^ n)) :=
  (zRowspace C).image (fun s => bitXor n v s)

/-- Family of all distinct logical Z-cosets `{ u ⊕ rowspace(H_X) | u ∈ ker(H_Z) }`. -/
def zLogicalCosets {n : ℕ} (C : CSSCode n) : Finset (Finset (Fin (2 ^ n))) :=
  (zCodewords C).image (zLogicalCoset C)

/-- Family of all distinct logical X-cosets `{ v ⊕ rowspace(H_Z) | v ∈ ker(H_X) }`. -/
def xLogicalCosets {n : ℕ} (C : CSSCode n) : Finset (Finset (Fin (2 ^ n))) :=
  (xCodewords C).image (xLogicalCoset C)

/-- ABN Pillar Q1 (Eldar–Harrow / Anshu–Nirkhe / ABN-2022 Light-Cone Concentration):
    There exist universal constants `c_lc > 0` and `B > 1` such that for any ancilla-assisted
    depth-`d` 2-qubit quantum circuit state `ψ` on `n + a` qubits and any two bitstring subsets
    `S₁, S₂ ⊆ {0, 1}^n` separated by Hamming distance `Δ = setHammingDist n S₁ S₂`, both the
    Z-basis and X-basis marginal mass products satisfy `p(S₁) · p(S₂) ≤ exp(-c_lc · Δ² / (n · B^d))`. -/
def ABN_LightConeConcentration : Prop :=
  ∃ (c_lc B : ℝ), 0 < c_lc ∧ 1 < B ∧
    ∀ (n a : ℕ), 1 ≤ n →
      ∀ (circ : List (List (Fin (n + a) × Fin (n + a) × Matrix (Fin 4) (Fin 4) ℂ))),
        (∀ L ∈ circ, IsValid2QubitLayer (n + a) L) →
        ∀ (S₁ S₂ : Finset (Fin (2 ^ n))),
          let ψ := evalCircuitState (n + a) circ
          let Δ : ℝ := (setHammingDist n S₁ S₂ : ℝ)
          let bound := Real.exp (-c_lc * Δ ^ 2 / ((n : ℝ) * B ^ circ.length))
          zBasisMass n a ψ S₁ * zBasisMass n a ψ S₂ ≤ bound ∧
          xBasisMass n a ψ S₁ * xBasisMass n a ψ S₂ ≤ bound

/-- ABN Pillar Q2 (Donoho–Stark / ABN-2022 Quantum Fourier–Cluster Uncertainty Principle):
    For every unit-norm state `ψ` on `n + a` qubits (arbitrary ancillas `a`) and any two bitstring
    subsets `A, B ⊆ {0, 1}^n`, `p_Z(A) + p_X(B) ≤ 1 + √(|A| · |B| / 2^n)`. -/
def ABN_FourierClusterUncertainty : Prop :=
  ∀ (n a : ℕ) (ψ : Fin (2 ^ (n + a)) → ℂ),
    Finset.sum Finset.univ (fun x : Fin (2 ^ (n + a)) => Complex.normSq (ψ x)) = 1 →
    ∀ (A B : Finset (Fin (2 ^ n))),
      zBasisMass n a ψ A + xBasisMass n a ψ B ≤
        1 + Real.sqrt (((A.card * B.card : ℕ) : ℝ) / ((2 : ℝ) ^ n))

/-- ABN Pillar Q3 (Clustered Good CSS Codes — Panteleev–Kalachev / Leverrier–Zémor / ABN-2022):
    There exist universal constants `q, g : ℕ` and `ε₀, δ, η > 0` such that for arbitrarily large
    `n`, there exists a frustration-free `(q, g)`-bounded-degree CSS code `C` whose low-Z-syndrome
    and low-X-syndrome sets at threshold `ε₀ · m` each admit pairwise-disjoint cluster coverings
    `ℱ_Z, ℱ_X` with pairwise Hamming separation `≥ δ · n` and sub-exponential cluster size product
    `|A| · |B| ≤ 2^n · exp(-η · n)` for all `A ∈ ℱ_Z`, `B ∈ ℱ_X`. -/
def ABN_ExistsClusteredGoodCSS : Prop :=
  ∃ (q g : ℕ) (ε₀ δ η : ℝ), 0 < ε₀ ∧ 0 < δ ∧ 0 < η ∧
    ∀ (N₀ : ℕ), ∃ (n : ℕ) (C : CSSCode n),
      max N₀ 2 ≤ n ∧ 1 ≤ C.mX + C.mZ ∧
      IsFrustrationFree (2 ^ n) (C.mX + C.mZ) (cssProjectorFamily C) ∧
      IsBoundedDegreeLocal n (C.mX + C.mZ) q g (cssProjectorFamily C) ∧
      ∃ (FZ FX : Finset (Finset (Fin (2 ^ n)))),
        (lowZSyndromeSet C (ε₀ * ((C.mX + C.mZ : ℕ) : ℝ)) ⊆ FZ.biUnion id) ∧
        (lowXSyndromeSet C (ε₀ * ((C.mX + C.mZ : ℕ) : ℝ)) ⊆ FX.biUnion id) ∧
        (∀ A ∈ FZ, ∀ B ∈ FZ, A ≠ B → Disjoint A B ∧ δ * (n : ℝ) ≤ (setHammingDist n A B : ℝ)) ∧
        (∀ A ∈ FX, ∀ B ∈ FX, A ≠ B → Disjoint A B ∧ δ * (n : ℝ) ≤ (setHammingDist n A B : ℝ)) ∧
        (∀ A ∈ FZ, ∀ B ∈ FX,
          ((A.card * B.card : ℕ) : ℝ) ≤ ((2 : ℝ) ^ n) * Real.exp (-η * (n : ℝ)))

/-- Open Frontier: Constant-Soundness `c³`-qLTC (Good Quantum Locally Testable CSS Codes):
    There exist universal constants `q, g : ℕ` and `ρ, δ_d, R > 0` such that for arbitrarily large
    `n`, there exists a frustration-free `(q, g)`-bounded-degree CSS code `C` with:
    (1) constant soundness `ρ`: `dist(x, ker H_Z)/n ≤ (1/ρ) · w_Z(x)/m` and symmetrically for `X`,
    (2) linear quantum distance `δ_d · n` between distinct logical Z-cosets (and X-cosets),
    (3) linear rate `R`: `|rowspace(H_X)| · |rowspace(H_Z)| ≤ 2^n · exp(-R · n)`. -/
def QLTCConstantSoundness : Prop :=
  ∃ (q g : ℕ) (ρ δ_d R : ℝ), 0 < ρ ∧ 0 < δ_d ∧ 0 < R ∧
    ∀ (N₀ : ℕ), ∃ (n : ℕ) (C : CSSCode n),
      max N₀ 2 ≤ n ∧ 1 ≤ C.mX + C.mZ ∧
      IsFrustrationFree (2 ^ n) (C.mX + C.mZ) (cssProjectorFamily C) ∧
      IsBoundedDegreeLocal n (C.mX + C.mZ) q g (cssProjectorFamily C) ∧
      (∀ x : Fin (2 ^ n),
        (pointSetHammingDist n x (zCodewords C) : ℝ) / (n : ℝ) ≤
          (1 / ρ) * ((zSyndromeWeight C x : ℝ) / ((C.mX + C.mZ : ℕ) : ℝ))) ∧
      (∀ y : Fin (2 ^ n),
        (pointSetHammingDist n y (xCodewords C) : ℝ) / (n : ℝ) ≤
          (1 / ρ) * ((xSyndromeWeight C y : ℝ) / ((C.mX + C.mZ : ℕ) : ℝ))) ∧
      (∀ U ∈ zLogicalCosets C, ∀ V ∈ zLogicalCosets C, U ≠ V →
        δ_d * (n : ℝ) ≤ (setHammingDist n U V : ℝ)) ∧
      (∀ U ∈ xLogicalCosets C, ∀ V ∈ xLogicalCosets C, U ≠ V →
        δ_d * (n : ℝ) ≤ (setHammingDist n U V : ℝ)) ∧
      (((xRowspace C).card * (zRowspace C).card : ℕ) : ℝ) ≤
        ((2 : ℝ) ^ n) * Real.exp (-R * (n : ℝ))

/-- Single-qubit Pauli matrices `I, X, Y, Z` on `ℂ^2`. -/
def pauli1Q : Fin 4 → Matrix (Fin 2) (Fin 2) ℂ
  | 0 => !![1, 0; 0, 1]
  | 1 => !![0, 1; 1, 0]
  | 2 => !![0, -Complex.I; Complex.I, 0]
  | 3 => !![1, 0; 0, -1]

/-- Two-qubit unsigned Pauli matrices `P_a ⊗ P_b` on `ℂ^4`. -/
def pauli2Q (a b : Fin 4) : Matrix (Fin 4) (Fin 4) ℂ :=
  fun x y =>
    pauli1Q a ⟨x.val / 2, by omega⟩ ⟨y.val / 2, by omega⟩ *
    pauli1Q b ⟨x.val % 2, by omega⟩ ⟨y.val % 2, by omega⟩

/-- A `4 × 4` unitary matrix `U` is a 2-qubit Clifford gate iff it normalizes the 2-qubit
    Pauli group `{±1, ±i} · {I, X, Y, Z}^{⊗2}`. -/
def IsClifford2Qubit (U : Matrix (Fin 4) (Fin 4) ℂ) : Prop :=
  U.conjTranspose * U = 1 ∧
  ∀ a b : Fin 4, ∃ (k : Fin 4) (a' b' : Fin 4),
    U * pauli2Q a b * U.conjTranspose = (Complex.I ^ k.val) • pauli2Q a' b'

/-- A valid 2-qubit Clifford layer on `n` qubits. -/
def IsValidCliffordLayer (n : ℕ) (L : List (Fin n × Fin n × Matrix (Fin 4) (Fin 4) ℂ)) : Prop :=
  IsValid2QubitLayer n L ∧ ∀ g ∈ L, IsClifford2Qubit g.2.2

/-- An `(n + a)`-qubit pure stabilizer state: output of a finite-depth 2-qubit Clifford circuit
    on `|0^{n+a}⟩`. -/
def IsStabilizerState (n a : ℕ) (ψ : Fin (2 ^ (n + a)) → ℂ) : Prop :=
  ∃ circ : List (List (Fin (n + a) × Fin (n + a) × Matrix (Fin 4) (Fin 4) ℂ)),
    (∀ L ∈ circ, IsValidCliffordLayer (n + a) L) ∧
    ψ = evalCircuitState (n + a) circ

/-- Stabilizer Log-Depth Synthesis Barrier (Moore–Nilsson / Aaronson–Gottesman / Jiang et al.):
    There exists a universal constant `C_stab > 0` such that every mixed stabilizer state
    (reduced state on `n` system qubits of any `(n + a)`-qubit stabilizer state `ψ`) can be
    reproduced by a valid ancilla-assisted 2-qubit circuit of depth at most `C_stab · log n`. -/
def StabilizerLogDepthBarrier : Prop :=
  ∃ C_stab : ℝ, 0 < C_stab ∧
    ∀ (n a : ℕ), 2 ≤ n →
      ∀ (ψ : Fin (2 ^ (n + a)) → ℂ), IsStabilizerState n a ψ →
        ∃ (a' : ℕ) (circ : List (List (Fin (n + a') × Fin (n + a') × Matrix (Fin 4) (Fin 4) ℂ))),
          (∀ L ∈ circ, IsValid2QubitLayer (n + a') L) ∧
          (circ.length : ℝ) ≤ C_stab * Real.log (n : ℝ) ∧
          ∀ (A : Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ),
            ancillaQuadForm n a' A (evalCircuitState (n + a') circ) =
              ancillaQuadForm n a A ψ

/-- No Low-Energy Stabilizer States v2 (`NLStabV2`):
    There exist universal constants `q, g : ℕ` and `ε > 0` such that for arbitrarily large `n`,
    there exists a frustration-free `(q, g)`-bounded-degree local projector Hamiltonian `P` on `n`
    qubits such that EVERY ancilla-assisted stabilizer state has energy strictly above `ε · m`. -/
def NLStabV2 : Prop :=
  ∃ (q g : ℕ) (ε : ℝ), 0 < ε ∧
    ∀ (N₀ : ℕ), ∃ (n m : ℕ), max N₀ 2 ≤ n ∧ 1 ≤ m ∧
      ∃ (P : Fin m → Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ),
        IsFrustrationFree (2 ^ n) m P ∧
        IsBoundedDegreeLocal n m q g P ∧
        ∀ (a : ℕ) (ψ : Fin (2 ^ (n + a)) → ℂ),
          IsStabilizerState n a ψ →
          ε * (m : ℝ) <
            (ancillaQuadForm n a (localProjectorHam (2 ^ n) m P) ψ).re

/-- A Hamiltonian `P` admits a `O(log n)`-depth low-energy decoder into a target state predicate
    `Target` (e.g., exact ground space or code subspace) if every low-energy circuit state `circ`
    can be padded with `b` ancillas and followed by a valid decoder circuit `dec` of depth
    `≤ c_dec · log n` landing in `Target`. -/
def HasLogDepthLowEnergyDecoder (n m : ℕ)
    (P : Fin m → Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ)
    (Target : ∀ a' : ℕ, (Fin (2 ^ (n + a')) → ℂ) → Prop)
    (ε c_dec : ℝ) : Prop :=
  ∀ (a : ℕ) (circ : List (List (Fin (n + a) × Fin (n + a) × Matrix (Fin 4) (Fin 4) ℂ))),
    (∀ L ∈ circ, IsValid2QubitLayer (n + a) L) →
    (ancillaQuadForm n a (localProjectorHam (2 ^ n) m P)
      (evalCircuitState (n + a) circ)).re ≤ ε * (m : ℝ) →
    ∃ (b : ℕ) (dec : List (List (Fin (n + a + b) × Fin (n + a + b) × Matrix (Fin 4) (Fin 4) ℂ))),
      (∀ L ∈ dec, IsValid2QubitLayer (n + a + b) L) ∧
      (dec.length : ℝ) ≤ c_dec * Real.log (n : ℝ) ∧
      Target (a + b) (evalCircuitState (n + (a + b)) (Nat.add_assoc n a b ▸ (padCircuit (n + a) b circ ++ dec)))

/-- A target family of subspaces `Target` requires circuit depth at least `c_sub · f n` for every
    ancilla-assisted 2-qubit circuit state landing in `Target`. -/
def ExistsHighDepthSubspace (n : ℕ) (f : ℕ → ℝ) (c_sub : ℝ)
    (Target : ∀ a : ℕ, (Fin (2 ^ (n + a)) → ℂ) → Prop) : Prop :=
  ∀ (a : ℕ) (circ : List (List (Fin (n + a) × Fin (n + a) × Matrix (Fin 4) (Fin 4) ℂ))),
    (∀ L ∈ circ, IsValid2QubitLayer (n + a) L) →
    Target a (evalCircuitState (n + a) circ) →
    c_sub * f n ≤ (circ.length : ℝ)

#guard (joinIdx 2 1 ⟨3, by decide⟩ ⟨1, by decide⟩).val = 7
#guard qubitHammingDist 2 ⟨0, by decide⟩ ⟨3, by decide⟩ = 2
#guard qubitHammingDist 2 ⟨1, by decide⟩ ⟨3, by decide⟩ = 1
#guard hammingWeight 3 ⟨5, by decide⟩ = 2
#guard setHammingDist 2 {⟨0, by decide⟩} {⟨3, by decide⟩} = 2
#guard checkParity 2 {0, 1} ⟨3, by decide⟩ = 0
#guard checkParity 2 {0, 1} ⟨1, by decide⟩ = 1
