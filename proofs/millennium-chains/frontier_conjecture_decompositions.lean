-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Data.Finset.Card
import Mathlib.Data.Real.Basic
import Mathlib.Analysis.Real.Sqrt
import Mathlib.Data.Complex.Basic
import Mathlib.Data.Set.Finite.Basic
import Mathlib.GroupTheory.Perm.Basic
import Mathlib.Algebra.BigOperators.Group.Finset.Basic

/-!
# Master Reduction Verification: Accord v2 Decompositions of 5 Live Bidirectional Frontier Conjectures

Zero-`sorry` Lean 4 kernel verification linking all five Accord v2 child sub-lemmas in
`tests/fixtures/lean/catalog/open/bidir-*-sub-*.lean` to their live Mainnet bidirectional parent
conjectures, proving both directions of logical reduction for each pair:
1. **Smale's 6th Problem (`N = 6`)**:
   `Smale6Parent → Smale6Child` (all positive masses ⟹ `(1,1,1,1,1,μ)` family) and
   `¬ Smale6Child → ¬ Smale6Parent`.
2. **EFX for 4 Additive Agents**:
   `EFX4Parent → EFX4Child` (exact `1`-EFX ⟹ `(3/4)`-EFX) and
   `¬ EFX4Child → ¬ EFX4Parent`.
3. **Condorcet Winning Set Size ≤ 4**:
   `Condorcet4Parent → Condorcet4Child` (`< 50%` opposition ⟹ `< 51%` opposition) and
   `¬ Condorcet4Child → ¬ Condorcet4Parent`.
4. **Minimum 3D Kochen–Specker Order**:
   `KS3DParent → KS3DChild` (no 3D KS set of size `≤ 30` ⟹ none of size `≤ 27`) and
   `¬ KS3DChild → ¬ KS3DParent`.
5. **Zauner's SIC-POVM Conjecture**:
   `ZaunerParent → ZaunerChild` (SIC-POVM for every `d ≥ 2` ⟹ infinitely many `d ≥ 2`) and
   `¬ ZaunerChild → ¬ ZaunerParent`.

All parent and child predicates below match the on-chain catalog statements verbatim.
-/

-- ============================================================================
-- 1. Smale's 6th Problem (N = 6) → (1, 1, 1, 1, 1, μ) Mass Family
-- ============================================================================

/-- Squared Euclidean distance `‖p - q‖²` in `ℝ^2`. -/
def distSq2 (p q : Fin 2 → ℝ) : ℝ :=
  (p 0 - q 0) ^ 2 + (p 1 - q 1) ^ 2

/-- Verbatim parent predicate from `bidir-phys-smale-6th-planar-6body.lean`. -/
def IsNormalizedPlanarCC6 (m : Fin 6 → ℝ) (x : Fin 6 → Fin 2 → ℝ) : Prop :=
  (∀ i j : Fin 6, i ≠ j → distSq2 (x i) (x j) ≠ 0) ∧
  (∀ c : Fin 2, Finset.sum Finset.univ (fun i : Fin 6 => m i * x i c) = 0) ∧
  (Finset.sum Finset.univ (fun i : Fin 6 => m i * (x i 0 ^ 2 + x i 1 ^ 2)) = 1) ∧
  (x 1 1 - x 0 1 = 0 ∧ 0 < x 1 0 - x 0 0) ∧
  (∃ lam : ℝ, 0 < lam ∧
    ∀ (i : Fin 6) (c : Fin 2),
      -lam * x i c =
        Finset.sum (Finset.univ.erase i)
          (fun j : Fin 6 => m j * (x j c - x i c) / (Real.sqrt (distSq2 (x i) (x j)) ^ 3)))

/-- Verbatim child mass vector from `bidir-phys-smale-6th-sub-five-equal-plus-one.lean`. -/
def massFivePlusOne (μ : ℝ) (i : Fin 6) : ℝ :=
  if i.val = 5 then μ else 1

/-- Parent statement (`bidir-phys-smale-6th-planar-6body.lean`). -/
def Smale6Parent : Prop :=
  ∀ (m : Fin 6 → ℝ), (∀ i : Fin 6, 0 < m i) →
    Set.Finite {x : Fin 6 → Fin 2 → ℝ | IsNormalizedPlanarCC6 m x}

/-- Child statement (`bidir-phys-smale-6th-sub-five-equal-plus-one.lean`). -/
def Smale6Child : Prop :=
  ∀ (μ : ℝ), 0 < μ →
    Set.Finite {x : Fin 6 → Fin 2 → ℝ | IsNormalizedPlanarCC6 (massFivePlusOne μ) x}

-- ============================================================================
-- 2. EFX for 4 Additive Agents → (3/4)-EFX for 4 Additive Agents
-- ============================================================================

/-- Verbatim bundle utility from `bidir-phil-efx-four-agents.lean`. -/
def efxBundleUtility {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Fin 4) (i j : Fin 4) : ℕ :=
  Finset.sum (Finset.univ.filter (fun g : Fin m => alloc g = j)) (fun g => v i g)

/-- Verbatim exact EFX predicate from `bidir-phil-efx-four-agents.lean`. -/
def IsEFX4 {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Fin 4) : Prop :=
  ∀ (i j : Fin 4) (g : Fin m),
    alloc g = j →
      efxBundleUtility v alloc i j ≤ efxBundleUtility v alloc i i + v i g

/-- Verbatim `(3/4)`-EFX predicate from `bidir-phil-efx-sub-three-quarters.lean`. -/
def IsThreeQuartersEFX4 {m : ℕ} (v : Fin 4 → Fin m → ℕ) (alloc : Fin m → Fin 4) : Prop :=
  ∀ (i j : Fin 4) (g : Fin m),
    alloc g = j →
      3 * efxBundleUtility v alloc i j ≤ 4 * efxBundleUtility v alloc i i + 3 * v i g

/-- Parent statement (`bidir-phil-efx-four-agents.lean`). -/
def EFX4Parent : Prop :=
  ∀ (m : ℕ) (v : Fin 4 → Fin m → ℕ),
    (∀ (i : Fin 4) (g : Fin m), 0 < v i g) →
      ∃ (alloc : Fin m → Fin 4), IsEFX4 v alloc

/-- Child statement (`bidir-phil-efx-sub-three-quarters.lean`). -/
def EFX4Child : Prop :=
  ∀ (m : ℕ) (v : Fin 4 → Fin m → ℕ),
    (∀ (i : Fin 4) (g : Fin m), 0 < v i g) →
      ∃ (alloc : Fin m → Fin 4), IsThreeQuartersEFX4 v alloc

-- ============================================================================
-- 3. Condorcet Winning Set Size ≤ 4 → 0.51-Approximate Winning Set Size ≤ 4
-- ============================================================================

/-- Verbatim exact Condorcet winning set from `bidir-phil-condorcet-winning-set-4.lean`. -/
def IsCondorcetWinningSet {m n : ℕ}
    (rank : Fin n → Equiv.Perm (Fin m)) (S : Finset (Fin m)) : Prop :=
  S.Nonempty ∧
  ∀ (c : Fin m), c ∉ S →
    2 * (Finset.univ.filter (fun i : Fin n => ∀ s ∈ S, (rank i c).val < (rank i s).val)).card < n

/-- Verbatim `0.51`-approximate winning set from `bidir-phil-condorcet-sub-four-alpha-51.lean`. -/
def IsAlpha51WinningSet {m n : ℕ}
    (rank : Fin n → Equiv.Perm (Fin m)) (S : Finset (Fin m)) : Prop :=
  S.Nonempty ∧
  ∀ (c : Fin m), c ∉ S →
    100 * (Finset.univ.filter (fun i : Fin n => ∀ s ∈ S, (rank i c).val < (rank i s).val)).card <
      51 * n

/-- Parent statement (`bidir-phil-condorcet-winning-set-4.lean`). -/
def Condorcet4Parent : Prop :=
  ∀ (m n : ℕ), 0 < m → 0 < n →
    ∀ (rank : Fin n → Equiv.Perm (Fin m)),
      ∃ (S : Finset (Fin m)), S.card ≤ 4 ∧ IsCondorcetWinningSet rank S

/-- Child statement (`bidir-phil-condorcet-sub-four-alpha-51.lean`). -/
def Condorcet4Child : Prop :=
  ∀ (m n : ℕ), 0 < m → 0 < n →
    ∀ (rank : Fin n → Equiv.Perm (Fin m)),
      ∃ (S : Finset (Fin m)), S.card ≤ 4 ∧ IsAlpha51WinningSet rank S

-- ============================================================================
-- 4. Minimum 3D Kochen–Specker Order (≤ 30) → No 3D KS Set of Order ≤ 27
-- ============================================================================

/-- Standard Euclidean dot product in `ℝ^3`. -/
def dot3 (u v : Fin 3 → ℝ) : ℝ :=
  u 0 * v 0 + u 1 * v 1 + u 2 * v 2

/-- Squared norm of the Euclidean cross product `‖u × v‖²` in `ℝ^3`. -/
def cross3Sq (u v : Fin 3 → ℝ) : ℝ :=
  (u 1 * v 2 - u 2 * v 1) ^ 2 +
  (u 2 * v 0 - u 0 * v 2) ^ 2 +
  (u 0 * v 1 - u 1 * v 0) ^ 2

/-- Verbatim `010`-coloring predicate from `bidir-phys-kochen-specker-3d-lt31.lean`. -/
def Is010Coloring {n : ℕ} (v : Fin n → Fin 3 → ℝ) (c : Fin n → Bool) : Prop :=
  (∀ i j : Fin n, i ≠ j → dot3 (v i) (v j) = 0 → (c i = true ∨ c j = true)) ∧
  (∀ i j k : Fin n, i ≠ j → i ≠ k → j ≠ k →
    dot3 (v i) (v j) = 0 → dot3 (v i) (v k) = 0 → dot3 (v j) (v k) = 0 →
      (c i = false ∨ c j = false ∨ c k = false))

/-- Verbatim 3D KS vector system predicate from `bidir-phys-kochen-specker-3d-lt31.lean`. -/
def IsKSSet3D (n : ℕ) (v : Fin n → Fin 3 → ℝ) : Prop :=
  (∀ i : Fin n, dot3 (v i) (v i) ≠ 0) ∧
  (∀ i j : Fin n, i ≠ j → cross3Sq (v i) (v j) ≠ 0) ∧
  ¬ ∃ (c : Fin n → Bool), Is010Coloring v c

/-- Parent statement (`bidir-phys-kochen-specker-3d-lt31.lean`). -/
def KS3DParent : Prop :=
  ∀ (n : ℕ), n ≤ 30 → ∀ (v : Fin n → Fin 3 → ℝ), ¬ IsKSSet3D n v

/-- Child statement (`bidir-phys-kochen-specker-3d-sub-le27.lean`). -/
def KS3DChild : Prop :=
  ∀ (n : ℕ), n ≤ 27 → ∀ (v : Fin n → Fin 3 → ℝ), ¬ IsKSSet3D n v

-- ============================================================================
-- 5. Zauner's SIC-POVM Conjecture (∀ d ≥ 2) → Infinitely Many Dimensions
-- ============================================================================

/-- Standard Hermitian inner product `⟨u, v⟩ = ∑_k conj(u_k) * v_k` on `ℂ^d`. -/
def complexInner {d : ℕ} (u v : Fin d → ℂ) : ℂ :=
  Finset.sum Finset.univ (fun k : Fin d => starRingEnd ℂ (u k) * v k)

/-- Squared Euclidean norm `‖u‖² = ∑_k |u_k|²` on `ℂ^d`. -/
def complexNormSq {d : ℕ} (u : Fin d → ℂ) : ℝ :=
  Finset.sum Finset.univ (fun k : Fin d => Complex.normSq (u k))

/-- Verbatim rank-1 SIC-POVM predicate from `bidir-phys-zauner-sic-povm.lean`. -/
def IsSicPovm (d : ℕ) (ψ : Fin (d * d) → Fin d → ℂ) : Prop :=
  (∀ i : Fin (d * d), complexNormSq (ψ i) = 1) ∧
  (∀ i j : Fin (d * d), i ≠ j →
    Complex.normSq (complexInner (ψ i) (ψ j)) = 1 / ((d : ℝ) + 1))

/-- Parent statement (`bidir-phys-zauner-sic-povm.lean`). -/
def ZaunerParent : Prop :=
  ∀ (d : ℕ), 2 ≤ d → ∃ (ψ : Fin (d * d) → Fin d → ℂ), IsSicPovm d ψ

/-- Child statement (`bidir-phys-zauner-sub-infinitely-many.lean`). -/
def ZaunerChild : Prop :=
  ∀ (N : ℕ), ∃ (d : ℕ), N ≤ d ∧ 2 ≤ d ∧
    ∃ (ψ : Fin (d * d) → Fin d → ℂ), IsSicPovm d ψ

-- ============================================================================
-- Master Reduction Proposition & Kernel-Verified Proofs
-- ============================================================================

/-- Master Reduction Theorem for all 5 Accord v2 bidirectional conjecture decompositions:
    each live Mainnet parent conjecture implies its Accord v2 child sub-lemma, and
    contrapositively any refutation of a child sub-lemma immediately refutes its parent. -/
def statementProp : Prop :=
  ((Smale6Parent → Smale6Child) ∧ (¬ Smale6Child → ¬ Smale6Parent)) ∧
  ((EFX4Parent → EFX4Child) ∧ (¬ EFX4Child → ¬ EFX4Parent)) ∧
  ((Condorcet4Parent → Condorcet4Child) ∧ (¬ Condorcet4Child → ¬ Condorcet4Parent)) ∧
  ((KS3DParent → KS3DChild) ∧ (¬ KS3DChild → ¬ KS3DParent)) ∧
  ((ZaunerParent → ZaunerChild) ∧ (¬ ZaunerChild → ¬ ZaunerParent))

lemma smale6_parent_implies_child_aux : Smale6Parent → Smale6Child := by
  intro hParent μ hμ
  apply hParent (massFivePlusOne μ)
  intro i
  unfold massFivePlusOne
  split_ifs
  · exact hμ
  · exact zero_lt_one

lemma efx4_parent_implies_child_aux : EFX4Parent → EFX4Child := by
  intro hParent m v hpos
  obtain ⟨alloc, hEFX⟩ := hParent m v hpos
  refine ⟨alloc, ?_⟩
  intro i j g hgj
  have h1 := hEFX i j g hgj
  omega

lemma condorcet4_parent_implies_child_aux : Condorcet4Parent → Condorcet4Child := by
  intro hParent m n hm hn rank
  obtain ⟨S, hcard, hne, hwin⟩ := hParent m n hm hn rank
  refine ⟨S, hcard, hne, ?_⟩
  intro c hc
  have h2 := hwin c hc
  omega

lemma ks3d_parent_implies_child_aux : KS3DParent → KS3DChild := by
  intro hParent n hn v
  exact hParent n (by omega) v

lemma zauner_parent_implies_child_aux : ZaunerParent → ZaunerChild := by
  intro hParent N
  refine ⟨max N 2, le_max_left N 2, le_max_right N 2, ?_⟩
  exact hParent (max N 2) (le_max_right N 2)

theorem proof : statementProp :=
  ⟨⟨smale6_parent_implies_child_aux, fun hnot hP => hnot (smale6_parent_implies_child_aux hP)⟩,
   ⟨efx4_parent_implies_child_aux, fun hnot hP => hnot (efx4_parent_implies_child_aux hP)⟩,
   ⟨condorcet4_parent_implies_child_aux, fun hnot hP => hnot (condorcet4_parent_implies_child_aux hP)⟩,
   ⟨ks3d_parent_implies_child_aux, fun hnot hP => hnot (ks3d_parent_implies_child_aux hP)⟩,
   ⟨zauner_parent_implies_child_aux, fun hnot hP => hnot (zauner_parent_implies_child_aux hP)⟩⟩

theorem smale6_parent_implies_child : Smale6Parent → Smale6Child := proof.1.1

theorem smale6_not_child_implies_not_parent : ¬ Smale6Child → ¬ Smale6Parent := proof.1.2

theorem efx4_parent_implies_child : EFX4Parent → EFX4Child := proof.2.1.1

theorem efx4_not_child_implies_not_parent : ¬ EFX4Child → ¬ EFX4Parent := proof.2.1.2

theorem condorcet4_parent_implies_child : Condorcet4Parent → Condorcet4Child := proof.2.2.1.1

theorem condorcet4_not_child_implies_not_parent : ¬ Condorcet4Child → ¬ Condorcet4Parent :=
  proof.2.2.1.2

theorem ks3d_parent_implies_child : KS3DParent → KS3DChild := proof.2.2.2.1.1

theorem ks3d_not_child_implies_not_parent : ¬ KS3DChild → ¬ KS3DParent := proof.2.2.2.1.2

theorem zauner_parent_implies_child : ZaunerParent → ZaunerChild := proof.2.2.2.2.1

theorem zauner_not_child_implies_not_parent : ¬ ZaunerChild → ¬ ZaunerParent := proof.2.2.2.2.2
