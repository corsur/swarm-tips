-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Finset.Basic
import Mathlib.Data.Finset.Card
import Mathlib.Data.Finset.Fold
import Mathlib.Data.Fintype.Fin
import Mathlib.Order.Lattice.Nat
import Mathlib.Data.Real.Basic
import Mathlib.Algebra.BigOperators.Group.Finset.Basic
import Mathlib.Algebra.BigOperators.Fin
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.IntervalCases
import Mathlib.Tactic.NormNum

private noncomputable def etSanitizedWeightW {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (u v : Fin n) : ℝ :=
  if u = v then 0 else if u ∉ anchors ∧ v ∈ anchors then 0 else w u v

private noncomputable def etOutSumW {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (u : Fin n) : ℝ :=
  Finset.univ.sum fun v => etSanitizedWeightW anchors w u v

private noncomputable def etRowProbW {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (u v : Fin n) : ℝ :=
  if 0 < etOutSumW anchors w u then
    etSanitizedWeightW anchors w u v / etOutSumW anchors w u
  else if v ∈ anchors then 1 / (anchors.card : ℝ) else 0

private noncomputable def etPreTrustW {n : ℕ} (anchors : Finset (Fin n)) (v : Fin n) : ℝ :=
  if v ∈ anchors then 1 / (anchors.card : ℝ) else 0

private def IsEigenTrustStationaryW {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (α : ℝ) (t : Fin n → ℝ) : Prop :=
  (∀ v : Fin n, 0 ≤ t v) ∧
  (Finset.univ.sum t = 1) ∧
  (∀ v : Fin n,
    t v = (1 - α) * (Finset.univ.sum fun u => t u * etRowProbW anchors w u v) +
          α * etPreTrustW anchors v)

private def etPosEdgeW {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (u v : Fin n) : Prop :=
  u ∉ anchors ∧ v ∉ anchors ∧ 0 < etSanitizedWeightW anchors w u v

private inductive EtWalkInW {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (S : Finset (Fin n)) : ℕ → Fin n → Fin n → Prop where
  | refl (u : Fin n) (hu : u ∈ S) : EtWalkInW anchors w S 0 u u
  | step {k : ℕ} {u x v : Fin n} (hu : u ∈ S) (hx : x ∈ S)
      (hedge : etPosEdgeW anchors w u x)
      (hrest : EtWalkInW anchors w S k x v) :
      EtWalkInW anchors w S (k + 1) u v

private def EtReachW {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (u v : Fin n) : Prop :=
  ∃ k : ℕ, EtWalkInW anchors w (Finset.univ \ anchors) k u v

private def EtSameSCCW {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (u v : Fin n) : Prop :=
  EtReachW anchors w u v ∧ EtReachW anchors w v u

private def IsValidSCCCondensationW {n : ℕ} (anchors : Finset (Fin n))
    (w : Fin n → Fin n → ℝ) (sccs : List (Finset (Fin n))) : Prop :=
  (∀ comp ∈ sccs, comp.Nonempty ∧ comp ⊆ Finset.univ \ anchors) ∧
  (∀ v : Fin n, v ∉ anchors → ∃ comp ∈ sccs, v ∈ comp) ∧
  (∀ (i j : ℕ) (hi : i < sccs.length) (hj : j < sccs.length),
    i ≠ j → Disjoint sccs[i] sccs[j]) ∧
  (∀ comp ∈ sccs, ∀ u ∈ comp, ∀ v : Fin n, v ∉ anchors →
    (v ∈ comp ↔ EtSameSCCW anchors w u v)) ∧
  (∀ (i j : ℕ) (hi : i < sccs.length) (hj : j < sccs.length),
    ∀ u ∈ sccs[i], ∀ v ∈ sccs[j],
    etPosEdgeW anchors w u v → i ≠ j → i < j)

private def witnessAnchors : Finset (Fin 4) := {0}

private def witnessW : Fin 4 → Fin 4 → ℝ
  | 0, 1 => 1
  | 0, 2 => 1
  | _, _ => 0

private def witnessW' : Fin 4 → Fin 4 → ℝ
  | 0, 1 => 1
  | 0, 2 => 1
  | 2, 3 => 1
  | 3, 2 => 1
  | 3, 0 => 100
  | 2, 2 => 100
  | _, _ => 0

private noncomputable def witnessT : Fin 4 → ℝ
  | 0 => 2 / 3
  | 1 => 1 / 6
  | 2 => 1 / 6
  | 3 => 0

private noncomputable def witnessT' : Fin 4 → ℝ
  | 0 => 4 / 7
  | 1 => 1 / 7
  | 2 => 4 / 21
  | 3 => 2 / 21

private def witnessSCCs : List (Finset (Fin 4)) := [{1}, {2}, {3}]
private def witnessSCCs' : List (Finset (Fin 4)) := [{1}, {2, 3}]

private lemma walk_in_witnessW_eq {k : ℕ} {u v : Fin 4}
    (hw : EtWalkInW witnessAnchors witnessW (Finset.univ \ witnessAnchors) k u v) : u = v := by
  cases hw with
  | refl => rfl
  | step _ _ hedge _ =>
    rcases hedge with ⟨hu, hv, hpos⟩
    fin_cases u <;> fin_cases v <;>
      simp [witnessAnchors, etSanitizedWeightW, witnessW] at hu hv hpos

private lemma walk_in_witnessW'_from1 {k : ℕ} {v : Fin 4}
    (hw : EtWalkInW witnessAnchors witnessW' (Finset.univ \ witnessAnchors) k 1 v) : v = 1 := by
  cases hw with
  | refl => rfl
  | @step _ _ x _ _ _ hedge _ =>
    rcases hedge with ⟨_, hx, hpos⟩
    fin_cases x <;> simp [witnessAnchors, etSanitizedWeightW, witnessW'] at hx hpos

private lemma reach_2_3_W' : EtReachW witnessAnchors witnessW' 2 3 := by
  refine ⟨1, EtWalkInW.step (by decide) (by decide) ?_ (EtWalkInW.refl 3 (by decide))⟩
  refine ⟨by decide, by decide, ?_⟩
  simp [witnessAnchors, etSanitizedWeightW, witnessW']

private lemma reach_3_2_W' : EtReachW witnessAnchors witnessW' 3 2 := by
  refine ⟨1, EtWalkInW.step (by decide) (by decide) ?_ (EtWalkInW.refl 2 (by decide))⟩
  refine ⟨by decide, by decide, ?_⟩
  simp [witnessAnchors, etSanitizedWeightW, witnessW']

/-- Machine-checked non-vacuity witness for `bidir-software-fv-eigentrust-scc-sybil-bound.lean`:
    constructs a 4-vertex graph (`0` anchor, `1` honest direct-root peer, `{2, 3}` Sybil ring
    with self-loop `2 -> 2` and non-anchor return edge `3 -> 0`), proving every precondition of
    `EtSCCMassConservationSpec`, `EtSCCHopDecaySpec`, and `EtZeroRivalSlashingSpec` holds
    simultaneously with exact stationary solutions `witnessT` and `witnessT'`, non-trivial SCC
    `{2, 3}`, and exact anchor proportionality `t'(0) = (6/7) * t(0)`. -/
theorem nonvacuous_eigentrust_scc_sybil_bound :
    witnessAnchors.Nonempty ∧
    (∀ u v : Fin 4, 0 ≤ witnessW u v) ∧
    (∀ u v : Fin 4, 0 ≤ witnessW' u v) ∧
    (∀ a ∈ witnessAnchors, ∀ v : Fin 4, witnessW' a v = witnessW a v) ∧
    (0 < (1 / 2 : ℝ) ∧ (1 / 2 : ℝ) < 1) ∧
    IsEigenTrustStationaryW witnessAnchors witnessW (1 / 2) witnessT ∧
    IsEigenTrustStationaryW witnessAnchors witnessW' (1 / 2) witnessT' ∧
    IsValidSCCCondensationW witnessAnchors witnessW witnessSCCs ∧
    IsValidSCCCondensationW witnessAnchors witnessW' witnessSCCs' ∧
    (∀ u : Fin 4, u ∉ witnessAnchors → witnessW u 1 = 0) ∧
    (({1} : Finset (Fin 4)) ∈ witnessSCCs') ∧
    witnessT' 0 = (6 / 7 : ℝ) * witnessT 0 := by
  refine ⟨⟨0, by decide⟩, ?_, ?_, ?_, ⟨by norm_num, by norm_num⟩, ?_, ?_, ?_, ?_, ?_, by decide, ?_⟩
  · intro u v; fin_cases u <;> fin_cases v <;> simp [witnessW]
  · intro u v; fin_cases u <;> fin_cases v <;> simp [witnessW']
  · intro a ha v
    have ha0 : a = 0 := by simpa [witnessAnchors] using ha
    subst ha0; fin_cases v <;> simp [witnessW, witnessW']
  · refine ⟨?_, ?_, ?_⟩
    · intro v; fin_cases v <;> norm_num [witnessT]
    · rw [Fin.sum_univ_four]; norm_num [witnessT]
    · intro v
      rw [Fin.sum_univ_four]
      fin_cases v <;>
        simp [witnessT, etRowProbW, etOutSumW, etSanitizedWeightW, etPreTrustW, witnessAnchors,
          witnessW, Fin.sum_univ_four] <;>
        norm_num
  · refine ⟨?_, ?_, ?_⟩
    · intro v; fin_cases v <;> norm_num [witnessT']
    · rw [Fin.sum_univ_four]; norm_num [witnessT']
    · intro v
      rw [Fin.sum_univ_four]
      fin_cases v <;>
        simp [witnessT', etRowProbW, etOutSumW, etSanitizedWeightW, etPreTrustW, witnessAnchors,
          witnessW', Fin.sum_univ_four] <;>
        norm_num
  · refine ⟨?_, ?_, ?_, ?_, ?_⟩
    · intro comp hc
      simp only [witnessSCCs, List.mem_cons, List.not_mem_nil, or_false] at hc
      rcases hc with rfl | rfl | rfl <;> exact ⟨by decide, by decide⟩
    · intro v hv
      fin_cases v
      · exfalso; exact hv (by decide)
      · exact ⟨{1}, by decide, by decide⟩
      · exact ⟨{2}, by decide, by decide⟩
      · exact ⟨{3}, by decide, by decide⟩
    · intro i j hi hj hij
      simp only [witnessSCCs, List.length_cons, List.length_nil] at hi hj
      interval_cases i <;> interval_cases j <;>
        first | exact (hij rfl).elim | simp [witnessSCCs]
    · intro comp hc u hu v hv
      simp only [witnessSCCs, List.mem_cons, List.not_mem_nil, or_false] at hc
      rcases hc with rfl | rfl | rfl
      · have hu1 : u = 1 := by simpa using hu
        subst hu1
        constructor
        · intro hv1; have : v = 1 := by simpa using hv1
          subst this; exact ⟨⟨0, EtWalkInW.refl 1 (by decide)⟩, ⟨0, EtWalkInW.refl 1 (by decide)⟩⟩
        · rintro ⟨⟨_, hw⟩, _⟩; have := walk_in_witnessW_eq hw; subst this; simp
      · have hu2 : u = 2 := by simpa using hu
        subst hu2
        constructor
        · intro hv2; have : v = 2 := by simpa using hv2
          subst this; exact ⟨⟨0, EtWalkInW.refl 2 (by decide)⟩, ⟨0, EtWalkInW.refl 2 (by decide)⟩⟩
        · rintro ⟨⟨_, hw⟩, _⟩; have := walk_in_witnessW_eq hw; subst this; simp
      · have hu3 : u = 3 := by simpa using hu
        subst hu3
        constructor
        · intro hv3; have : v = 3 := by simpa using hv3
          subst this; exact ⟨⟨0, EtWalkInW.refl 3 (by decide)⟩, ⟨0, EtWalkInW.refl 3 (by decide)⟩⟩
        · rintro ⟨⟨_, hw⟩, _⟩; have := walk_in_witnessW_eq hw; subst this; simp
    · intro i j hi hj u hu v hv hedge _
      rcases hedge with ⟨huA, hvA, hpos⟩
      fin_cases u <;> fin_cases v <;>
        simp [witnessAnchors, etSanitizedWeightW, witnessW] at huA hvA hpos
  · refine ⟨?_, ?_, ?_, ?_, ?_⟩
    · intro comp hc
      simp only [witnessSCCs', List.mem_cons, List.not_mem_nil, or_false] at hc
      rcases hc with rfl | rfl <;> exact ⟨by decide, by decide⟩
    · intro v hv
      fin_cases v
      · exfalso; exact hv (by decide)
      · exact ⟨{1}, by decide, by decide⟩
      · exact ⟨{2, 3}, by decide, by decide⟩
      · exact ⟨{2, 3}, by decide, by decide⟩
    · intro i j hi hj hij
      simp only [witnessSCCs', List.length_cons, List.length_nil] at hi hj
      interval_cases i <;> interval_cases j <;>
        first | exact (hij rfl).elim | simp [witnessSCCs']
    · intro comp hc u hu v hv
      simp only [witnessSCCs', List.mem_cons, List.not_mem_nil, or_false] at hc
      rcases hc with rfl | rfl
      · have hu1 : u = 1 := by simpa using hu
        subst hu1
        constructor
        · intro hv1; have : v = 1 := by simpa using hv1
          subst this; exact ⟨⟨0, EtWalkInW.refl 1 (by decide)⟩, ⟨0, EtWalkInW.refl 1 (by decide)⟩⟩
        · rintro ⟨⟨_, hw⟩, _⟩; have := walk_in_witnessW'_from1 hw; subst this; simp
      · fin_cases u
        · exact absurd hu (by decide)
        · exact absurd hu (by decide)
        · fin_cases v
          · exact absurd (by decide : (0 : Fin 4) ∈ witnessAnchors) hv
          · constructor
            · intro h; exact absurd h (by decide)
            · rintro ⟨_, ⟨_, hw⟩⟩; exact absurd (walk_in_witnessW'_from1 hw) (by decide)
          · exact ⟨fun _ => ⟨⟨0, EtWalkInW.refl 2 (by decide)⟩, ⟨0, EtWalkInW.refl 2 (by decide)⟩⟩,
                   fun _ => by decide⟩
          · exact ⟨fun _ => ⟨reach_2_3_W', reach_3_2_W'⟩, fun _ => by decide⟩
        · fin_cases v
          · exact absurd (by decide : (0 : Fin 4) ∈ witnessAnchors) hv
          · constructor
            · intro h; exact absurd h (by decide)
            · rintro ⟨_, ⟨_, hw⟩⟩; exact absurd (walk_in_witnessW'_from1 hw) (by decide)
          · exact ⟨fun _ => ⟨reach_3_2_W', reach_2_3_W'⟩, fun _ => by decide⟩
          · exact ⟨fun _ => ⟨⟨0, EtWalkInW.refl 3 (by decide)⟩, ⟨0, EtWalkInW.refl 3 (by decide)⟩⟩,
                   fun _ => by decide⟩
    · intro i j hi hj u hu v hv hedge hij
      rcases hedge with ⟨huA, hvA, hpos⟩
      simp only [witnessSCCs', List.length_cons, List.length_nil] at hi hj
      interval_cases i <;> interval_cases j
      · exact (hij rfl).elim
      · have hu1 : u = 1 := by simpa [witnessSCCs'] using hu
        subst hu1
        fin_cases v <;> simp [witnessAnchors, etSanitizedWeightW, witnessW'] at hvA hpos
      · have hv1 : v = 1 := by simpa [witnessSCCs'] using hv
        subst hv1
        fin_cases u <;> simp [witnessAnchors, etSanitizedWeightW, witnessW'] at huA hpos
      · exact (hij rfl).elim
  · intro u hu
    fin_cases u
    · exact absurd (by decide : (0 : Fin 4) ∈ witnessAnchors) hu
    · simp [witnessW]
    · simp [witnessW]
    · simp [witnessW]
  · norm_num [witnessT, witnessT']
