-- SPDX-License-Identifier: Apache-2.0
import Mathlib.LinearAlgebra.UnitaryGroup
import Mathlib.LinearAlgebra.Matrix.Trace
import Mathlib.Analysis.CStarAlgebra.Matrix
import Mathlib.MeasureTheory.Measure.Haar.Basic
import Mathlib.MeasureTheory.Integral.Bochner.Basic
import Mathlib.MeasureTheory.Integral.Bochner.Set
import Mathlib.Analysis.SpecialFunctions.ExpDeriv
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.Group
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.NormNum

private abbrev SU2 := Matrix.specialUnitaryGroup (Fin 2) ℂ
private abbrev Lat4 (L : ℕ) := Fin L × Fin L × Fin L × Fin L
private abbrev GaugeField4 (L : ℕ) := Lat4 L × Fin 4 → SU2

private theorem su2_isTopologicalGroup : IsTopologicalGroup SU2 :=
  { toContinuousMul := ⟨continuous_induced_rng.2
      (continuous_mul.comp ((continuous_subtype_val.comp continuous_fst).prodMk
        (continuous_subtype_val.comp continuous_snd)))⟩
    toContinuousInv := ⟨continuous_induced_rng.2 (continuous_star.comp continuous_subtype_val)⟩ }

private theorem su2_compactSpace : CompactSpace SU2 := by
  have hclosed : IsClosed (Matrix.specialUnitaryGroup (Fin 2) ℂ : Set (Matrix (Fin 2) (Fin 2) ℂ)) := by
    have h1 : IsClosed {A : Matrix (Fin 2) (Fin 2) ℂ | A * star A = 1} :=
      isClosed_eq (continuous_id.mul continuous_star) continuous_const
    have h2 : IsClosed {A : Matrix (Fin 2) (Fin 2) ℂ | A.det = 1} :=
      isClosed_eq continuous_id.matrix_det continuous_const
    convert h1.inter h2 using 1
    ext A
    simp only [SetLike.mem_coe, Matrix.mem_specialUnitaryGroup_iff, Matrix.mem_unitaryGroup_iff,
      Set.mem_inter_iff, Set.mem_ofPred_eq]
  have hbox : IsCompact
      (Set.univ.pi (fun _ : Fin 2 => Set.univ.pi (fun _ : Fin 2 => Metric.closedBall (0 : ℂ) 1)) :
        Set (Matrix (Fin 2) (Fin 2) ℂ)) :=
    isCompact_univ_pi fun _ => isCompact_univ_pi fun _ => isCompact_closedBall (0 : ℂ) 1
  have hsub : (Matrix.specialUnitaryGroup (Fin 2) ℂ : Set (Matrix (Fin 2) (Fin 2) ℂ)) ⊆
      Set.univ.pi (fun _ : Fin 2 => Set.univ.pi (fun _ : Fin 2 => Metric.closedBall (0 : ℂ) 1)) := by
    intro A hA i _ j _
    rw [Metric.mem_closedBall, dist_zero_right]
    exact entry_norm_bound_of_unitary hA.1 i j
  exact isCompact_iff_compactSpace.mp (hbox.of_isClosed_subset hclosed hsub)

private theorem gaugeField4_isTopologicalGroup (L : ℕ) : IsTopologicalGroup (GaugeField4 L) :=
  @Pi.topologicalGroup _ _ _ _ (fun _ => su2_isTopologicalGroup)

private theorem gaugeField4_compactSpace (L : ℕ) : CompactSpace (GaugeField4 L) :=
  @Pi.compactSpace _ _ _ (fun _ => su2_compactSpace)

private noncomputable def gaugeField4Haar (L : ℕ) :
    @MeasureTheory.Measure (GaugeField4 L) (borel (GaugeField4 L)) :=
  @MeasureTheory.Measure.haarMeasure (GaugeField4 L) _ _
    (gaugeField4_isTopologicalGroup L)
    (borel (GaugeField4 L))
    (@BorelSpace.mk (GaugeField4 L) _ (borel (GaugeField4 L)) rfl)
    { carrier := Set.univ
      isCompact' := (gaugeField4_compactSpace L).isCompact_univ
      interior_nonempty' := by
        rw [interior_univ]
        exact Set.univ_nonempty }

private def shiftLat4 (L : ℕ) (x : Lat4 L) (μ : Fin 4) : Lat4 L :=
  have hL : 0 < L := Nat.lt_of_le_of_lt (Nat.zero_le _) x.1.isLt
  match μ.val with
  | 0 => (⟨(x.1.val + 1) % L, Nat.mod_lt _ hL⟩, x.2.1, x.2.2.1, x.2.2.2)
  | 1 => (x.1, ⟨(x.2.1.val + 1) % L, Nat.mod_lt _ hL⟩, x.2.2.1, x.2.2.2)
  | 2 => (x.1, x.2.1, ⟨(x.2.2.1.val + 1) % L, Nat.mod_lt _ hL⟩, x.2.2.2)
  | _ => (x.1, x.2.1, x.2.2.1, ⟨(x.2.2.2.val + 1) % L, Nat.mod_lt _ hL⟩)

private def torusDist1D (L a b : ℕ) : ℕ :=
  min ((a + L - b) % L) ((b + L - a) % L)

private def torusDist4 (L : ℕ) (x y : Lat4 L) : ℕ :=
  torusDist1D L x.1.val y.1.val +
  torusDist1D L x.2.1.val y.2.1.val +
  torusDist1D L x.2.2.1.val y.2.2.1.val +
  torusDist1D L x.2.2.2.val y.2.2.2.val

private def plaqHolonomy (L : ℕ) (U : GaugeField4 L) (x : Lat4 L) (μ ν : Fin 4) : SU2 :=
  U (x, μ) * U (shiftLat4 L x μ, ν) * (U (shiftLat4 L x ν, μ))⁻¹ * (U (x, ν))⁻¹

private noncomputable def plaqObs (L : ℕ) (U : GaugeField4 L) (x : Lat4 L) (μ ν : Fin 4) : ℝ :=
  (Matrix.trace (plaqHolonomy L U x μ ν).1).re / 2

private noncomputable def wilsonAction (L : ℕ) (U : GaugeField4 L) : ℝ :=
  Finset.sum Finset.univ (fun x : Lat4 L =>
    Finset.sum Finset.univ (fun μ : Fin 4 =>
      Finset.sum Finset.univ (fun ν : Fin 4 =>
        if μ.val < ν.val then 1 - plaqObs L U x μ ν else 0)))

private noncomputable def wilsonZ (L : ℕ) (β : ℝ) : ℝ :=
  @MeasureTheory.integral (GaugeField4 L) ℝ _ _ (borel (GaugeField4 L))
    (gaugeField4Haar L) (fun U => Real.exp (-β * wilsonAction L U))

private lemma shiftLat4_comm (L : ℕ) (x : Lat4 L) (μ ν : Fin 4) :
    shiftLat4 L (shiftLat4 L x μ) ν = shiftLat4 L (shiftLat4 L x ν) μ := by
  fin_cases μ <;> fin_cases ν <;> rfl

private lemma plaqObs_gauge_invariant (L : ℕ) (U : GaugeField4 L) (g : Lat4 L → SU2)
    (x : Lat4 L) (μ ν : Fin 4) :
    plaqObs L (fun e => g e.1 * U e * (g (shiftLat4 L e.1 e.2))⁻¹) x μ ν =
      plaqObs L U x μ ν := by
  unfold plaqObs plaqHolonomy
  have hcomm := shiftLat4_comm L x μ ν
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
  have hcoe : (g x * H * (g x)⁻¹).1 = (g x).1 * (H.1 * ((g x)⁻¹).1) := by
    simp [mul_assoc]
  rw [hcoe, Matrix.trace_mul_comm, mul_assoc]
  have hinv : ((g x)⁻¹).1 * (g x).1 = 1 := by
    change ((g x)⁻¹ * g x).1 = (1 : SU2).1
    rw [inv_mul_cancel]
  rw [hinv, mul_one]

private lemma wilsonZ_pos (L : ℕ) (β : ℝ) : 0 < wilsonZ L β := by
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
      Real.exp (-β * wilsonAction L U₀) := by
    simp
  linarith [Real.exp_pos (-β * wilsonAction L U₀)]

/-- Machine-checked non-vacuity witness for `open-ym-su2-uniform-mass-gap.lean`:
    verifies (1) trivial gauge field has unit plaquette trace `plaqObs = 1` and zero Wilson action,
    (2) exact local `SU(2)` gauge invariance of `plaqObs` for all `L, U, g, x, μ, ν`,
    (3) torus distance `torusDist4 4 (0,0,0,0) (2,0,0,0) = 2`, and
    (4) strict positivity of the partition function `0 < wilsonZ 4 1` (so Gibbs expectations are
    well-defined with no division-by-zero degeneracy). -/
theorem nonvacuous_ym_su2_uniform_mass_gap :
    (∀ (x : Lat4 4) (μ ν : Fin 4), plaqObs 4 (fun _ => 1) x μ ν = 1) ∧
    wilsonAction 4 (fun _ => 1) = 0 ∧
    (∀ (L : ℕ) (U : GaugeField4 L) (g : Lat4 L → SU2) (x : Lat4 L) (μ ν : Fin 4),
      plaqObs L (fun e => g e.1 * U e * (g (shiftLat4 L e.1 e.2))⁻¹) x μ ν =
        plaqObs L U x μ ν) ∧
    torusDist4 4 (0, 0, 0, 0) (2, 0, 0, 0) = 2 ∧
    0 < wilsonZ 4 1 := by
  refine ⟨?_, ?_, plaqObs_gauge_invariant, ?_, wilsonZ_pos 4 1⟩
  · intro x μ ν
    simp [plaqObs, plaqHolonomy, Matrix.trace_one]
  · simp [wilsonAction, plaqObs, plaqHolonomy, Matrix.trace_one]
  · decide
