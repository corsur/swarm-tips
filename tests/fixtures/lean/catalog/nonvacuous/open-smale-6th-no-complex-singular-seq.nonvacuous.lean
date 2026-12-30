-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Smale.Defs.V1

/-- Machine-checked non-vacuity witness for `open-smale-6th-no-complex-singular-seq.lean`:
    equal positive masses `m_i = 1` satisfy `∀ i, 0 < m i`, the Albouy–Kaloshin polynomial
    system `akPolys6 m` is nonempty, and the zero vector is excluded by the reciprocal-distance
    constraint `r_{01} s_{01} - 1 = 0`. -/
theorem nonvacuous_open_smale_6th_no_complex_singular_seq :
    ∃ (m : Fin 6 → ℝ),
      (∀ i : Fin 6, 0 < m i) ∧
      (akPolys6 m).Nonempty ∧
      ¬ IsComplexAKCC6 m (fun _ => 0) := by
  refine ⟨fun _ => 1, fun _ => one_pos, ?_, ?_⟩
  · refine ⟨MvPolynomial.X (akPosIdx 1 1) - MvPolynomial.X (akPosIdx 0 1), ?_⟩
    simp [akPolys6]
  · intro hzero
    have hmem : MvPolynomial.X (akDistIdx 0 1) * MvPolynomial.X (akInvIdx 0 1) - (1 : MvPolynomial (Fin 84) ℂ) ∈
        akPolys6 (fun _ : Fin 6 => (1 : ℝ)) := by
      left; right
      refine ⟨0, 1, ?_⟩
      simp
    have hev := hzero _ hmem
    simp at hev
