-- SPDX-License-Identifier: Apache-2.0
import Mathlib.LinearAlgebra.UnitaryGroup
import Mathlib.LinearAlgebra.Matrix.Trace
import Mathlib.Analysis.CStarAlgebra.Matrix
import Mathlib.MeasureTheory.Measure.Haar.Basic
import Mathlib.MeasureTheory.Integral.Bochner.Basic
import Mathlib.Analysis.SpecialFunctions.ExpDeriv
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.NormNum

/-!
# Master Reduction Verification: 4D SU(2) Wilson Lattice Yang–Mills Mass Gap Hierarchy

Zero-`sorry` Lean 4 kernel verification linking the 3-level 4D `SU(2)` Wilson lattice Yang–Mills
uniform mass gap hierarchy:
1. `YMUniformGap` (`open-ym-su2-uniform-mass-gap.lean`):
   uniform volume-independent exponential decay of connected plaquette–plaquette correlations for
   every inverse coupling `β > 0`.
2. `YMWeakCouplingGap` (`open-ym-sub-su2-weak-coupling-gap.lean`):
   uniform exponential decay across the weak-coupling regime `4 ≤ β` (beyond Osterwalder–Seiler
   strong-coupling cluster expansion).
3. `YMBeta10Gap` (`open-ym-sub-su2-beta10-uniform-gap.lean`):
   uniform exponential decay at the concrete weak-coupling slice `β = 10`.

Proves both forward reductions (`YMUniformGap → YMWeakCouplingGap → YMBeta10Gap`) and their
contrapositives (`¬ YMBeta10Gap → ¬ YMWeakCouplingGap → ¬ YMUniformGap`).
-/

/-- The compact special unitary gauge group `SU(2) = {U ∈ M₂(ℂ) | U U† = I, det U = 1}`. -/
abbrev SU2 := Matrix.specialUnitaryGroup (Fin 2) ℂ

/-- Sites of the 4-dimensional periodic hypercubic lattice `(ℤ / Lℤ)^4`. -/
abbrev Lat4 (L : ℕ) := Fin L × Fin L × Fin L × Fin L

/-- A lattice gauge configuration assigning an `SU(2)` parallel transporter to every directed link. -/
abbrev GaugeField4 (L : ℕ) := Lat4 L × Fin 4 → SU2

/-- `SU(2)` is a topological group under matrix multiplication and conjugate-transpose inversion. -/
theorem su2_isTopologicalGroup : IsTopologicalGroup SU2 :=
  { toContinuousMul := ⟨continuous_induced_rng.2
      (continuous_mul.comp ((continuous_subtype_val.comp continuous_fst).prodMk
        (continuous_subtype_val.comp continuous_snd)))⟩
    toContinuousInv := ⟨continuous_induced_rng.2 (continuous_star.comp continuous_subtype_val)⟩ }

/-- `SU(2)` is compact in the entrywise subspace topology of `M₂(ℂ)`. -/
theorem su2_compactSpace : CompactSpace SU2 := by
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

/-- Product topological group structure on `GaugeField4 L = SU(2)^{4 L^4}`. -/
theorem gaugeField4_isTopologicalGroup (L : ℕ) : IsTopologicalGroup (GaugeField4 L) :=
  @Pi.topologicalGroup _ _ _ _ (fun _ => su2_isTopologicalGroup)

/-- Compactness of the finite-volume lattice gauge configuration space `SU(2)^{4 L^4}`. -/
theorem gaugeField4_compactSpace (L : ℕ) : CompactSpace (GaugeField4 L) :=
  @Pi.compactSpace _ _ _ (fun _ => su2_compactSpace)

/-- Unique normalized Haar probability measure on `GaugeField4 L` (`μ(univ) = 1`). -/
noncomputable def gaugeField4Haar (L : ℕ) :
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

/-- Periodic unit lattice shift `x ↦ x + e_μ (mod L)`. -/
def shiftLat4 (L : ℕ) (x : Lat4 L) (μ : Fin 4) : Lat4 L :=
  have hL : 0 < L := Nat.lt_of_le_of_lt (Nat.zero_le _) x.1.isLt
  match μ.val with
  | 0 => (⟨(x.1.val + 1) % L, Nat.mod_lt _ hL⟩, x.2.1, x.2.2.1, x.2.2.2)
  | 1 => (x.1, ⟨(x.2.1.val + 1) % L, Nat.mod_lt _ hL⟩, x.2.2.1, x.2.2.2)
  | 2 => (x.1, x.2.1, ⟨(x.2.2.1.val + 1) % L, Nat.mod_lt _ hL⟩, x.2.2.2)
  | _ => (x.1, x.2.1, x.2.2.1, ⟨(x.2.2.2.val + 1) % L, Nat.mod_lt _ hL⟩)

/-- Shortest periodic distance on `ℤ / Lℤ`. -/
def torusDist1D (L a b : ℕ) : ℕ :=
  min ((a + L - b) % L) ((b + L - a) % L)

/-- Geodesic `ℓ¹` graph distance on `(ℤ / Lℤ)^4`. -/
def torusDist4 (L : ℕ) (x y : Lat4 L) : ℕ :=
  torusDist1D L x.1.val y.1.val +
  torusDist1D L x.2.1.val y.2.1.val +
  torusDist1D L x.2.2.1.val y.2.2.1.val +
  torusDist1D L x.2.2.2.val y.2.2.2.val

/-- Oriented elementary plaquette holonomy `U_{p(x, μ, ν)} ∈ SU(2)`. -/
def plaqHolonomy (L : ℕ) (U : GaugeField4 L) (x : Lat4 L) (μ ν : Fin 4) : SU2 :=
  U (x, μ) * U (shiftLat4 L x μ, ν) * (U (shiftLat4 L x ν, μ))⁻¹ * (U (x, ν))⁻¹

/-- Gauge-invariant normalized real plaquette trace `(1/2) Re Tr(U_p)`. -/
noncomputable def plaqObs (L : ℕ) (U : GaugeField4 L) (x : Lat4 L) (μ ν : Fin 4) : ℝ :=
  (Matrix.trace (plaqHolonomy L U x μ ν).1).re / 2

/-- 4D `SU(2)` Wilson lattice gauge action. -/
noncomputable def wilsonAction (L : ℕ) (U : GaugeField4 L) : ℝ :=
  Finset.sum Finset.univ (fun x : Lat4 L =>
    Finset.sum Finset.univ (fun μ : Fin 4 =>
      Finset.sum Finset.univ (fun ν : Fin 4 =>
        if μ.val < ν.val then 1 - plaqObs L U x μ ν else 0)))

/-- Finite-volume Wilson partition function `Z_L(β)`. -/
noncomputable def wilsonZ (L : ℕ) (β : ℝ) : ℝ :=
  @MeasureTheory.integral (GaugeField4 L) ℝ _ _ (borel (GaugeField4 L))
    (gaugeField4Haar L) (fun U => Real.exp (-β * wilsonAction L U))

/-- Finite-volume Gibbs expectation `⟨f⟩_{L, β}`. -/
noncomputable def wilsonExpect (L : ℕ) (β : ℝ) (f : GaugeField4 L → ℝ) : ℝ :=
  (@MeasureTheory.integral (GaugeField4 L) ℝ _ _ (borel (GaugeField4 L))
    (gaugeField4Haar L) (fun U => f U * Real.exp (-β * wilsonAction L U))) / wilsonZ L β

/-- Connected two-point correlation function `⟨f; g⟩_{L, β}`. -/
noncomputable def wilsonCov (L : ℕ) (β : ℝ) (f g : GaugeField4 L → ℝ) : ℝ :=
  wilsonExpect L β (fun U => f U * g U) - wilsonExpect L β f * wilsonExpect L β g

/-- Parent statement (`open-ym-su2-uniform-mass-gap.lean`). -/
def YMUniformGap : Prop :=
  ∀ (β : ℝ), 0 < β →
    ∃ (C m : ℝ), 0 < C ∧ 0 < m ∧
      ∀ (L : ℕ), 4 ≤ L →
        ∀ (x y : Lat4 L) (μ ν : Fin 4), μ.val < ν.val →
          |wilsonCov L β (fun U => plaqObs L U x μ ν) (fun U => plaqObs L U y μ ν)| ≤
            C * Real.exp (-m * (torusDist4 L x y : ℝ))

/-- Child L1 statement (`open-ym-sub-su2-weak-coupling-gap.lean`). -/
def YMWeakCouplingGap : Prop :=
  ∀ (β : ℝ), 4 ≤ β →
    ∃ (C m : ℝ), 0 < C ∧ 0 < m ∧
      ∀ (L : ℕ), 4 ≤ L →
        ∀ (x y : Lat4 L) (μ ν : Fin 4), μ.val < ν.val →
          |wilsonCov L β (fun U => plaqObs L U x μ ν) (fun U => plaqObs L U y μ ν)| ≤
            C * Real.exp (-m * (torusDist4 L x y : ℝ))

/-- Child L2 statement (`open-ym-sub-su2-beta10-uniform-gap.lean`). -/
def YMBeta10Gap : Prop :=
  ∃ (C m : ℝ), 0 < C ∧ 0 < m ∧
    ∀ (L : ℕ), 4 ≤ L →
      ∀ (x y : Lat4 L) (μ ν : Fin 4), μ.val < ν.val →
        |wilsonCov L (10 : ℝ) (fun U => plaqObs L U x μ ν) (fun U => plaqObs L U y μ ν)| ≤
          C * Real.exp (-m * (torusDist4 L x y : ℝ))

/-- Master Reduction Theorem for the 4D `SU(2)` Yang–Mills lattice mass gap hierarchy. -/
def statementProp : Prop :=
  (YMUniformGap → YMWeakCouplingGap) ∧
  (YMWeakCouplingGap → YMBeta10Gap) ∧
  (¬ YMBeta10Gap → ¬ YMWeakCouplingGap) ∧
  (¬ YMWeakCouplingGap → ¬ YMUniformGap)

lemma ym_uniform_implies_weak_coupling_aux : YMUniformGap → YMWeakCouplingGap := by
  intro hFull β hβ
  exact hFull β (by linarith)

lemma ym_weak_coupling_implies_beta10_aux : YMWeakCouplingGap → YMBeta10Gap := by
  intro hWeak
  exact hWeak 10 (by norm_num)

theorem proof : statementProp :=
  ⟨ym_uniform_implies_weak_coupling_aux,
   ym_weak_coupling_implies_beta10_aux,
   fun hnot hWeak => hnot (ym_weak_coupling_implies_beta10_aux hWeak),
   fun hnot hFull => hnot (ym_uniform_implies_weak_coupling_aux hFull)⟩

theorem ym_uniform_implies_weak_coupling : YMUniformGap → YMWeakCouplingGap := proof.1

theorem ym_weak_coupling_implies_beta10 : YMWeakCouplingGap → YMBeta10Gap := proof.2.1

theorem ym_not_beta10_implies_not_weak_coupling : ¬ YMBeta10Gap → ¬ YMWeakCouplingGap :=
  proof.2.2.1

theorem ym_not_weak_coupling_implies_not_uniform : ¬ YMWeakCouplingGap → ¬ YMUniformGap :=
  proof.2.2.2
