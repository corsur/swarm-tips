/-
Copyright 2026 Swarm Tips contributors
SPDX-License-Identifier: Apache-2.0
-/

import SwarmProofs.Chains.BoolFourier.Defs.V1
import Mathlib.Analysis.SpecialFunctions.Log.NegMulLog

/-- Fourier Shannon entropy `H(f) = ∑_S -f̂(S)² log(f̂(S)²)` (in nats, via `Real.negMulLog`)
    for a Boolean function `f : (Fin n → Bool) → Bool` encoded as `±1` via `boolSign`. -/
noncomputable def fourierEntropy (n : ℕ) (f : (Fin n → Bool) → Bool) : ℝ :=
  Finset.sum Finset.univ
    (fun S : Finset (Fin n) =>
      Real.negMulLog ((walshFourierCoeff n (fun x => boolSign (f x)) S) ^ 2))

/-- Maximum squared Walsh–Fourier coefficient `max_S f̂(S)²` of a Boolean function `f`. -/
noncomputable def maxFourierSq (n : ℕ) (f : (Fin n → Bool) → Bool) : ℝ :=
  Finset.sup' Finset.univ Finset.univ_nonempty
    (fun S : Finset (Fin n) => (walshFourierCoeff n (fun x => boolSign (f x)) S) ^ 2)

/-- Fourier min-entropy `H_∞(f) = -log(max_S f̂(S)²)` for a Boolean function `f`. -/
noncomputable def fourierMinEntropy (n : ℕ) (f : (Fin n → Bool) → Bool) : ℝ :=
  -Real.log (maxFourierSq n f)

/-- Predicate identifying a single literal leaf `.lit i neg` in an `AC0Formula`. -/
def IsAC0Literal {n : ℕ} : AC0Formula n → Prop
  | .lit _ _ => True
  | _ => False

/-- A Boolean function `f : (Fin n → Bool) → Bool` is computable by a width-`w` DNF if it equals
    an `OR` of `AND`-terms, each containing at most `w` literals. -/
def IsWidthWDNF {n : ℕ} (w : ℕ) (f : (Fin n → Bool) → Bool) : Prop :=
  ∃ terms : List (List (AC0Formula n)),
    (∀ t ∈ terms, t.length ≤ w ∧ ∀ l ∈ t, IsAC0Literal l) ∧
    ∀ x : Fin n → Bool,
      f x = evalAC0 x (.orList (terms.map AC0Formula.andList))

/-- Fourier–Entropy–Influence (FEI) Conjecture (Friedgut–Kalai 1996):
    there exists a universal constant `C > 0` such that `H(f) ≤ C · I(f)` for every Boolean
    function `f : (Fin n → Bool) → Bool`. -/
def BoolFourierFEI : Prop :=
  ∃ C : ℝ, 0 < C ∧
    ∀ (n : ℕ) (f : (Fin n → Bool) → Bool),
      fourierEntropy n f ≤ C * totalInfluence n f

/-- Fourier Concentration Conjecture:
    there exists a universal constant `C > 0` such that for every Boolean `f` and every `ε > 0`,
    there is a Fourier family `ℱ` of size `≤ exp(C · I(f) / ε)` capturing weight `≥ 1 - ε`. -/
def BoolFourierConcentration : Prop :=
  ∃ C : ℝ, 0 < C ∧
    ∀ (n : ℕ) (f : (Fin n → Bool) → Bool) (ε : ℝ), 0 < ε →
      ∃ F : Finset (Finset (Fin n)),
        (F.card : ℝ) ≤ Real.exp (C * totalInfluence n f / ε) ∧
        1 - ε ≤ Finset.sum F
          (fun S => (walshFourierCoeff n (fun x => boolSign (f x)) S) ^ 2)

/-- Fourier Min-Entropy–Influence (FMEI) Conjecture (O'Donnell / Shalev):
    there exists a universal constant `C > 0` such that `H_∞(f) ≤ C · I(f)` for every Boolean
    function `f : (Fin n → Bool) → Bool`. -/
def BoolFourierFMEI : Prop :=
  ∃ C : ℝ, 0 < C ∧
    ∀ (n : ℕ) (f : (Fin n → Bool) → Bool),
      fourierMinEntropy n f ≤ C * totalInfluence n f

/-- Mansour's Conjecture (1994, width-`w` DNF Fourier concentration):
    there exists a universal constant `C > 0` such that for every width-`w` DNF `f` and `ε > 0`,
    there is a Fourier family `ℱ` of size `≤ exp(C · w / ε)` capturing weight `≥ 1 - ε`. -/
def BoolFourierMansour : Prop :=
  ∃ C : ℝ, 0 < C ∧
    ∀ (n w : ℕ) (f : (Fin n → Bool) → Bool) (ε : ℝ),
      IsWidthWDNF w f → 0 < ε →
        ∃ F : Finset (Finset (Fin n)),
          (F.card : ℝ) ≤ Real.exp (C * (w : ℝ) / ε) ∧
          1 - ε ≤ Finset.sum F
            (fun S => (walshFourierCoeff n (fun x => boolSign (f x)) S) ^ 2)

-- Sanity check: 2-bit parity is a width-2 DNF witnessed explicitly by `parity2DNF`.
example : IsWidthWDNF 2 (parityFin 2) := by
  refine ⟨[ [.lit ⟨0, by decide⟩ false, .lit ⟨1, by decide⟩ true],
            [.lit ⟨0, by decide⟩ true, .lit ⟨1, by decide⟩ false] ], ?_, ?_⟩
  · intro t ht
    simp only [List.mem_cons, List.not_mem_nil, or_false] at ht
    rcases ht with rfl | rfl <;> refine ⟨by decide, fun l hl => ?_⟩ <;>
      · simp only [List.mem_cons, List.not_mem_nil, or_false] at hl
        rcases hl with rfl | rfl <;> trivial
  · intro x
    have hfin : ∀ y : Fin 2 → Bool,
        parityFin 2 y = evalAC0 y (.orList (List.map AC0Formula.andList
          ([ [AC0Formula.lit ⟨0, by decide⟩ false, AC0Formula.lit ⟨1, by decide⟩ true],
             [AC0Formula.lit ⟨0, by decide⟩ true, AC0Formula.lit ⟨1, by decide⟩ false] ]))) := by
      decide
    exact hfin x
