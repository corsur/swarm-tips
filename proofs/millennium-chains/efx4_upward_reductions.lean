-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Data.Finset.Max
import Mathlib.Algebra.BigOperators.Group.Finset.Basic
import Mathlib.Algebra.BigOperators.Ring.Finset
import Mathlib.Algebra.Order.BigOperators.Group.Finset
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.Ring
import SwarmProofs.Chains.EFX.Defs.V1

/-!
# Master Upward Reductions: EFX for 4 Additive Agents (`SwarmProofs.Chains.EFX.Defs.V1`)

Zero-`sorry` Lean 4 kernel verification of the exact bidirectional reductions for the live Mainnet
EFX-4 open problem (`bidir-phil-efx-four-agents.lean`):
1. `efx4_nondegenerate_iff_parent : EFX4NonDegenerate ↔ EFX4Parent`
   (pure-`ℕ` binary perturbation `v'(i, g) = 2^m · v(i, g) + 2^{g.val}`, zero reals);
2. `envy_cycle_elimination_proved : EnvyCycleElimination`
   (Lipton–Markakis–Mossel–Saberi 2004 envy-cycle elimination proved unconditionally zero-`sorry`);
3. `efx4_extend_one_good_iff_nondegenerate : EnvyCycleElimination → (EFX4ExtendOneGood ↔ EFX4NonDegenerate)`.
-/

-- ============================================================================
-- 1. Pure-ℕ Binary Perturbation: `EFX4NonDegenerate ↔ EFX4Parent`
-- ============================================================================

private lemma sum_pow_two_range (k : ℕ) :
    Finset.sum (Finset.range k) (fun j => 2 ^ j) + 1 = 2 ^ k := by
  induction k with
  | zero => simp
  | succ k ih =>
    rw [Finset.sum_range_succ, pow_succ]
    omega

private lemma sum_pow_two_subset_range_lt {k : ℕ} {S : Finset ℕ}
    (hS : ∀ x ∈ S, x < k) :
    Finset.sum S (fun j => 2 ^ j) < 2 ^ k := by
  have hsub : S ⊆ Finset.range k := fun x hx => Finset.mem_range.mpr (hS x hx)
  have hle : Finset.sum S (fun j => 2 ^ j) ≤ Finset.sum (Finset.range k) (fun j => 2 ^ j) :=
    Finset.sum_le_sum_of_subset hsub
  have hsum := sum_pow_two_range k
  omega

private lemma sum_pow_two_nat_inj (S T : Finset ℕ)
    (h : Finset.sum S (fun j => 2 ^ j) = Finset.sum T (fun j => 2 ^ j)) : S = T := by
  by_contra hne
  have hsd_ne : (symmDiff S T).Nonempty := by
    rw [Finset.nonempty_iff_ne_empty]
    intro hemp
    exact hne (symmDiff_eq_bot.mp hemp)
  set k := (symmDiff S T).max' hsd_ne
  have hk_mem : k ∈ symmDiff S T := Finset.max'_mem _ hsd_ne
  have hk_gt : ∀ x ∈ S, k < x → x ∈ T := by
    intro x hxS hkx
    by_contra hxT
    have hmem : x ∈ symmDiff S T := Finset.mem_symmDiff.mpr (Or.inl ⟨hxS, hxT⟩)
    have hle : x ≤ k := Finset.le_max' _ x hmem
    omega
  have hk_gt' : ∀ x ∈ T, k < x → x ∈ S := by
    intro x hxT hkx
    by_contra hxS
    have hmem : x ∈ symmDiff S T := Finset.mem_symmDiff.mpr (Or.inr ⟨hxT, hxS⟩)
    have hle : x ≤ k := Finset.le_max' _ x hmem
    omega
  have hhi_eq : S.filter (fun x => k < x) = T.filter (fun x => k < x) := by
    ext x
    simp only [Finset.mem_filter]
    exact ⟨fun ⟨hxS, hkx⟩ => ⟨hk_gt x hxS hkx, hkx⟩, fun ⟨hxT, hkx⟩ => ⟨hk_gt' x hxT hkx, hkx⟩⟩
  have hSsplit : Finset.sum S (fun j => 2 ^ j) =
      Finset.sum (S.filter (fun x => x ≤ k)) (fun j => 2 ^ j) +
      Finset.sum (S.filter (fun x => k < x)) (fun j => 2 ^ j) := by
    have := (Finset.sum_filter_add_sum_filter_not S (fun x => x ≤ k) (fun j => 2 ^ j)).symm
    simpa [Nat.not_le] using this
  have hTsplit : Finset.sum T (fun j => 2 ^ j) =
      Finset.sum (T.filter (fun x => x ≤ k)) (fun j => 2 ^ j) +
      Finset.sum (T.filter (fun x => k < x)) (fun j => 2 ^ j) := by
    have := (Finset.sum_filter_add_sum_filter_not T (fun x => x ≤ k) (fun j => 2 ^ j)).symm
    simpa [Nat.not_le] using this
  have hlo_eq :
      Finset.sum (S.filter (fun x => x ≤ k)) (fun j => 2 ^ j) =
      Finset.sum (T.filter (fun x => x ≤ k)) (fun j => 2 ^ j) := by
    rw [hSsplit, hTsplit, hhi_eq] at h
    omega
  rcases Finset.mem_symmDiff.mp hk_mem with ⟨hkS, hkT⟩ | ⟨hkT, hkS⟩
  · have hge : 2 ^ k ≤ Finset.sum (S.filter (fun x => x ≤ k)) (fun j => 2 ^ j) :=
      Finset.single_le_sum (f := fun j => 2 ^ j) (fun _ _ => Nat.zero_le _)
        (Finset.mem_filter.mpr ⟨hkS, le_rfl⟩)
    have hlt : Finset.sum (T.filter (fun x => x ≤ k)) (fun j => 2 ^ j) < 2 ^ k := by
      apply sum_pow_two_subset_range_lt
      intro x hx
      rcases Finset.mem_filter.mp hx with ⟨hxT, hxk⟩
      have hne' : x ≠ k := fun heq => hkT (heq ▸ hxT)
      omega
    omega
  · have hge : 2 ^ k ≤ Finset.sum (T.filter (fun x => x ≤ k)) (fun j => 2 ^ j) :=
      Finset.single_le_sum (f := fun j => 2 ^ j) (fun _ _ => Nat.zero_le _)
        (Finset.mem_filter.mpr ⟨hkT, le_rfl⟩)
    have hlt : Finset.sum (S.filter (fun x => x ≤ k)) (fun j => 2 ^ j) < 2 ^ k := by
      apply sum_pow_two_subset_range_lt
      intro x hx
      rcases Finset.mem_filter.mp hx with ⟨hxS, hxk⟩
      have hne' : x ≠ k := fun heq => hkS (heq ▸ hxS)
      omega
    omega

private lemma sum_pow_two_fin_lt {m : ℕ} (S : Finset (Fin m)) :
    Finset.sum S (fun g : Fin m => 2 ^ g.val) < 2 ^ m := by
  have hmap : Finset.sum S (fun g : Fin m => 2 ^ g.val) =
      Finset.sum (S.image Fin.val) (fun j => 2 ^ j) := by
    rw [Finset.sum_image]
    intro a _ b _ hab
    exact Fin.ext hab
  rw [hmap]
  apply sum_pow_two_subset_range_lt
  intro x hx
  rcases Finset.mem_image.mp hx with ⟨g, _, rfl⟩
  exact g.isLt

private lemma sum_pow_two_fin_inj {m : ℕ} (S T : Finset (Fin m))
    (h : Finset.sum S (fun g : Fin m => 2 ^ g.val) =
         Finset.sum T (fun g : Fin m => 2 ^ g.val)) : S = T := by
  have hmapS : Finset.sum S (fun g : Fin m => 2 ^ g.val) =
      Finset.sum (S.image Fin.val) (fun j => 2 ^ j) := by
    rw [Finset.sum_image]; intro a _ b _ hab; exact Fin.ext hab
  have hmapT : Finset.sum T (fun g : Fin m => 2 ^ g.val) =
      Finset.sum (T.image Fin.val) (fun j => 2 ^ j) := by
    rw [Finset.sum_image]; intro a _ b _ hab; exact Fin.ext hab
  rw [hmapS, hmapT] at h
  have himg := sum_pow_two_nat_inj _ _ h
  ext g
  constructor
  · intro hg
    have : g.val ∈ T.image Fin.val := himg ▸ Finset.mem_image_of_mem Fin.val hg
    rcases Finset.mem_image.mp this with ⟨g', hg', hval⟩
    exact (Fin.ext hval) ▸ hg'
  · intro hg
    have : g.val ∈ S.image Fin.val := himg.symm ▸ Finset.mem_image_of_mem Fin.val hg
    rcases Finset.mem_image.mp this with ⟨g', hg', hval⟩
    exact (Fin.ext hval) ▸ hg'

private def perturbVal {m : ℕ} (v : Fin 4 → Fin m → ℕ) : Fin 4 → Fin m → ℕ :=
  fun i g => 2 ^ m * v i g + 2 ^ g.val

private lemma perturbVal_sum {m : ℕ} (v : Fin 4 → Fin m → ℕ) (i : Fin 4) (S : Finset (Fin m)) :
    Finset.sum S (perturbVal v i) =
      2 ^ m * Finset.sum S (v i) + Finset.sum S (fun g : Fin m => 2 ^ g.val) := by
  unfold perturbVal
  rw [Finset.sum_add_distrib, ← Finset.mul_sum]

/-- Exact bidirectional equivalence between non-degenerate EFX-4 and full EFX-4 via the pure-`ℕ`
    binary perturbation `v'(i, g) = 2^m · v(i, g) + 2^{g.val}`. -/
theorem efx4_nondegenerate_iff_parent : EFX4NonDegenerate ↔ EFX4Parent := by
  constructor
  · intro hND m v hpos
    have hv' : IsNonDegenerateVal (perturbVal v) := by
      refine ⟨fun i g => ?_, fun i S T hST hsum => ?_⟩
      · unfold perturbVal
        have : 0 < 2 ^ g.val := Nat.pow_pos (by decide)
        omega
      · rw [perturbVal_sum, perturbVal_sum] at hsum
        have hltS := sum_pow_two_fin_lt S
        have hltT := sum_pow_two_fin_lt T
        have hrem : Finset.sum S (fun g : Fin m => 2 ^ g.val) =
            Finset.sum T (fun g : Fin m => 2 ^ g.val) := by
          have hmod := congrArg (fun x => x % 2 ^ m) hsum
          simpa [Nat.mul_add_mod, Nat.mod_eq_of_lt hltS, Nat.mod_eq_of_lt hltT] using hmod
        exact hST (sum_pow_two_fin_inj S T hrem)
    rcases hND m (perturbVal v) hv' with ⟨alloc, hEFX'⟩
    refine ⟨alloc, fun i j g hgj => ?_⟩
    have h := hEFX' i j g hgj
    unfold bundleUtility at h ⊢
    rw [perturbVal_sum, perturbVal_sum] at h
    unfold perturbVal at h
    set Bj := Finset.univ.filter (fun g' : Fin m => alloc g' = j)
    set Bi := Finset.univ.filter (fun g' : Fin m => alloc g' = i)
    have hg_mem : g ∈ Bj := Finset.mem_filter.mpr ⟨Finset.mem_univ g, hgj⟩
    have hpow_le : 2 ^ g.val ≤ Finset.sum Bj (fun g' : Fin m => 2 ^ g'.val) :=
      Finset.single_le_sum (f := fun g' : Fin m => 2 ^ g'.val) (fun _ _ => Nat.zero_le _) hg_mem
    have hlt_i : Finset.sum Bi (fun g' : Fin m => 2 ^ g'.val) < 2 ^ m := sum_pow_two_fin_lt Bi
    have h2m_pos : 0 < 2 ^ m := Nat.pow_pos (by decide)
    have hineq : 2 ^ m * Finset.sum Bj (v i) <
        2 ^ m * (Finset.sum Bi (v i) + v i g + 1) := by
      have h1 : 2 ^ m * Finset.sum Bj (v i) + 2 ^ g.val ≤
          2 ^ m * Finset.sum Bi (v i) + Finset.sum Bi (fun g' : Fin m => 2 ^ g'.val) +
          (2 ^ m * v i g + 2 ^ g.val) := le_trans (Nat.add_le_add_left hpow_le _) h
      nlinarith
    have hdiv : Finset.sum Bj (v i) < Finset.sum Bi (v i) + v i g + 1 :=
      Nat.lt_of_mul_lt_mul_left hineq
    exact Nat.le_of_lt_succ hdiv
  · intro hParent m v hND
    exact hParent m v hND.1

-- ============================================================================
-- 2. Unconditional Proof of Envy-Cycle Elimination (LMMS 2004)
-- ============================================================================

private def totalOwnUtility {m : ℕ} (v : Fin 4 → Fin m → ℕ)
    (alloc : Fin m → Option (Fin 4)) : ℕ :=
  Finset.sum Finset.univ (fun i : Fin 4 => partialBundleUtility v alloc i i)

private lemma partialBundleUtility_le_total {m : ℕ} (v : Fin 4 → Fin m → ℕ)
    (alloc : Fin m → Option (Fin 4)) (i j : Fin 4) :
    partialBundleUtility v alloc i j ≤ Finset.sum Finset.univ (v i) := by
  unfold partialBundleUtility
  exact Finset.sum_le_sum_of_subset (Finset.filter_subset _ _)

private lemma totalOwnUtility_le {m : ℕ} (v : Fin 4 → Fin m → ℕ)
    (alloc : Fin m → Option (Fin 4)) :
    totalOwnUtility v alloc ≤ Finset.sum Finset.univ (fun i : Fin 4 => Finset.sum Finset.univ (v i)) := by
  unfold totalOwnUtility
  exact Finset.sum_le_sum (fun i _ => partialBundleUtility_le_total v alloc i i)

private lemma rotate_partialBundleUtility {m : ℕ} (v : Fin 4 → Fin m → ℕ)
    (alloc : Fin m → Option (Fin 4)) (σ : Equiv.Perm (Fin 4)) (i j : Fin 4) :
    partialBundleUtility v (fun g => (alloc g).map σ.symm) i j =
      partialBundleUtility v alloc i (σ j) := by
  unfold partialBundleUtility
  congr 1
  ext g
  simp only [Finset.mem_filter, Finset.mem_univ, true_and]
  cases h : alloc g with
  | none => simp
  | some a =>
    simp only [Option.map_some, Option.some.injEq]
    constructor
    · intro ha; rw [← ha, σ.apply_symm_apply]
    · intro ha; rw [ha, σ.symm_apply_apply]

private lemma exists_simple_envy_cycle {m : ℕ} (v : Fin 4 → Fin m → ℕ)
    (alloc : Fin m → Option (Fin 4)) (hcyc : ¬ IsEnvyCycleFree v alloc) :
    ∃ (k : ℕ) (c : Fin (k + 1) → Fin 4),
      Function.Injective c ∧
      (∀ t : Fin (k + 1),
        EnviesPartial v alloc (c t)
          (c ⟨(t.val + 1) % (k + 1), Nat.mod_lt _ (Nat.succ_pos k)⟩)) := by
  classical
  have hex : ∃ k : ℕ, ∃ c : Fin (k + 1) → Fin 4,
      ∀ t : Fin (k + 1),
        EnviesPartial v alloc (c t)
          (c ⟨(t.val + 1) % (k + 1), Nat.mod_lt _ (Nat.succ_pos k)⟩) := by
    by_contra hnone
    apply hcyc
    intro k c hc
    exact hnone ⟨k, c, hc⟩
  set k := Nat.find hex with hk_def
  obtain ⟨c, hc⟩ := Nat.find_spec hex
  change ∀ t : Fin (k + 1),
      EnviesPartial v alloc (c t)
        (c ⟨(t.val + 1) % (k + 1), Nat.mod_lt _ (Nat.succ_pos k)⟩) at hc
  refine ⟨k, c, ?_, hc⟩
  intro a b hab
  by_contra hne
  have hlt_or : a.val < b.val ∨ b.val < a.val := by
    have hval : a.val ≠ b.val := fun h => hne (Fin.ext h)
    omega
  suffices hcut : ∀ (x y : Fin (k + 1)), c x = c y → x.val < y.val → False by
    rcases hlt_or with hlt | hlt
    · exact hcut a b hab hlt
    · exact hcut b a hab.symm hlt
  intro a b hab hlt
  let len := b.val - a.val
  have hlen_pos : 0 < len := by omega
  have hlen_lt : len < k + 1 := by omega
  let k' := len - 1
  have hk'_lt : k' < k := by omega
  have hk'_succ : k' + 1 = len := by omega
  let c' : Fin (k' + 1) → Fin 4 := fun t => c ⟨a.val + t.val, by omega⟩
  have hc' : ∀ t : Fin (k' + 1),
      EnviesPartial v alloc (c' t)
        (c' ⟨(t.val + 1) % (k' + 1), Nat.mod_lt _ (Nat.succ_pos k')⟩) := by
    intro t
    by_cases hlast : t.val + 1 < k' + 1
    · have hmod : (t.val + 1) % (k' + 1) = t.val + 1 := Nat.mod_eq_of_lt hlast
      have hmodk : (a.val + t.val + 1) % (k + 1) = a.val + t.val + 1 :=
        Nat.mod_eq_of_lt (by omega)
      have hstep := hc ⟨a.val + t.val, by omega⟩
      dsimp only at hstep
      have hidx1 : (⟨(a.val + t.val + 1) % (k + 1), Nat.mod_lt _ (Nat.succ_pos k)⟩ : Fin (k + 1)) =
          ⟨a.val + (t.val + 1) % (k' + 1), by omega⟩ := by
        ext; dsimp; rw [hmod, hmodk]; omega
      dsimp only [c']
      rwa [← hidx1]
    · have ht_eq : t.val + 1 = k' + 1 := by omega
      have hmod : (t.val + 1) % (k' + 1) = 0 := by rw [ht_eq, Nat.mod_self]
      have hmodk : (a.val + t.val + 1) % (k + 1) = b.val := by
        have : a.val + t.val + 1 = b.val := by omega
        rw [this, Nat.mod_eq_of_lt b.isLt]
      have hstep := hc ⟨a.val + t.val, by omega⟩
      dsimp only at hstep
      have hidxb : (⟨(a.val + t.val + 1) % (k + 1), Nat.mod_lt _ (Nat.succ_pos k)⟩ : Fin (k + 1)) = b := by
        ext; exact hmodk
      have hstep_b : EnviesPartial v alloc (c ⟨a.val + t.val, by omega⟩) (c b) := by
        simpa [hidxb] using hstep
      have hidx0 : (⟨a.val + (t.val + 1) % (k' + 1), by omega⟩ : Fin (k + 1)) = a := by
        ext; dsimp; rw [hmod]; omega
      dsimp only [c']
      rw [hidx0, hab]
      exact hstep_b
  exact Nat.find_min hex hk'_lt ⟨c', hc'⟩

private noncomputable def cyclePerm {k : ℕ} (c : Fin (k + 1) → Fin 4) (hinj : Function.Injective c) :
    Equiv.Perm (Fin 4) := by
  classical
  let nextIdx : Fin (k + 1) → Fin (k + 1) :=
    fun t => ⟨(t.val + 1) % (k + 1), Nat.mod_lt _ (Nat.succ_pos k)⟩
  let prevIdx : Fin (k + 1) → Fin (k + 1) :=
    fun t => ⟨(t.val + k) % (k + 1), Nat.mod_lt _ (Nat.succ_pos k)⟩
  have hnp : ∀ t : Fin (k + 1), prevIdx (nextIdx t) = t := by
    intro t; ext; dsimp [nextIdx, prevIdx]
    have h1 : ((t.val + 1) % (k + 1) + k) % (k + 1) = (t.val + (k + 1)) % (k + 1) := by
      rw [Nat.mod_add_mod]; ring_nf
    rw [h1, Nat.add_mod_right, Nat.mod_eq_of_lt t.isLt]
  have hpn : ∀ t : Fin (k + 1), nextIdx (prevIdx t) = t := by
    intro t; ext; dsimp [nextIdx, prevIdx]
    have h1 : ((t.val + k) % (k + 1) + 1) % (k + 1) = (t.val + (k + 1)) % (k + 1) := by
      rw [Nat.mod_add_mod]; ring_nf
    rw [h1, Nat.add_mod_right, Nat.mod_eq_of_lt t.isLt]
  refine
    { toFun := fun x => if h : ∃ t, c t = x then c (nextIdx (Classical.choose h)) else x
      invFun := fun x => if h : ∃ t, c t = x then c (prevIdx (Classical.choose h)) else x
      left_inv := ?_
      right_inv := ?_ }
  · intro x
    dsimp only
    by_cases h : ∃ t, c t = x
    · rw [dif_pos h]
      set t₀ := Classical.choose h
      have ht₀ : c t₀ = x := Classical.choose_spec h
      have h' : ∃ t, c t = c (nextIdx t₀) := ⟨nextIdx t₀, rfl⟩
      rw [dif_pos h']
      have hch : Classical.choose h' = nextIdx t₀ := hinj (Classical.choose_spec h')
      rw [hch, hnp, ht₀]
    · rw [dif_neg h, dif_neg h]
  · intro x
    dsimp only
    by_cases h : ∃ t, c t = x
    · rw [dif_pos h]
      set t₀ := Classical.choose h
      have ht₀ : c t₀ = x := Classical.choose_spec h
      have h' : ∃ t, c t = c (prevIdx t₀) := ⟨prevIdx t₀, rfl⟩
      rw [dif_pos h']
      have hch : Classical.choose h' = prevIdx t₀ := hinj (Classical.choose_spec h')
      rw [hch, hpn, ht₀]
    · rw [dif_neg h, dif_neg h]

private lemma cyclePerm_apply_cycle {k : ℕ} (c : Fin (k + 1) → Fin 4)
    (hinj : Function.Injective c) (t : Fin (k + 1)) :
    cyclePerm c hinj (c t) =
      c ⟨(t.val + 1) % (k + 1), Nat.mod_lt _ (Nat.succ_pos k)⟩ := by
  classical
  have h : ∃ s, c s = c t := ⟨t, rfl⟩
  simp only [cyclePerm, Equiv.coe_fn_mk, dif_pos h]
  have hch : Classical.choose h = t := hinj (Classical.choose_spec h)
  rw [hch]

private lemma cyclePerm_apply_outside {k : ℕ} (c : Fin (k + 1) → Fin 4)
    (hinj : Function.Injective c) (x : Fin 4) (hx : ∀ t, c t ≠ x) :
    cyclePerm c hinj x = x := by
  classical
  have h : ¬ ∃ s, c s = x := fun ⟨s, hs⟩ => hx s hs
  simp only [cyclePerm, Equiv.coe_fn_mk, dif_neg h]

/-- Unconditional zero-`sorry` proof of Lipton–Markakis–Mossel–Saberi (2004) Envy-Cycle Elimination
    for partial EFX allocations of 4 agents. -/
theorem envy_cycle_elimination_proved : EnvyCycleElimination := by
  intro m v alloc hEFX
  let U := Finset.sum Finset.univ (fun i : Fin 4 => Finset.sum Finset.univ (v i))
  suffices hrec : ∀ (d : ℕ) (a : Fin m → Option (Fin 4)),
      U - totalOwnUtility v a ≤ d →
      IsPartialEFX v a →
      ∃ a' : Fin m → Option (Fin 4),
        (∀ g, a' g = none ↔ a g = none) ∧ IsPartialEFX v a' ∧ IsEnvyCycleFree v a' by
    exact hrec (U - totalOwnUtility v alloc) alloc le_rfl hEFX
  intro d
  induction d with
  | zero =>
    intro a hd hEFXa
    by_cases hcf : IsEnvyCycleFree v a
    · exact ⟨a, fun _ => Iff.rfl, hEFXa, hcf⟩
    · exfalso
      obtain ⟨k, c, hinj, hc⟩ := exists_simple_envy_cycle v a hcf
      let σ := cyclePerm c hinj
      let a1 : Fin m → Option (Fin 4) := fun g => (a g).map σ.symm
      have hge : ∀ i : Fin 4, partialBundleUtility v a i i ≤ partialBundleUtility v a1 i i := by
        intro i
        rw [rotate_partialBundleUtility]
        by_cases hi : ∃ t, c t = i
        · rcases hi with ⟨t, rfl⟩
          rw [cyclePerm_apply_cycle c hinj t]
          exact Nat.le_of_lt (hc t)
        · push Not at hi
          rw [cyclePerm_apply_outside c hinj i hi]
      have hlt0 : partialBundleUtility v a (c 0) (c 0) < partialBundleUtility v a1 (c 0) (c 0) := by
        rw [rotate_partialBundleUtility, cyclePerm_apply_cycle c hinj 0]
        exact hc 0
      have htot_lt : totalOwnUtility v a < totalOwnUtility v a1 :=
        Finset.sum_lt_sum (fun i _ => hge i) ⟨c 0, Finset.mem_univ _, hlt0⟩
      have hbound : totalOwnUtility v a1 ≤ U := totalOwnUtility_le v a1
      omega
  | succ d ih =>
    intro a hd hEFXa
    by_cases hcf : IsEnvyCycleFree v a
    · exact ⟨a, fun _ => Iff.rfl, hEFXa, hcf⟩
    · obtain ⟨k, c, hinj, hc⟩ := exists_simple_envy_cycle v a hcf
      let σ := cyclePerm c hinj
      let a1 : Fin m → Option (Fin 4) := fun g => (a g).map σ.symm
      have hge : ∀ i : Fin 4, partialBundleUtility v a i i ≤ partialBundleUtility v a1 i i := by
        intro i
        rw [rotate_partialBundleUtility]
        by_cases hi : ∃ t, c t = i
        · rcases hi with ⟨t, rfl⟩
          rw [cyclePerm_apply_cycle c hinj t]
          exact Nat.le_of_lt (hc t)
        · push Not at hi
          rw [cyclePerm_apply_outside c hinj i hi]
      have hlt0 : partialBundleUtility v a (c 0) (c 0) < partialBundleUtility v a1 (c 0) (c 0) := by
        rw [rotate_partialBundleUtility, cyclePerm_apply_cycle c hinj 0]
        exact hc 0
      have htot_lt : totalOwnUtility v a < totalOwnUtility v a1 :=
        Finset.sum_lt_sum (fun i _ => hge i) ⟨c 0, Finset.mem_univ _, hlt0⟩
      have hEFX1 : IsPartialEFX v a1 := by
        intro i j g hgj
        have hgj' : a g = some (σ j) := by
          cases h : a g with
          | none => simp [a1, h] at hgj
          | some x =>
            simp only [a1, h, Option.map_some, Option.some.injEq] at hgj
            rw [← hgj, σ.apply_symm_apply]
        have hbase := hEFXa i (σ j) g hgj'
        rw [rotate_partialBundleUtility, rotate_partialBundleUtility]
        have hi_le : partialBundleUtility v a i i ≤ partialBundleUtility v a i (σ i) := by
          have h := hge i
          rwa [rotate_partialBundleUtility v a σ i i] at h
        omega
      have hnone1 : ∀ g, a1 g = none ↔ a g = none := by
        intro g
        cases hg : a g <;> simp [a1, hg]
      have hd1 : U - totalOwnUtility v a1 ≤ d := by
        have hbound := totalOwnUtility_le v a
        omega
      rcases ih a1 hd1 hEFX1 with ⟨a', hnone', hEFX', hcf'⟩
      exact ⟨a', fun g => (hnone' g).trans (hnone1 g), hEFX', hcf'⟩

-- ============================================================================
-- 3. Single-Good Extension Equivalence: `EFX4ExtendOneGood ↔ EFX4NonDegenerate`
-- ============================================================================

private lemma allocatedCount_le {m : ℕ} (alloc : Fin m → Option (Fin 4)) :
    allocatedCount alloc ≤ m := by
  unfold allocatedCount
  calc (Finset.univ.filter (fun g : Fin m => (alloc g).isSome)).card
      ≤ (Finset.univ : Finset (Fin m)).card := Finset.card_filter_le _ _
    _ = m := by simp

private lemma allocatedCount_eq_of_none_iff {m : ℕ}
    (a b : Fin m → Option (Fin 4)) (h : ∀ g, a g = none ↔ b g = none) :
    allocatedCount a = allocatedCount b := by
  unfold allocatedCount
  congr 1
  ext g
  simp only [Finset.mem_filter, Finset.mem_univ, true_and]
  cases ha : a g <;> cases hb : b g <;> have hg := h g <;> simp_all

/-- Exact bidirectional equivalence between single-good partial EFX extension and non-degenerate
    complete EFX-4 existence, given `EnvyCycleElimination`. -/
theorem efx4_extend_one_good_iff_nondegenerate :
    EnvyCycleElimination → (EFX4ExtendOneGood ↔ EFX4NonDegenerate) := by
  intro hECE
  constructor
  · intro hExt m v hND
    suffices hrec : ∀ (rem : ℕ) (alloc : Fin m → Option (Fin 4)),
        m - allocatedCount alloc ≤ rem →
        IsPartialEFX v alloc →
        ∃ complete : Fin m → Fin 4, IsEFX v complete by
      exact hrec m (fun _ => none) (by simp [allocatedCount]) (fun _ _ _ h => by simp at h)
    intro rem
    induction rem with
    | zero =>
      intro alloc hrem hPEFX
      have hcnt : allocatedCount alloc = m := by
        have hle := allocatedCount_le alloc
        omega
      have hall : ∀ g : Fin m, (alloc g).isSome = true := by
        have hfilt : Finset.univ.filter (fun g : Fin m => (alloc g).isSome) = Finset.univ := by
          apply Finset.eq_of_subset_of_card_le (Finset.filter_subset _ _)
          simpa [allocatedCount] using hcnt.ge
        intro g
        have hg : g ∈ Finset.univ.filter (fun g' : Fin m => (alloc g').isSome) := by
          rw [hfilt]; exact Finset.mem_univ g
        exact (Finset.mem_filter.mp hg).2
      let complete : Fin m → Fin 4 := fun g => (alloc g).get (hall g)
      have hsome : ∀ g : Fin m, alloc g = some (complete g) := fun g =>
        (Option.some_get (hall g)).symm
      refine ⟨complete, fun i j g hgj => ?_⟩
      have h1 := hPEFX i j g (by rw [hsome g, hgj])
      have hbu : ∀ x y : Fin 4,
          partialBundleUtility v alloc x y = bundleUtility v complete x y := by
        intro x y
        unfold partialBundleUtility bundleUtility
        congr 1; ext g'
        simp [hsome g']
      rwa [hbu i j, hbu i i] at h1
    | succ rem ih =>
      intro alloc hrem hPEFX
      by_cases hlt : allocatedCount alloc < m
      · rcases hECE m v alloc hPEFX with ⟨a1, hnone1, hPEFX1, hcf1⟩
        have hcnt1 : allocatedCount a1 = allocatedCount alloc :=
          allocatedCount_eq_of_none_iff a1 alloc hnone1
        rcases hExt m v a1 hND hPEFX1 hcf1 (by omega) with ⟨a2, hPEFX2, hgt2⟩
        exact ih a2 (by omega) hPEFX2
      · exact ih alloc (by have := allocatedCount_le alloc; omega) hPEFX
  · intro hND_all m v alloc hND _ _ hlt
    rcases hND_all m v hND with ⟨complete, hEFX⟩
    refine ⟨fun g => some (complete g), ?_, ?_⟩
    · intro i j g hgj
      have hgj' : complete g = j := Option.some.inj hgj
      have h1 := hEFX i j g hgj'
      have hbu : ∀ x y : Fin 4,
          partialBundleUtility v (fun g' => some (complete g')) x y =
            bundleUtility v complete x y := by
        intro x y
        unfold partialBundleUtility bundleUtility
        congr 1; ext g'
        simp
      rwa [hbu i j, hbu i i]
    · have hfull : allocatedCount (fun g => some (complete g)) = m := by
        unfold allocatedCount
        simp
      omega

/-- Master conjunction bundling all Track 8 EFX-4 upward reductions. -/
def statementProp : Prop :=
  (EFX4NonDegenerate ↔ EFX4Parent) ∧
  EnvyCycleElimination ∧
  (EnvyCycleElimination → (EFX4ExtendOneGood ↔ EFX4NonDegenerate))

theorem proof : statementProp :=
  ⟨efx4_nondegenerate_iff_parent,
   envy_cycle_elimination_proved,
   efx4_extend_one_good_iff_nondegenerate⟩
