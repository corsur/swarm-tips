-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Smale.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-smale-1-bounded-complex-variety-finite.lean`:
    the affine variety `V(X₀, X₁) = {0} ⊆ ℂ²` is bounded (`R = 0`) and finite. -/
theorem nonvacuous_chain_smale_1_bounded_complex_variety_finite :
    ∃ (d : ℕ) (S : Set (MvPolynomial (Fin d) ℂ)),
      (∃ R : ℝ, ∀ z : Fin d → ℂ, (∀ f ∈ S, MvPolynomial.eval z f = 0) → ∀ k : Fin d, ‖z k‖ ≤ R) ∧
      Set.Finite {z : Fin d → ℂ | ∀ f ∈ S, MvPolynomial.eval z f = 0} := by
  refine ⟨2, {MvPolynomial.X 0, MvPolynomial.X 1}, ⟨0, ?_⟩, ?_⟩
  · intro z hz k
    have h0 : z 0 = 0 := by simpa using hz (MvPolynomial.X 0) (by simp)
    have h1 : z 1 = 0 := by simpa using hz (MvPolynomial.X 1) (by simp)
    fin_cases k
    · simp [h0]
    · simp [h1]
  · have hsub : {z : Fin 2 → ℂ | ∀ f ∈ ({MvPolynomial.X 0, MvPolynomial.X 1} :
        Set (MvPolynomial (Fin 2) ℂ)), MvPolynomial.eval z f = 0} ⊆ {0} := by
      intro z hz
      simp only [Set.mem_singleton_iff]
      funext k
      fin_cases k
      · simpa using hz (MvPolynomial.X 0) (by simp)
      · simpa using hz (MvPolynomial.X 1) (by simp)
    exact (Set.finite_singleton (0 : Fin 2 → ℂ)).subset hsub
