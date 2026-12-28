-- @lean-policy: 4
import Mathlib.LinearAlgebra.UnitaryGroup
import Mathlib.LinearAlgebra.Matrix.Trace
import Mathlib.Analysis.CStarAlgebra.Matrix
import Mathlib.MeasureTheory.Measure.Haar.Basic
import Mathlib.MeasureTheory.Integral.Bochner.Basic
import Mathlib.Analysis.SpecialFunctions.ExpDeriv

/-!
# Millennium Frontier (Yang–Mills Mass Gap) [Parent]: 4D SU(2) Wilson Lattice Gauge Theory Uniform Mass Gap

Clay Millennium Prize Problem (Yang–Mills Existence and Mass Gap; Jaffe & Witten 2000), formulated
directly on the 4D periodic hypercubic Euclidean lattice `(ℤ / Lℤ)^4` (`L ≥ 4`) with compact gauge
group `SU(2) = Matrix.specialUnitaryGroup (Fin 2) ℂ`, exact normalized bi-invariant Haar probability
measure on `SU(2)^{4 L^4}`, and Wilson's plaquette action
$$S_W[U] = \sum_{x \in (\mathbb{Z}/L\mathbb{Z})^4} \sum_{0 \le \mu < \nu < 4}
  \left(1 - \tfrac{1}{2}\,\mathrm{Re}\,\mathrm{Tr}(U_{p(x,\mu,\nu)})\right).$$

At strong coupling (`0 < β ≪ 1`), Osterwalder–Seiler (1978) proved a positive mass gap uniformly in
the volume `L` via polymer/cluster expansions. Establishing a strictly positive volume-independent
mass gap `m(β) > 0` for EVERY inverse coupling `β > 0` (especially at weak coupling `β → ∞`, where
the lattice spacing vanishes and the continuum limit is approached) is the central open barrier to
constructing 4D Yang–Mills theory with a mass gap.

Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion.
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

/-- Periodic unit lattice shift `x ↦ x + e_μ (mod L)` along coordinate axis `μ ∈ {0, 1, 2, 3}`. -/
def shiftLat4 (L : ℕ) (x : Lat4 L) (μ : Fin 4) : Lat4 L :=
  have hL : 0 < L := Nat.lt_of_le_of_lt (Nat.zero_le _) x.1.isLt
  match μ.val with
  | 0 => (⟨(x.1.val + 1) % L, Nat.mod_lt _ hL⟩, x.2.1, x.2.2.1, x.2.2.2)
  | 1 => (x.1, ⟨(x.2.1.val + 1) % L, Nat.mod_lt _ hL⟩, x.2.2.1, x.2.2.2)
  | 2 => (x.1, x.2.1, ⟨(x.2.2.1.val + 1) % L, Nat.mod_lt _ hL⟩, x.2.2.2)
  | _ => (x.1, x.2.1, x.2.2.1, ⟨(x.2.2.2.val + 1) % L, Nat.mod_lt _ hL⟩)

/-- Shortest periodic distance on the 1D discrete circle `ℤ / Lℤ`. -/
def torusDist1D (L a b : ℕ) : ℕ :=
  min ((a + L - b) % L) ((b + L - a) % L)

/-- Geodesic `ℓ¹` graph distance between sites `x, y` on the 4D periodic torus `(ℤ / Lℤ)^4`. -/
def torusDist4 (L : ℕ) (x y : Lat4 L) : ℕ :=
  torusDist1D L x.1.val y.1.val +
  torusDist1D L x.2.1.val y.2.1.val +
  torusDist1D L x.2.2.1.val y.2.2.1.val +
  torusDist1D L x.2.2.2.val y.2.2.2.val

/-- Oriented elementary plaquette holonomy `U_{p(x, μ, ν)} ∈ SU(2)`. -/
def plaqHolonomy (L : ℕ) (U : GaugeField4 L) (x : Lat4 L) (μ ν : Fin 4) : SU2 :=
  U (x, μ) * U (shiftLat4 L x μ, ν) * (U (shiftLat4 L x ν, μ))⁻¹ * (U (x, ν))⁻¹

/-- Gauge-invariant normalized real plaquette trace `P_{x, μ, ν}(U) = (1/2) Re Tr(U_{p(x, μ, ν)}) ∈ [-1, 1]`. -/
noncomputable def plaqObs (L : ℕ) (U : GaugeField4 L) (x : Lat4 L) (μ ν : Fin 4) : ℝ :=
  (Matrix.trace (plaqHolonomy L U x μ ν).1).re / 2

/-- Standard 4D `SU(2)` Wilson lattice gauge action `S_W[U] = ∑_{x, μ < ν} (1 - P_{x, μ, ν}(U))`. -/
noncomputable def wilsonAction (L : ℕ) (U : GaugeField4 L) : ℝ :=
  Finset.sum Finset.univ (fun x : Lat4 L =>
    Finset.sum Finset.univ (fun μ : Fin 4 =>
      Finset.sum Finset.univ (fun ν : Fin 4 =>
        if μ.val < ν.val then 1 - plaqObs L U x μ ν else 0)))

/-- Finite-volume Wilson partition function `Z_L(β) = ∫ exp(-β S_W[U]) dU`. -/
noncomputable def wilsonZ (L : ℕ) (β : ℝ) : ℝ :=
  @MeasureTheory.integral (GaugeField4 L) ℝ _ _ (borel (GaugeField4 L))
    (gaugeField4Haar L) (fun U => Real.exp (-β * wilsonAction L U))

/-- Finite-volume Gibbs expectation `⟨f⟩_{L, β} = Z_L(β)⁻¹ ∫ f(U) exp(-β S_W[U]) dU`. -/
noncomputable def wilsonExpect (L : ℕ) (β : ℝ) (f : GaugeField4 L → ℝ) : ℝ :=
  (@MeasureTheory.integral (GaugeField4 L) ℝ _ _ (borel (GaugeField4 L))
    (gaugeField4Haar L) (fun U => f U * Real.exp (-β * wilsonAction L U))) / wilsonZ L β

/-- Connected two-point correlation function `⟨f; g⟩_{L, β} = ⟨fg⟩_{L, β} - ⟨f⟩_{L, β} ⟨g⟩_{L, β}`. -/
noncomputable def wilsonCov (L : ℕ) (β : ℝ) (f g : GaugeField4 L → ℝ) : ℝ :=
  wilsonExpect L β (fun U => f U * g U) - wilsonExpect L β f * wilsonExpect L β g

/-- Yang–Mills Uniform Mass Gap [Parent]: for every inverse coupling `β > 0`, there exist
    volume-independent constants `C > 0` and mass gap `m > 0` such that across all lattice sizes
    `L ≥ 4`, all site pairs `x, y ∈ (ℤ/Lℤ)^4`, and all plaquette orientations `μ < ν`, the
    connected plaquette–plaquette correlation decays exponentially at rate `m` in the torus
    distance `torusDist4 L x y`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ∀ (β : ℝ), 0 < β →
    ∃ (C m : ℝ), 0 < C ∧ 0 < m ∧
      ∀ (L : ℕ), 4 ≤ L →
        ∀ (x y : Lat4 L) (μ ν : Fin 4), μ.val < ν.val →
          |wilsonCov L β (fun U => plaqObs L U x μ ν) (fun U => plaqObs L U y μ ν)| ≤
            C * Real.exp (-m * (torusDist4 L x y : ℝ))
