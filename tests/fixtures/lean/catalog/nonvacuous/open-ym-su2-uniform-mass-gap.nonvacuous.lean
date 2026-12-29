-- SPDX-License-Identifier: Apache-2.0
import Mathlib.MeasureTheory.Integral.Bochner.Set
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.Group
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.YangMills.Defs.V1

private lemma shiftLat4_commW (L : ℕ) (x : Lat4 L) (μ ν : Fin 4) :
    shiftLat4 L (shiftLat4 L x μ) ν = shiftLat4 L (shiftLat4 L x ν) μ := by
  fin_cases μ <;> fin_cases ν <;> rfl

private lemma plaqObs_gauge_invariantW (L : ℕ) (U : GaugeField4 L) (g : Lat4 L → SU2)
    (x : Lat4 L) (μ ν : Fin 4) :
    plaqObs L (fun e => g e.1 * U e * (g (shiftLat4 L e.1 e.2))⁻¹) x μ ν =
      plaqObs L U x μ ν := by
  unfold plaqObs plaqHolonomy
  have hcomm := shiftLat4_commW L x μ ν
  have hmul :
      (g x * U (x, μ) * (g (shiftLat4 L x μ))⁻¹) *
        (g (shiftLat4 L x μ) * U (shiftLat4 L x μ, ν) * (g (shiftLat4 L (shiftLat4 L x μ) ν))⁻¹) *
        (g (shiftLat4 L x ν) * U (shiftLat4 L x ν, μ) * (g (shiftLat4 L (shiftLat4 L x ν) μ))⁻¹)⁻¹ *
        (g x * U (x, ν) * (g (shiftLat4 L x ν))⁻¹)⁻¹ =
      g x * (U (x, μ) * U (shiftLat4 L x μ, ν) * (U (shiftLat4 L x ν, μ))⁻¹ * (U (x, ν))⁻¹) * (g x)⁻¹ := by
    rw [hcomm]
    group
  rw [hmul]
  set H : SU2 := U (x, μ) * U (shiftLat4 L x μ, ν) * (U (shiftLat4 L x ν, μ))⁻¹ * (U (x, ν))⁻¹
  have hcoe : (g x * H * (g x)⁻¹).1 = (g x).1 * (H.1 * ((g x)⁻¹).1) := by simp [mul_assoc]
  rw [hcoe, Matrix.trace_mul_comm, mul_assoc]
  have hinv : ((g x)⁻¹).1 * (g x).1 = 1 := by
    change ((g x)⁻¹ * g x).1 = (1 : SU2).1
    rw [inv_mul_cancel]
  rw [hinv, mul_one]

private lemma wilsonZ_posW (L : ℕ) (β : ℝ) : 0 < wilsonZ L β := by
  let _ : IsTopologicalGroup (GaugeField4 L) := gaugeField4_isTopologicalGroup L
  let _ : CompactSpace (GaugeField4 L) := gaugeField4_compactSpace L
  let _ : MeasurableSpace (GaugeField4 L) := borel (GaugeField4 L)
  let _ : BorelSpace (GaugeField4 L) := ⟨rfl⟩
  let _ : IsTopologicalGroup SU2 := su2_isTopologicalGroup
  have hprob : MeasureTheory.IsProbabilityMeasure (gaugeField4Haar L) := by
    refine ⟨?_⟩
    unfold gaugeField4Haar
    exact MeasureTheory.Measure.haarMeasure_self
  have hcont_plaq : ∀ x μ ν, Continuous (fun U : GaugeField4 L => plaqObs L U x μ ν) := by
    intro x μ ν
    unfold plaqObs plaqHolonomy
    refine (Complex.continuous_re.comp ?_).div_const 2
    have hhol : Continuous (fun U : GaugeField4 L =>
        (U (x, μ) * U (shiftLat4 L x μ, ν) * (U (shiftLat4 L x ν, μ))⁻¹ * (U (x, ν))⁻¹).1) :=
      continuous_subtype_val.comp
        ((((continuous_apply (x, μ)).mul (continuous_apply (shiftLat4 L x μ, ν))).mul
          (continuous_apply (shiftLat4 L x ν, μ)).inv).mul (continuous_apply (x, ν)).inv)
    have htr : Continuous (fun M : Matrix (Fin 2) (Fin 2) ℂ => Matrix.trace M) :=
      continuous_finsetSum _ fun i _ => (continuous_apply i).comp (continuous_apply i)
    exact htr.comp hhol
  have hcont_S : Continuous (fun U : GaugeField4 L => wilsonAction L U) := by
    unfold wilsonAction
    refine continuous_finsetSum _ fun x _ =>
      continuous_finsetSum _ fun μ _ =>
        continuous_finsetSum _ fun ν _ => ?_
    split_ifs
    · exact continuous_const.sub (hcont_plaq x μ ν)
    · exact continuous_const
  have hcont_f : Continuous (fun U : GaugeField4 L => Real.exp (-β * wilsonAction L U)) :=
    Real.continuous_exp.comp (continuous_const.mul hcont_S)
  have hint_f : MeasureTheory.Integrable (fun U : GaugeField4 L => Real.exp (-β * wilsonAction L U))
      (gaugeField4Haar L) := hcont_f.integrable_of_hasCompactSupport (HasCompactSupport.of_compactSpace _)
  obtain ⟨U₀, _, hmin⟩ := isCompact_univ.exists_isMinOn Set.univ_nonempty hcont_f.continuousOn
  have hconst_int : MeasureTheory.Integrable
      (fun _ : GaugeField4 L => Real.exp (-β * wilsonAction L U₀)) (gaugeField4Haar L) :=
    MeasureTheory.integrable_const _
  have hle : (∫ _ : GaugeField4 L, Real.exp (-β * wilsonAction L U₀) ∂gaugeField4Haar L) ≤
      wilsonZ L β :=
    MeasureTheory.integral_mono hconst_int hint_f (fun U => hmin (Set.mem_univ U))
  have heq : (∫ _ : GaugeField4 L, Real.exp (-β * wilsonAction L U₀) ∂gaugeField4Haar L) =
      Real.exp (-β * wilsonAction L U₀) := by simp
  linarith [Real.exp_pos (-β * wilsonAction L U₀)]

/-- Machine-checked non-vacuity witness for `open-ym-su2-uniform-mass-gap.lean`
    (consolidated onto `SwarmProofs.Chains.YangMills.Defs.V1`). -/
theorem nonvacuous_ym_su2_uniform_mass_gap :
    (∀ (x : Lat4 4) (μ ν : Fin 4), plaqObs 4 (fun _ => 1) x μ ν = 1) ∧
    wilsonAction 4 (fun _ => 1) = 0 ∧
    (∀ (L : ℕ) (U : GaugeField4 L) (g : Lat4 L → SU2) (x : Lat4 L) (μ ν : Fin 4),
      plaqObs L (fun e => g e.1 * U e * (g (shiftLat4 L e.1 e.2))⁻¹) x μ ν =
        plaqObs L U x μ ν) ∧
    torusDist4 4 (0, 0, 0, 0) (2, 0, 0, 0) = 2 ∧
    0 < wilsonZ 4 1 := by
  refine ⟨?_, ?_, plaqObs_gauge_invariantW, by decide, wilsonZ_posW 4 1⟩
  · intro x μ ν; simp [plaqObs, plaqHolonomy, Matrix.trace_one]
  · simp [wilsonAction, plaqObs, plaqHolonomy, Matrix.trace_one]
