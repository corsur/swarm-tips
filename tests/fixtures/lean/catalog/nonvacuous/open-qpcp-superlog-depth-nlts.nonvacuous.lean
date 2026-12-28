-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Finset.Basic
import Mathlib.Data.Complex.Basic
import Mathlib.Data.Matrix.Basic
import Mathlib.Analysis.SpecialFunctions.Log.Basic
import Mathlib.Algebra.BigOperators.Group.Finset.Basic
import Mathlib.Algebra.BigOperators.Fin
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.QuantumInfo.Defs.V1

private def qubitBit (n : ℕ) (x : Fin (2 ^ n)) (j : Fin n) : ℕ :=
  (x.val / (2 ^ j.val)) % 2

private def twoQubitIdx (n : ℕ) (a b : Fin n) (x : Fin (2 ^ n)) : Fin 4 :=
  ⟨2 * qubitBit n x a + qubitBit n x b, by
    have ha : qubitBit n x a < 2 := Nat.mod_lt _ (by decide)
    have hb : qubitBit n x b < 2 := Nat.mod_lt _ (by decide)
    omega⟩

private def lift2Qubit (n : ℕ) (a b : Fin n) (U : Matrix (Fin 4) (Fin 4) ℂ) :
    Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ :=
  fun x y =>
    if (List.finRange n).all (fun j => j == a || j == b || qubitBit n x j == qubitBit n y j) then
      U (twoQubitIdx n a b x) (twoQubitIdx n a b y)
    else
      0

private def eval2QubitLayer (n : ℕ) (L : List (Fin n × Fin n × Matrix (Fin 4) (Fin 4) ℂ)) :
    Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ :=
  L.foldl (fun acc g => acc * lift2Qubit n g.1 g.2.1 g.2.2) 1

private def basisZeroState (n : ℕ) : Fin (2 ^ n) → ℂ :=
  fun x => if x.val = 0 then 1 else 0

private def evalCircuitState (n : ℕ)
    (circ : List (List (Fin n × Fin n × Matrix (Fin 4) (Fin 4) ℂ))) : Fin (2 ^ n) → ℂ :=
  circ.foldl (fun ψ L => Matrix.mulVec (eval2QubitLayer n L) ψ) (basisZeroState n)

private def IsQLocalOperator (n q : ℕ) (P : Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ) : Prop :=
  ∃ S : Finset (Fin n), S.card ≤ q ∧
    (∀ x y : Fin (2 ^ n), (∃ j : Fin n, j ∉ S ∧ qubitBit n x j ≠ qubitBit n y j) → P x y = 0) ∧
    (∀ x y x' y' : Fin (2 ^ n),
      (∀ j ∈ S, qubitBit n x j = qubitBit n x' j ∧ qubitBit n y j = qubitBit n y' j) →
      (∀ j : Fin n, j ∉ S → qubitBit n x j = qubitBit n y j ∧ qubitBit n x' j = qubitBit n y' j) →
      P x y = P x' y')

/-- Explicit 1-local projector `P₀ = |1⟩⟨1| ⊗ I` acting on qubit `0` of a `2`-qubit register. -/
private def projQ0 : Matrix (Fin (2 ^ 2)) (Fin (2 ^ 2)) ℂ :=
  fun x y => if x = y ∧ qubitBit 2 x 0 = 1 then 1 else 0

private def hamFamily : Fin 1 → Matrix (Fin (2 ^ 2)) (Fin (2 ^ 2)) ℂ :=
  fun _ => projQ0

/-- Machine-checked non-vacuity witness for `open-qpcp-superlog-depth-nlts.lean`:
    exhibits the explicit frustration-free 1-local projector Hamiltonian `P₀ = |1⟩⟨1| ⊗ I` on
    `n = 2` qubits, proving `IsFrustrationFree`, `IsQLocalOperator 2 1`, zero commutator degree,
    and zero energy on the empty-circuit state `evalCircuitState 2 [] = |00⟩`. -/
theorem nonvacuous_qpcp_superlog_depth_nlts :
    IsFrustrationFree (2 ^ 2) 1 hamFamily ∧
    (∀ i : Fin 1, IsQLocalOperator 2 1 (hamFamily i)) ∧
    (∀ i : Fin 1, (Finset.univ.filter (fun j : Fin 1 =>
      hamFamily i * hamFamily j ≠ hamFamily j * hamFamily i)).card = 0) ∧
    (matQuadForm (2 ^ 2) (localProjectorHam (2 ^ 2) 1 hamFamily)
      (evalCircuitState 2 [])).re = 0 := by
  have hmul_zero : Matrix.mulVec projQ0 (basisZeroState 2) = 0 := by
    funext x
    simp only [Matrix.mulVec, dotProduct, Pi.zero_apply]
    refine Finset.sum_eq_zero fun y _ => ?_
    fin_cases x <;> fin_cases y <;> simp [projQ0, basisZeroState, qubitBit]
  refine ⟨⟨?_, ?_⟩, ?_, ?_, ?_⟩
  · intro i
    fin_cases i
    constructor
    · ext x y
      fin_cases x <;> fin_cases y <;> simp [hamFamily, projQ0, Matrix.conjTranspose_apply, qubitBit]
    · ext x y
      simp only [hamFamily, Matrix.mul_apply]
      rw [Finset.sum_eq_single x]
      · fin_cases x <;> fin_cases y <;> simp [projQ0, qubitBit]
      · intro b _ hbx
        simp [projQ0, Ne.symm hbx]
      · intro hx
        exact absurd (Finset.mem_univ x) hx
  · refine ⟨basisZeroState 2, ?_, ?_⟩
    · intro h0
      have hz := congrFun h0 ⟨0, by decide⟩
      simp [basisZeroState] at hz
    · intro i
      fin_cases i
      exact hmul_zero
  · intro i
    fin_cases i
    refine ⟨{(0 : Fin 2)}, by decide, ?_, ?_⟩
    · intro x y ⟨j, hj, hne⟩
      have hxy : x ≠ y := by
        intro heq
        subst heq
        exact hne rfl
      simp [hamFamily, projQ0, hxy]
    · intro x y x' y' hS hSc
      have h0 := hS 0 (by simp)
      have h1 := hSc 1 (by simp)
      have hbitEq : ∀ a b : Fin (2 ^ 2),
          a = b ↔ qubitBit 2 a 0 = qubitBit 2 b 0 ∧ qubitBit 2 a 1 = qubitBit 2 b 1 := by
        intro a b
        fin_cases a <;> fin_cases b <;> decide
      have hxy_iff : x = y ↔ x' = y' := by
        rw [hbitEq x y, hbitEq x' y']
        constructor
        · intro ⟨hb0, _⟩
          exact ⟨h0.1.symm.trans (hb0.trans h0.2), h1.2⟩
        · intro ⟨hb0, _⟩
          exact ⟨h0.1.trans (hb0.trans h0.2.symm), h1.1⟩
      simp only [hamFamily, projQ0, hxy_iff, h0.1]
  · intro i
    fin_cases i
    simp [Finset.filter_eq_empty_iff]
  · have heval : evalCircuitState 2 [] = basisZeroState 2 := rfl
    have hham : localProjectorHam (2 ^ 2) 1 hamFamily = projQ0 := by
      simp [localProjectorHam, hamFamily]
    rw [heval, hham]
    simp [matQuadForm, hmul_zero]
