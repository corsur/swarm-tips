/- SPDX-License-Identifier: Apache-2.0 -/
import Mathlib
import Zeta23

open scoped BigOperators Matrix

/-- Weil Gram matrix higher-degree moments at critical scale λ = 1.
    For the Gram matrix G of the Weil explicit formula with bandwidth parameter
    P.lam = 1 (matching local mean zero spacing 2π/log T), the fourth trace
    moment tr(G⁴) expands into quadruple products of prime logarithms
    ∑_{p₁,p₂,p₃,p₄} Λ(p₁)Λ(p₂)Λ(p₃)Λ(p₄)/(p₁p₂p₃p₄)^½.

    This statement formalizes the uniform open bound (∃ C ≥ 0 outside ∀ P, T)
    on the off-diagonal quadruple correlation, asserting that the normalized
    empirical trace moments `m₂ = (1 / n) * tr(G²)` and `m₄ = (1 / n) * tr(G⁴)`
    satisfy the Wigner/GUE Gaussian-pairing asymptotic `m₄ = 2 * m₂²` up to
    `O(1 / n)` relative error (on par with Montgomery's 4-point correlation
    conjecture). -/
def statementProp : Prop :=
  ∃ (C : ℝ), 0 ≤ C ∧
    ∀ (P : Zeta23.Params) (_hValid : P.Valid) (_hLam : P.lam = 1)
      (T : ℝ) (_hT : 2 * Real.pi * Real.exp (8 * P.w) ≤ T),
      let n := P.d T
      let G : Matrix (Fin n) (Fin n) ℝ := fun i j => P.Gentry T (i.val : ℤ) (j.val : ℤ)
      let m2 : ℝ := (1 / (n : ℝ)) * Matrix.trace (G ^ 2)
      let m4 : ℝ := (1 / (n : ℝ)) * Matrix.trace (G ^ 4)
      |m4 - 2 * m2 ^ 2| ≤ C * (1 / (n : ℝ)) * m2 ^ 2
