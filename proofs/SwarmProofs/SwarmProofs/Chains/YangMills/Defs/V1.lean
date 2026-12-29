/-
Copyright 2026 Swarm Tips contributors
SPDX-License-Identifier: Apache-2.0
-/

import Mathlib.LinearAlgebra.UnitaryGroup
import Mathlib.LinearAlgebra.Matrix.Trace
import Mathlib.Analysis.CStarAlgebra.Matrix
import Mathlib.MeasureTheory.Measure.Haar.Basic
import Mathlib.MeasureTheory.Integral.Bochner.Basic
import Mathlib.Analysis.SpecialFunctions.ExpDeriv
import Mathlib.Analysis.SpecialFunctions.Log.Basic
import Mathlib.Topology.Algebra.InfiniteSum.Basic
import Mathlib.Tactic.FinCases

/-!
# Track 3 Definitions: 4D `SU(2)` Wilson Lattice Yang–Mills Mass Gap & Confinement (V1)

Single frozen module consolidating the exact 4D `SU(2)` Wilson lattice gauge theory Haar measure,
observables, Dobrushin strong-coupling blueprint (SC1–SC4), Dobrushin–Shlosman block mixing
condition, Osterwalder–Seiler reflection positivity, time-axis transfer-matrix mass gap, and
Wilson loop area law (confinement), eliminating `Classical.choice` Haar measure duplication across
catalog statements and reduction proofs.
-/

/-- The compact special unitary gauge group `SU(2) = {U ∈ M₂(ℂ) | U U† = I, det U = 1}`. -/
abbrev SU2 := Matrix.specialUnitaryGroup (Fin 2) ℂ

/-- Sites of the 4-dimensional periodic hypercubic lattice `(ℤ / Lℤ)^4`. -/
abbrev Lat4 (L : ℕ) := Fin L × Fin L × Fin L × Fin L

/-- Directed links (edges) `(x, μ)` of the 4D periodic hypercubic lattice `(ℤ / Lℤ)^4`. -/
abbrev Edge4 (L : ℕ) := Lat4 L × Fin 4

/-- A lattice gauge configuration assigning an `SU(2)` parallel transporter to every directed link. -/
abbrev GaugeField4 (L : ℕ) := Edge4 L → SU2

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

/-- Unique normalized Haar probability measure on `SU(2)` (`μ(univ) = 1`). -/
noncomputable def su2Haar : @MeasureTheory.Measure SU2 (borel SU2) :=
  @MeasureTheory.Measure.haarMeasure SU2 _ _
    su2_isTopologicalGroup
    (borel SU2)
    (@BorelSpace.mk SU2 _ (borel SU2) rfl)
    { carrier := Set.univ
      isCompact' := su2_compactSpace.isCompact_univ
      interior_nonempty' := by
        rw [interior_univ]
        exact Set.univ_nonempty }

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

/-- Periodic backward unit lattice shift `x ↦ x - e_μ (mod L)`. -/
def shiftBackLat4 (L : ℕ) (x : Lat4 L) (μ : Fin 4) : Lat4 L :=
  have hL : 0 < L := Nat.lt_of_le_of_lt (Nat.zero_le _) x.1.isLt
  match μ.val with
  | 0 => (⟨(x.1.val + L - 1) % L, Nat.mod_lt _ hL⟩, x.2.1, x.2.2.1, x.2.2.2)
  | 1 => (x.1, ⟨(x.2.1.val + L - 1) % L, Nat.mod_lt _ hL⟩, x.2.2.1, x.2.2.2)
  | 2 => (x.1, x.2.1, ⟨(x.2.2.1.val + L - 1) % L, Nat.mod_lt _ hL⟩, x.2.2.2)
  | _ => (x.1, x.2.1, x.2.2.1, ⟨(x.2.2.2.val + L - 1) % L, Nat.mod_lt _ hL⟩)

/-- Iterated periodic lattice shift `x ↦ x + k · e_μ (mod L)`. -/
def shiftLat4N (L : ℕ) (x : Lat4 L) (μ : Fin 4) : ℕ → Lat4 L
  | 0 => x
  | k + 1 => shiftLat4 L (shiftLat4N L x μ k) μ

/-- Shortest periodic distance on the 1D discrete circle `ℤ / Lℤ`. -/
def torusDist1D (L a b : ℕ) : ℕ :=
  min ((a + L - b) % L) ((b + L - a) % L)

/-- Geodesic `ℓ¹` graph distance between sites `x, y` on the 4D periodic torus `(ℤ / Lℤ)^4`. -/
def torusDist4 (L : ℕ) (x y : Lat4 L) : ℕ :=
  torusDist1D L x.1.val y.1.val +
  torusDist1D L x.2.1.val y.2.1.val +
  torusDist1D L x.2.2.1.val y.2.2.1.val +
  torusDist1D L x.2.2.2.val y.2.2.2.val

/-- Periodic `ℓ^∞` box distance between sites `x, y` on `(ℤ / Lℤ)^4`. -/
def torusDistInf (L : ℕ) (x y : Lat4 L) : ℕ :=
  max (max (torusDist1D L x.1.val y.1.val) (torusDist1D L x.2.1.val y.2.1.val))
      (max (torusDist1D L x.2.2.1.val y.2.2.1.val) (torusDist1D L x.2.2.2.val y.2.2.2.val))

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

/-- Uniform volume-independent exponential decay of connected plaquette correlations at fixed `β`. -/
def YMUniformGapAt (β : ℝ) : Prop :=
  ∃ (C m : ℝ), 0 < C ∧ 0 < m ∧
    ∀ (L : ℕ), 4 ≤ L →
      ∀ (x y : Lat4 L) (μ ν : Fin 4), μ.val < ν.val →
        |wilsonCov L β (fun U => plaqObs L U x μ ν) (fun U => plaqObs L U y μ ν)| ≤
          C * Real.exp (-m * (torusDist4 L x y : ℝ))

/-- Parent Yang–Mills Mass Gap statement: uniform mass gap for every inverse coupling `β > 0`. -/
def YMUniformGap : Prop :=
  ∀ (β : ℝ), 0 < β → YMUniformGapAt β

/-- Weak-coupling slice (`β ≥ 4`) of the uniform mass gap. -/
def YMWeakCouplingGap : Prop :=
  ∀ (β : ℝ), 4 ≤ β → YMUniformGapAt β

/-- Fixed weak-coupling slice (`β = 10`) of the uniform mass gap. -/
def YMBeta10Gap : Prop :=
  YMUniformGapAt (10 : ℝ)

/-- Replace links inside `Λ` with `V` while holding exterior links fixed at `U`. -/
def updateLinks (L : ℕ) (Λ : Finset (Edge4 L)) (U V : GaugeField4 L) : GaugeField4 L :=
  fun e => if e ∈ Λ then V e else U e

/-- Oscillation `δ_e(f) = sup_{U, g₁, g₂} |f(U_{e ← g₁}) - f(U_{e ← g₂})|` on link `e`. -/
noncomputable def linkOsc (L : ℕ) (f : GaugeField4 L → ℝ) (e : Edge4 L) : ℝ :=
  sSup { r : ℝ | ∃ (U : GaugeField4 L) (g₁ g₂ : SU2),
    r = |f (Function.update U e g₁) - f (Function.update U e g₂)| }

/-- Finite-volume conditional partition function `Z_Λ(β | U)` on link block `Λ`, integrated over
    the canonical product Haar probability measure `gaugeField4Haar L`. -/
noncomputable def blockCondZ (L : ℕ) (β : ℝ) (Λ : Finset (Edge4 L)) (U : GaugeField4 L) : ℝ :=
  @MeasureTheory.integral (GaugeField4 L) ℝ _ _ (borel (GaugeField4 L))
    (gaugeField4Haar L) (fun V => Real.exp (-β * wilsonAction L (updateLinks L Λ U V)))

/-- Conditional Gibbs specification `γ_Λ(f | U)` on link block `Λ`, integrated over `gaugeField4Haar L`. -/
noncomputable def blockCondExpect (L : ℕ) (β : ℝ) (Λ : Finset (Edge4 L))
    (f : GaugeField4 L → ℝ) (U : GaugeField4 L) : ℝ :=
  (@MeasureTheory.integral (GaugeField4 L) ℝ _ _ (borel (GaugeField4 L))
    (gaugeField4Haar L)
    (fun V => f (updateLinks L Λ U V) *
      Real.exp (-β * wilsonAction L (updateLinks L Λ U V)))) /
    blockCondZ L β Λ U

/-- The four boundary links of elementary plaquette `p(x, μ, ν)`. -/
def plaqLinks (L : ℕ) (x : Lat4 L) (μ ν : Fin 4) : Finset (Edge4 L) :=
  {(x, μ), (shiftLat4 L x μ, ν), (shiftLat4 L x ν, μ), (x, ν)}

/-- Two distinct links `e, e'` share an elementary Wilson plaquette on `(ℤ / Lℤ)^4`. -/
def SharesPlaquette (L : ℕ) (e e' : Edge4 L) : Prop :=
  e ≠ e' ∧ ∃ (x : Lat4 L) (μ ν : Fin 4), μ.val < ν.val ∧
    e ∈ plaqLinks L x μ ν ∧ e' ∈ plaqLinks L x μ ν

/-- Single-link Dobrushin interdependence coefficient `C_{e, e'}(L, β) = sup d_TV(γ_e(·|U), γ_e(·|U'))`. -/
noncomputable def dobrushinCoeff (L : ℕ) (β : ℝ) (e e' : Edge4 L) : ℝ :=
  sSup { r : ℝ | ∃ (f : GaugeField4 L → ℝ), (∀ U, |f U| ≤ 1) ∧
    ∃ (U : GaugeField4 L) (g₁ g₂ : SU2),
      r = |blockCondExpect L β {e} f (Function.update U e' g₁) -
           blockCondExpect L β {e} f (Function.update U e' g₂)| / 2 }

/-- `k`-th finite-dimensional matrix power `(A^k)_{i, j}` on a `Fintype` index set `ι`. -/
def matPow {ι : Type*} [Fintype ι] [DecidableEq ι] (A : ι → ι → ℝ) : ℕ → ι → ι → ℝ
  | 0 => fun i j => if i = j then 1 else 0
  | k + 1 => fun i j => Finset.sum Finset.univ (fun l => A i l * matPow A k l j)

/-- Neumann series `D_{i, j} = ∑_{k=0}^∞ (A^k)_{i, j}` of a contraction matrix `A`. -/
noncomputable def neumannSeries {ι : Type*} [Fintype ι] [DecidableEq ι]
    (A : ι → ι → ℝ) (i j : ι) : ℝ :=
  ∑' k : ℕ, matPow A k i j

/-- Strong-coupling uniform mass gap (Osterwalder–Seiler 1978): uniform mass gap for all `0 < β ≤ β₀`. -/
def YMStrongCouplingGap : Prop :=
  ∃ (β₀ : ℝ), 0 < β₀ ∧ ∀ (β : ℝ), 0 < β → β ≤ β₀ → YMUniformGapAt β

/-- Stage A1 Blueprint Lemma SC1 (Single-Link Dobrushin TV Contraction):
    `C_{e, e'}(L, β) ≥ 0`, vanishes when `e` and `e'` share no plaquette, and is bounded by
    `1 - exp(-4β)` when they share a plaquette (for all `L ≥ 4`, `β > 0`). -/
def YM_SC1_SingleLinkTV : Prop :=
  ∀ (L : ℕ), 4 ≤ L → ∀ (β : ℝ), 0 < β → ∀ (e e' : Edge4 L),
    0 ≤ dobrushinCoeff L β e e' ∧
    (¬ SharesPlaquette L e e' → dobrushinCoeff L β e e' = 0) ∧
    (SharesPlaquette L e e' → dobrushinCoeff L β e e' ≤ 1 - Real.exp (-4 * β))

/-- Stage A1 Blueprint Lemma SC2 (Dobrushin–Föllmer Weighted Covariance Inequality):
    When the Dobrushin interdependence matrix has row sums `≤ α < 1`, connected covariances of
    bounded observables (`|f|, |g| ≤ 1`) are bounded by `∑_{e, e'} δ_e(f) · D_{e, e'} · δ_{e'}(g)`. -/
def YM_SC2_DobrushinCovariance : Prop :=
  ∀ (L : ℕ), 4 ≤ L → ∀ (β α : ℝ), 0 < β → 0 < α → α < 1 →
    (∀ e : Edge4 L, Finset.sum Finset.univ (fun e' => dobrushinCoeff L β e e') ≤ α) →
    ∀ (f g : GaugeField4 L → ℝ), (∀ U, |f U| ≤ 1) → (∀ U, |g U| ≤ 1) →
      |wilsonCov L β f g| ≤
        Finset.sum Finset.univ (fun e : Edge4 L =>
          Finset.sum Finset.univ (fun e' : Edge4 L =>
            linkOsc L f e * neumannSeries (dobrushinCoeff L β) e e' * linkOsc L g e'))

/-- Stage A1 Blueprint Lemma SC3 (Plaquette-Graph Neumann Series Exponential Decay):
    For any nonnegative matrix `A` supported on `SharesPlaquette` with entries `≤ r` and `18 r < 1`,
    its Neumann series decays exponentially at rate `log(1 / (18 r)) / 2` in `torusDist4`. -/
def YM_SC3_PlaquetteGraphNeumann : Prop :=
  ∀ (L : ℕ), 4 ≤ L → ∀ (A : Edge4 L → Edge4 L → ℝ) (r : ℝ),
    0 < r → 18 * r < 1 →
    (∀ e e', 0 ≤ A e e') →
    (∀ e e', ¬ SharesPlaquette L e e' → A e e' = 0) →
    (∀ e e', SharesPlaquette L e e' → A e e' ≤ r) →
    ∀ (e e' : Edge4 L),
      neumannSeries A e e' ≤
        (1 / (1 - 18 * r)) *
          Real.exp (-(Real.log (1 / (18 * r)) / 2) * (torusDist4 L e.1 e'.1 : ℝ))

/-- Stage A1 Blueprint Lemma SC4 (Plaquette Boundedness, Locality & Oscillation Bounds):
    Every plaquette observable `plaqObs L · x μ ν` satisfies `|plaqObs| ≤ 1`, has zero link
    oscillation outside `plaqLinks L x μ ν`, link oscillation `≤ 2` everywhere, and every link
    in `plaqLinks L x μ ν` lies within `torusDist4 ≤ 1` of `x`. -/
def YM_SC4_PlaquetteBounds : Prop :=
  ∀ (L : ℕ), 4 ≤ L → ∀ (x : Lat4 L) (μ ν : Fin 4), μ.val < ν.val →
    (∀ U : GaugeField4 L, |plaqObs L U x μ ν| ≤ 1) ∧
    (∀ e : Edge4 L, e ∉ plaqLinks L x μ ν → linkOsc L (fun U => plaqObs L U x μ ν) e = 0) ∧
    (∀ e : Edge4 L, linkOsc L (fun U => plaqObs L U x μ ν) e ≤ 2) ∧
    (∀ e ∈ plaqLinks L x μ ν, torusDist4 L x e.1 ≤ 1)

/-- Links in the `ℓ^∞` hypercube of radius `R` centered at site `x`. -/
def cubeLinks (L : ℕ) (x : Lat4 L) (R : ℕ) : Finset (Edge4 L) :=
  Finset.univ.filter (fun e : Edge4 L => torusDistInf L x e.1 ≤ R)

open scoped Classical in
/-- Exterior plaquette boundary `∂Λ` of a link block `Λ`. -/
noncomputable def extBoundary (L : ℕ) (Λ : Finset (Edge4 L)) : Finset (Edge4 L) :=
  Finset.univ.filter (fun e' : Edge4 L => e' ∉ Λ ∧ ∃ e ∈ Λ, SharesPlaquette L e e')

/-- Marginal TV influence of boundary link `e'` on center link `e` under block specification `γ_Λ`. -/
noncomputable def blockLinkInfluence (L : ℕ) (β : ℝ) (Λ : Finset (Edge4 L))
    (e e' : Edge4 L) : ℝ :=
  sSup { r : ℝ | ∃ (f : GaugeField4 L → ℝ),
    (∀ U, |f U| ≤ 1) ∧
    (∀ U V, U e = V e → f U = f V) ∧
    ∃ (U : GaugeField4 L) (g₁ g₂ : SU2),
      r = |blockCondExpect L β Λ f (Function.update U e' g₁) -
           blockCondExpect L β Λ f (Function.update U e' g₂)| / 2 }

/-- Dobrushin–Shlosman (1985) Finite-Volume Block Mixing Condition `DS(R)` at coupling `β`. -/
def YMBlockDobrushin (β : ℝ) : Prop :=
  ∃ (R : ℕ) (θ : ℝ), 1 ≤ R ∧ 0 < θ ∧ θ < 1 ∧
    ∀ (L : ℕ), 4 * R + 4 ≤ L →
      ∀ (x : Lat4 L) (μ : Fin 4),
        Finset.sum (extBoundary L (cubeLinks L x R))
          (fun e' => blockLinkInfluence L β (cubeLinks L x R) (x, μ) e') ≤ θ

/-- Dobrushin–Shlosman Engine (1985): finite-volume block mixing at `β > 0` implies uniform mass gap. -/
def YMBlockDobrushinEngine : Prop :=
  ∀ (β : ℝ), 0 < β → YMBlockDobrushin β → YMUniformGapAt β

/-- Time-Axis Spatial-Plaquette Mass Gap at coupling `β`: exponential decay along the `t`-axis. -/
def YMTimeAxisGapAt (β : ℝ) : Prop :=
  ∃ (C m : ℝ), 0 < C ∧ 0 < m ∧
    ∀ (L : ℕ), 4 ≤ L →
      ∀ (t₁ t₂ s₁ s₂ s₃ : Fin L) (μ ν : Fin 4), 1 ≤ μ.val → μ.val < ν.val →
        |wilsonCov L β
          (fun U => plaqObs L U (t₁, s₁, s₂, s₃) μ ν)
          (fun U => plaqObs L U (t₂, s₁, s₂, s₃) μ ν)| ≤
          C * Real.exp (-m * (torusDist1D L t₁.val t₂.val : ℝ))

/-- Osterwalder–Seiler Time-Axis Transfer-Matrix Engine: time-axis gap implies full 4D mass gap. -/
def YMTimeAxisEngine : Prop :=
  ∀ (β : ℝ), 0 < β → YMTimeAxisGapAt β → YMUniformGapAt β

/-- Osterwalder–Seiler Euclidean time-reflection of a lattice site across the hyperplane
    between `t = 0` and `t = L - 1`: `(t, x₁, x₂, x₃) ↦ (L - 1 - t, x₁, x₂, x₃)`. -/
def thetaSite (L : ℕ) (x : Lat4 L) : Lat4 L :=
  (⟨L - 1 - x.1.val, by have := x.1.isLt; omega⟩, x.2.1, x.2.2.1, x.2.2.2)

/-- Reflected link target `θ(x, μ)` under Euclidean time-reflection. -/
def thetaLink (L : ℕ) (e : Edge4 L) : Edge4 L :=
  if e.2 = 0 then
    (shiftBackLat4 L (thetaSite L e.1) 0, 0)
  else
    (thetaSite L e.1, e.2)

/-- Reflected gauge field `(Θ U)(e)` (inverting parallel transporters on temporal links `μ = 0`). -/
def thetaGauge (L : ℕ) (U : GaugeField4 L) : GaugeField4 L :=
  fun e =>
    if e.2 = 0 then
      (U (thetaLink L e))⁻¹
    else
      U (thetaLink L e)

/-- Strict positive-time half-lattice links (`0 ≤ t < L / 2` and endpoints inside `0 ≤ t < L / 2`). -/
def halfLatticeLinks (L : ℕ) : Finset (Edge4 L) :=
  Finset.univ.filter (fun e : Edge4 L =>
    e.1.1.val < L / 2 ∧ (e.2 = 0 → e.1.1.val + 1 < L / 2))

/-- Osterwalder–Seiler (1978) Reflection Positivity for 4D `SU(2)` Wilson lattice gauge theory. -/
def YMReflectionPositivity : Prop :=
  ∀ (L : ℕ), 4 ≤ L → Even L → ∀ (β : ℝ), 0 < β →
    ∀ (f : GaugeField4 L → ℝ),
      (∀ U, |f U| ≤ 1) →
      (∀ U V : GaugeField4 L, (∀ e ∈ halfLatticeLinks L, U e = V e) → f U = f V) →
      0 ≤ wilsonExpect L β (fun U => f U * f (thetaGauge L U))

/-- Straight lattice path holonomy `∏_{k=0}^{len-1} U(x + k e_μ, μ)` in `SU(2)`. -/
def pathHolonomy (L : ℕ) (U : GaugeField4 L) (x : Lat4 L) (μ : Fin 4) : ℕ → SU2
  | 0 => 1
  | k + 1 => pathHolonomy L U x μ k * U (shiftLat4N L x μ k, μ)

/-- Normalized real trace `(1/2) Re Tr(W_{R × T})` of an `R × T` rectangular Wilson loop in the
    `(μ, ν)` plane anchored at site `x`. -/
noncomputable def rectWilsonLoop (L : ℕ) (U : GaugeField4 L) (x : Lat4 L)
    (μ ν : Fin 4) (R T : ℕ) : ℝ :=
  let hol : SU2 :=
    pathHolonomy L U x μ R *
    pathHolonomy L U (shiftLat4N L x μ R) ν T *
    (pathHolonomy L U (shiftLat4N L x ν T) μ R)⁻¹ *
    (pathHolonomy L U x ν T)⁻¹
  (Matrix.trace hol.1).re / 2

/-- Open Frontier: Wilson Confinement / Positive String Tension Area Law for all `β > 0`. -/
def YMWilsonAreaLaw : Prop :=
  ∀ (β : ℝ), 0 < β →
    ∃ (C σ : ℝ), 0 < C ∧ 0 < σ ∧
      ∀ (L R T : ℕ), 4 ≤ L → 1 ≤ R → 1 ≤ T → 2 * R ≤ L → 2 * T ≤ L →
        ∀ (x : Lat4 L) (μ ν : Fin 4), μ.val < ν.val →
          |wilsonExpect L β (fun U => rectWilsonLoop L U x μ ν R T)| ≤
            C * Real.exp (-σ * ((R * T : ℕ) : ℝ))

/-- Foundation (Osterwalder–Seiler 1978): Strong-Coupling Wilson Area Law (`0 < β ≤ β₀`). -/
def YMStrongCouplingAreaLaw : Prop :=
  ∃ (β₀ : ℝ), 0 < β₀ ∧
    ∀ (β : ℝ), 0 < β → β ≤ β₀ →
      ∃ (C σ : ℝ), 0 < C ∧ 0 < σ ∧
        ∀ (L R T : ℕ), 4 ≤ L → 1 ≤ R → 1 ≤ T → 2 * R ≤ L → 2 * T ≤ L →
          ∀ (x : Lat4 L) (μ ν : Fin 4), μ.val < ν.val →
            |wilsonExpect L β (fun U => rectWilsonLoop L U x μ ν R T)| ≤
              C * Real.exp (-σ * ((R * T : ℕ) : ℝ))

#guard torusDist1D 4 0 2 = 2
#guard torusDist1D 4 0 3 = 1
#guard torusDist4 4 (0, 0, 0, 0) (2, 1, 0, 3) = 4
#guard (thetaSite 4 (0, 1, 2, 3)).1.val = 3
#guard (thetaSite 4 (thetaSite 4 (1, 2, 3, 0))).1.val = 1
