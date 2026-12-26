-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Data.Fin.VecNotation
import Mathlib.Data.Real.Basic
import Mathlib.Tactic.FinCases

private def dot3 (u v : Fin 3 → ℝ) : ℝ :=
  u 0 * v 0 + u 1 * v 1 + u 2 * v 2

private def cross3Sq (u v : Fin 3 → ℝ) : ℝ :=
  (u 1 * v 2 - u 2 * v 1) ^ 2 +
  (u 2 * v 0 - u 0 * v 2) ^ 2 +
  (u 0 * v 1 - u 1 * v 0) ^ 2

private def Is010Coloring {n : ℕ} (v : Fin n → Fin 3 → ℝ) (c : Fin n → Bool) : Prop :=
  (∀ i j : Fin n, i ≠ j → dot3 (v i) (v j) = 0 → (c i = true ∨ c j = true)) ∧
  (∀ i j k : Fin n, i ≠ j → i ≠ k → j ≠ k →
    dot3 (v i) (v j) = 0 → dot3 (v i) (v k) = 0 → dot3 (v j) (v k) = 0 →
      (c i = false ∨ c j = false ∨ c k = false))

private def IsKSSet3D (n : ℕ) (v : Fin n → Fin 3 → ℝ) : Prop :=
  (∀ i : Fin n, dot3 (v i) (v i) ≠ 0) ∧
  (∀ i j : Fin n, i ≠ j → cross3Sq (v i) (v j) ≠ 0) ∧
  ¬ ∃ (c : Fin n → Bool), Is010Coloring v c

private def statementProp : Prop :=
  ∀ (n : ℕ), n ≤ 27 → ∀ (v : Fin n → Fin 3 → ℝ), ¬ IsKSSet3D n v

/-- Standard orthonormal triad in `ℝ^3` (`n = 3`), which IS `010`-colorable. -/
private def stdTriad : Fin 3 → Fin 3 → ℝ
  | ⟨0, _⟩, ⟨0, _⟩ => 1
  | ⟨1, _⟩, ⟨1, _⟩ => 1
  | ⟨2, _⟩, ⟨2, _⟩ => 1
  | _, _ => 0

/-- Integer coordinates of Conway & Kochen's 31-vector Kochen–Specker system in `ℝ^3`
    (`31` rays, `71` orthogonal edges, `17` orthogonal triads). -/
private def ck31Int (i : Fin 31) : Fin 3 → ℤ :=
  match i.val with
  | 0  => ![-1, -1,  2]
  | 1  => ![-1,  0,  2]
  | 2  => ![-1,  1,  2]
  | 3  => ![ 0, -1,  1]
  | 4  => ![ 0, -1,  2]
  | 5  => ![ 0,  0,  1]
  | 6  => ![ 0,  1,  2]
  | 7  => ![ 0,  1,  1]
  | 8  => ![ 1,  1,  1]
  | 9  => ![ 1, -1,  1]
  | 10 => ![ 1,  0,  1]
  | 11 => ![ 0,  2,  1]
  | 12 => ![ 0,  1,  0]
  | 13 => ![ 0,  2, -1]
  | 14 => ![-1,  2,  1]
  | 15 => ![-1,  2,  0]
  | 16 => ![-1,  2, -1]
  | 17 => ![ 1,  2,  1]
  | 18 => ![ 1,  2,  0]
  | 19 => ![ 1,  2, -1]
  | 20 => ![ 1,  1, -1]
  | 21 => ![ 1,  1,  0]
  | 22 => ![ 1, -1,  0]
  | 23 => ![ 2, -1,  0]
  | 24 => ![ 1,  0,  0]
  | 25 => ![ 2,  1,  0]
  | 26 => ![ 1, -1, -1]
  | 27 => ![ 1,  0, -1]
  | 28 => ![ 2, -1,  1]
  | 29 => ![ 2,  0,  1]
  | _  => ![ 2,  1,  1]

private def ck31Real (i : Fin 31) (k : Fin 3) : ℝ :=
  (ck31Int i k : ℝ)

private def dot3Int (u v : Fin 3 → ℤ) : ℤ :=
  u 0 * v 0 + u 1 * v 1 + u 2 * v 2

private def cross3SqInt (u v : Fin 3 → ℤ) : ℤ :=
  (u 1 * v 2 - u 2 * v 1) ^ 2 +
  (u 2 * v 0 - u 0 * v 2) ^ 2 +
  (u 0 * v 1 - u 1 * v 0) ^ 2

private lemma dot3_ck31_eq (i j : Fin 31) :
    dot3 (ck31Real i) (ck31Real j) = (dot3Int (ck31Int i) (ck31Int j) : ℝ) := by
  unfold dot3 dot3Int ck31Real
  push_cast
  rfl

private lemma cross3Sq_ck31_eq (i j : Fin 31) :
    cross3Sq (ck31Real i) (ck31Real j) = (cross3SqInt (ck31Int i) (ck31Int j) : ℝ) := by
  unfold cross3Sq cross3SqInt ck31Real
  push_cast
  rfl

private def isEdgeInt (i j : Fin 31) : Bool :=
  decide (i ≠ j ∧ dot3Int (ck31Int i) (ck31Int j) = 0)

private def isTriInt (i j k : Fin 31) : Bool :=
  isEdgeInt i j && isEdgeInt i k && isEdgeInt j k

/-- Machine-checked non-vacuity witness for `bidir-phys-kochen-specker-3d-sub-le27.lean`:
    (1) Proves the standard orthonormal triad (`n = 3 ≤ 27`) is `010`-colorable (`¬ IsKSSet3D 3 stdTriad`);
    (2) Proves Conway & Kochen's exact 31-vector system satisfies `IsKSSet3D 31 ck31Real`,
        certifying `IsKSSet3D` is non-vacuously inhabited above the `n ≤ 27` threshold. -/
theorem nonvacuous_kochen_specker_3d_sub_le27 :
    ¬ IsKSSet3D 3 stdTriad ∧ IsKSSet3D 31 ck31Real := by
  constructor
  · intro hKS
    apply hKS.2.2
    refine ⟨fun i => if i = 0 then false else true, ?_, ?_⟩
    · intro i j hij _
      fin_cases i <;> fin_cases j <;> simp_all
    · intro i j k hij hik hjk _ _ _
      fin_cases i <;> fin_cases j <;> fin_cases k <;> simp_all
  · refine ⟨?_, ?_, ?_⟩
    · intro i
      rw [dot3_ck31_eq]
      have h : dot3Int (ck31Int i) (ck31Int i) ≠ 0 := by
        revert i; decide
      exact Int.cast_ne_zero.mpr h
    · intro i j hij
      rw [cross3Sq_ck31_eq]
      have h : cross3SqInt (ck31Int i) (ck31Int j) ≠ 0 := by
        revert i j hij; decide
      exact Int.cast_ne_zero.mpr h
    · rintro ⟨c, hEdge, hTri⟩
      have force_edge : ∀ (i j : Fin 31), isEdgeInt i j = true → c i = false → c j = true := by
        intro i j hij hci
        have ⟨hne, hdot⟩ := of_decide_eq_true hij
        have hdotR : dot3 (ck31Real i) (ck31Real j) = 0 := by
          rw [dot3_ck31_eq, hdot]; simp
        rcases hEdge i j hne hdotR with h1 | h2
        · rw [hci] at h1; cases h1
        · exact h2
      have bad_edge : ∀ (i j : Fin 31), isEdgeInt i j = true → c i = false → c j = false → False := by
        intro i j hij hci hcj
        have ht := force_edge i j hij hci
        rw [hcj] at ht; cases ht
      have tri_clause : ∀ (i j k : Fin 31), isTriInt i j k = true →
          c i = false ∨ c j = false ∨ c k = false := by
        intro i j k hijk
        simp only [isTriInt, Bool.and_eq_true] at hijk
        rcases hijk with ⟨⟨hij, hik⟩, hjk⟩
        have ⟨hne1, hd1⟩ := of_decide_eq_true hij
        have ⟨hne2, hd2⟩ := of_decide_eq_true hik
        have ⟨hne3, hd3⟩ := of_decide_eq_true hjk
        exact hTri i j k hne1 hne2 hne3
          (by rw [dot3_ck31_eq, hd1]; simp)
          (by rw [dot3_ck31_eq, hd2]; simp)
          (by rw [dot3_ck31_eq, hd3]; simp)
      have force_tri1 : ∀ (i j k : Fin 31), isTriInt i j k = true → c j = true → c k = true → c i = false := by
        intro i j k hijk hj hk
        rcases tri_clause i j k hijk with h1 | h2 | h3
        · exact h1
        · rw [hj] at h2; cases h2
        · rw [hk] at h3; cases h3
      have force_tri2 : ∀ (i j k : Fin 31), isTriInt i j k = true → c i = true → c k = true → c j = false := by
        intro i j k hijk hi hk
        rcases tri_clause i j k hijk with h1 | h2 | h3
        · rw [hi] at h1; cases h1
        · exact h2
        · rw [hk] at h3; cases h3
      have force_tri3 : ∀ (i j k : Fin 31), isTriInt i j k = true → c i = true → c j = true → c k = false := by
        intro i j k hijk hi hj
        rcases tri_clause i j k hijk with h1 | h2 | h3
        · rw [hi] at h1; cases h1
        · rw [hj] at h2; cases h2
        · exact h3
      have bad_tri : ∀ (i j k : Fin 31), isTriInt i j k = true → c i = true → c j = true → c k = true → False := by
        intro i j k hijk hi hj hk
        have hf := force_tri3 i j k hijk hi hj
        rw [hk] at hf; cases hf
      -- 15-node unit-propagation refutation of 010-colorability for Conway-Kochen 31
      cases h5 : c 5
      · have h12 : c 12 = true := force_edge 5 12 (by decide) h5
        have h15 : c 15 = true := force_edge 5 15 (by decide) h5
        have h18 : c 18 = true := force_edge 5 18 (by decide) h5
        have h21 : c 21 = true := force_edge 5 21 (by decide) h5
        have h22 : c 22 = true := force_edge 5 22 (by decide) h5
        have h23 : c 23 = true := force_edge 5 23 (by decide) h5
        have h24 : c 24 = true := force_edge 5 24 (by decide) h5
        have h25 : c 25 = true := force_edge 5 25 (by decide) h5
        cases h10 : c 10
        · have h14 : c 14 = true := force_edge 10 14 (by decide) h10
          have h19 : c 19 = true := force_edge 10 19 (by decide) h10
          have h20 : c 20 = true := force_edge 10 20 (by decide) h10
          have h26 : c 26 = true := force_edge 10 26 (by decide) h10
          have h27 : c 27 = true := force_edge 10 27 (by decide) h10
          cases h3 : c 3
          · have h7 : c 7 = true := force_edge 3 7 (by decide) h3
            have h8 : c 8 = true := force_edge 3 8 (by decide) h3
            have h30 : c 30 = true := force_edge 3 30 (by decide) h3
            have h0 : c 0 = false := force_tri1 0 8 22 (by decide) h8 h22
            have h28 : c 28 = false := force_tri3 7 20 28 (by decide) h7 h20
            have h16 : c 16 = false := force_tri2 8 16 27 (by decide) h8 h27
            have h11 : c 11 = true := force_edge 0 11 (by decide) h0
            have h29 : c 29 = true := force_edge 0 29 (by decide) h0
            have h6 : c 6 = true := force_edge 16 6 (by decide) h16
            have h1 : c 1 = true := force_edge 28 1 (by decide) h28
            exact bad_tri 1 12 29 (by decide) h1 h12 h29
          · have h7 : c 7 = false := force_tri2 3 7 24 (by decide) h3 h24
            have h30 : c 30 = false := force_tri3 3 26 30 (by decide) h3 h26
            have h9 : c 9 = true := force_edge 7 9 (by decide) h7
            have h28 : c 28 = true := force_edge 7 28 (by decide) h7
            have h1 : c 1 = true := force_edge 30 1 (by decide) h30
            have h29 : c 29 = false := force_tri3 1 12 29 (by decide) h1 h12
            have h2 : c 2 = false := force_tri1 2 9 21 (by decide) h9 h21
            have h17 : c 17 = false := force_tri2 9 17 27 (by decide) h9 h27
            have h13 : c 13 = true := force_edge 2 13 (by decide) h2
            exact bad_edge 2 29 (by decide) h2 h29
        · have h27 : c 27 = false := force_tri3 10 12 27 (by decide) h10 h12
          have h8 : c 8 = true := force_edge 27 8 (by decide) h27
          have h9 : c 9 = true := force_edge 27 9 (by decide) h27
          have h16 : c 16 = true := force_edge 27 16 (by decide) h27
          have h17 : c 17 = true := force_edge 27 17 (by decide) h27
          have h0 : c 0 = false := force_tri1 0 8 22 (by decide) h8 h22
          have h2 : c 2 = false := force_tri1 2 9 21 (by decide) h9 h21
          have h11 : c 11 = true := force_edge 0 11 (by decide) h0
          have h29 : c 29 = true := force_edge 0 29 (by decide) h0
          have h13 : c 13 = true := force_edge 2 13 (by decide) h2
          have h1 : c 1 = false := force_tri1 1 12 29 (by decide) h12 h29
          have h4 : c 4 = false := force_tri1 4 11 24 (by decide) h11 h24
          have h6 : c 6 = false := force_tri1 6 13 24 (by decide) h13 h24
          have h28 : c 28 = true := force_edge 1 28 (by decide) h1
          have h30 : c 30 = true := force_edge 1 30 (by decide) h1
          have h14 : c 14 = true := force_edge 4 14 (by decide) h4
          have h19 : c 19 = true := force_edge 6 19 (by decide) h6
          have h20 : c 20 = false := force_tri3 10 14 20 (by decide) h10 h14
          have h26 : c 26 = false := force_tri3 10 19 26 (by decide) h10 h19
          have h7 : c 7 = true := force_edge 20 7 (by decide) h20
          have h3 : c 3 = true := force_edge 26 3 (by decide) h26
          exact bad_tri 3 7 24 (by decide) h3 h7 h24
      · cases h24 : c 24
        · have h3 : c 3 = true := force_edge 24 3 (by decide) h24
          have h4 : c 4 = true := force_edge 24 4 (by decide) h24
          have h6 : c 6 = true := force_edge 24 6 (by decide) h24
          have h7 : c 7 = true := force_edge 24 7 (by decide) h24
          have h11 : c 11 = true := force_edge 24 11 (by decide) h24
          have h12 : c 12 = true := force_edge 24 12 (by decide) h24
          have h13 : c 13 = true := force_edge 24 13 (by decide) h24
          cases h10 : c 10
          · have h14 : c 14 = true := force_edge 10 14 (by decide) h10
            have h19 : c 19 = true := force_edge 10 19 (by decide) h10
            have h20 : c 20 = true := force_edge 10 20 (by decide) h10
            have h26 : c 26 = true := force_edge 10 26 (by decide) h10
            have h27 : c 27 = true := force_edge 10 27 (by decide) h10
            have h30 : c 30 = false := force_tri3 3 26 30 (by decide) h3 h26
            have h28 : c 28 = false := force_tri3 7 20 28 (by decide) h7 h20
            have h1 : c 1 = true := force_edge 28 1 (by decide) h28
            have h18 : c 18 = true := force_edge 28 18 (by decide) h28
            have h15 : c 15 = true := force_edge 30 15 (by decide) h30
            have h29 : c 29 = false := force_tri3 1 12 29 (by decide) h1 h12
            have h25 : c 25 = false := force_tri3 5 15 25 (by decide) h5 h15
            have h23 : c 23 = false := force_tri3 5 18 23 (by decide) h5 h18
            have h17 : c 17 = true := force_edge 23 17 (by decide) h23
            have h16 : c 16 = true := force_edge 25 16 (by decide) h25
            have h0 : c 0 = true := force_edge 29 0 (by decide) h29
            have h2 : c 2 = true := force_edge 29 2 (by decide) h29
            have h8 : c 8 = false := force_tri1 8 16 27 (by decide) h16 h27
            have h9 : c 9 = false := force_tri1 9 17 27 (by decide) h17 h27
            have h22 : c 22 = true := force_edge 8 22 (by decide) h8
            have h21 : c 21 = true := force_edge 9 21 (by decide) h9
            exact bad_tri 5 21 22 (by decide) h5 h21 h22
          · have h27 : c 27 = false := force_tri3 10 12 27 (by decide) h10 h12
            have h8 : c 8 = true := force_edge 27 8 (by decide) h27
            have h9 : c 9 = true := force_edge 27 9 (by decide) h27
            have h16 : c 16 = true := force_edge 27 16 (by decide) h27
            have h17 : c 17 = true := force_edge 27 17 (by decide) h27
            cases h20 : c 20
            · have h14 : c 14 = true := force_edge 20 14 (by decide) h20
              have h22 : c 22 = true := force_edge 20 22 (by decide) h20
              have h28 : c 28 = true := force_edge 20 28 (by decide) h20
              have h0 : c 0 = false := force_tri1 0 8 22 (by decide) h8 h22
              have h21 : c 21 = false := force_tri2 5 21 22 (by decide) h5 h22
              have h29 : c 29 = true := force_edge 0 29 (by decide) h0
              have h2 : c 2 = true := force_edge 21 2 (by decide) h21
              have h26 : c 26 = true := force_edge 21 26 (by decide) h21
              have h1 : c 1 = false := force_tri1 1 12 29 (by decide) h12 h29
              have h30 : c 30 = false := force_tri3 3 26 30 (by decide) h3 h26
              have h19 : c 19 = false := force_tri2 10 19 26 (by decide) h10 h26
              exact bad_edge 1 30 (by decide) h1 h30
            · have h28 : c 28 = false := force_tri3 7 20 28 (by decide) h7 h20
              have h14 : c 14 = false := force_tri2 10 14 20 (by decide) h10 h20
              have h25 : c 25 = true := force_edge 14 25 (by decide) h14
              have h1 : c 1 = true := force_edge 28 1 (by decide) h28
              have h18 : c 18 = true := force_edge 28 18 (by decide) h28
              have h29 : c 29 = false := force_tri3 1 12 29 (by decide) h1 h12
              have h15 : c 15 = false := force_tri2 5 15 25 (by decide) h5 h25
              have h23 : c 23 = false := force_tri3 5 18 23 (by decide) h5 h18
              have h30 : c 30 = true := force_edge 15 30 (by decide) h15
              have h19 : c 19 = true := force_edge 23 19 (by decide) h23
              have h0 : c 0 = true := force_edge 29 0 (by decide) h29
              have h2 : c 2 = true := force_edge 29 2 (by decide) h29
              have h22 : c 22 = false := force_tri3 0 8 22 (by decide) h0 h8
              have h21 : c 21 = false := force_tri3 2 9 21 (by decide) h2 h9
              have h26 : c 26 = false := force_tri2 3 26 30 (by decide) h3 h30
              exact bad_edge 21 22 (by decide) h21 h22
        · have h12 : c 12 = false := force_tri2 5 12 24 (by decide) h5 h24
          have h1 : c 1 = true := force_edge 12 1 (by decide) h12
          have h10 : c 10 = true := force_edge 12 10 (by decide) h12
          have h27 : c 27 = true := force_edge 12 27 (by decide) h12
          have h29 : c 29 = true := force_edge 12 29 (by decide) h12
          cases h3 : c 3
          · have h7 : c 7 = true := force_edge 3 7 (by decide) h3
            have h8 : c 8 = true := force_edge 3 8 (by decide) h3
            have h26 : c 26 = true := force_edge 3 26 (by decide) h3
            have h30 : c 30 = true := force_edge 3 30 (by decide) h3
            have h16 : c 16 = false := force_tri2 8 16 27 (by decide) h8 h27
            have h19 : c 19 = false := force_tri2 10 19 26 (by decide) h10 h26
            have h6 : c 6 = true := force_edge 16 6 (by decide) h16
            have h25 : c 25 = true := force_edge 16 25 (by decide) h16
            have h23 : c 23 = true := force_edge 19 23 (by decide) h19
            have h15 : c 15 = false := force_tri2 5 15 25 (by decide) h5 h25
            have h18 : c 18 = false := force_tri2 5 18 23 (by decide) h5 h23
            have h13 : c 13 = false := force_tri2 6 13 24 (by decide) h6 h24
            have h2 : c 2 = true := force_edge 13 2 (by decide) h13
            have h28 : c 28 = true := force_edge 18 28 (by decide) h18
            have h20 : c 20 = false := force_tri2 7 20 28 (by decide) h7 h28
            have h14 : c 14 = true := force_edge 20 14 (by decide) h20
            have h22 : c 22 = true := force_edge 20 22 (by decide) h20
            have h0 : c 0 = false := force_tri1 0 8 22 (by decide) h8 h22
            have h21 : c 21 = false := force_tri2 5 21 22 (by decide) h5 h22
            have h11 : c 11 = true := force_edge 0 11 (by decide) h0
            have h9 : c 9 = true := force_edge 21 9 (by decide) h21
            have h4 : c 4 = false := force_tri1 4 11 24 (by decide) h11 h24
            have h17 : c 17 = false := force_tri2 9 17 27 (by decide) h9 h27
            exact bad_edge 4 17 (by decide) h4 h17
          · have h7 : c 7 = false := force_tri2 3 7 24 (by decide) h3 h24
            have h9 : c 9 = true := force_edge 7 9 (by decide) h7
            have h20 : c 20 = true := force_edge 7 20 (by decide) h7
            have h28 : c 28 = true := force_edge 7 28 (by decide) h7
            have h17 : c 17 = false := force_tri2 9 17 27 (by decide) h9 h27
            have h14 : c 14 = false := force_tri2 10 14 20 (by decide) h10 h20
            have h4 : c 4 = true := force_edge 14 4 (by decide) h14
            have h25 : c 25 = true := force_edge 14 25 (by decide) h14
            have h23 : c 23 = true := force_edge 17 23 (by decide) h17
            have h11 : c 11 = false := force_tri2 4 11 24 (by decide) h4 h24
            have h15 : c 15 = false := force_tri2 5 15 25 (by decide) h5 h25
            have h18 : c 18 = false := force_tri2 5 18 23 (by decide) h5 h23
            have h0 : c 0 = true := force_edge 11 0 (by decide) h11
            have h30 : c 30 = true := force_edge 15 30 (by decide) h15
            have h26 : c 26 = false := force_tri2 3 26 30 (by decide) h3 h30
            have h19 : c 19 = true := force_edge 26 19 (by decide) h26
            have h21 : c 21 = true := force_edge 26 21 (by decide) h26
            have h2 : c 2 = false := force_tri1 2 9 21 (by decide) h9 h21
            have h22 : c 22 = false := force_tri3 5 21 22 (by decide) h5 h21
            have h13 : c 13 = true := force_edge 2 13 (by decide) h2
            have h8 : c 8 = true := force_edge 22 8 (by decide) h22
            have h6 : c 6 = false := force_tri1 6 13 24 (by decide) h13 h24
            have h16 : c 16 = false := force_tri2 8 16 27 (by decide) h8 h27
            exact bad_edge 6 16 (by decide) h6 h16

/-- Check #4 triviality probe: neither `statementProp` nor `¬ statementProp` closes by `simp`. -/
theorem check4_nontrivial : True := by
  fail_if_success (have _ : statementProp := by simp)
  fail_if_success (have _ : ¬ statementProp := by simp)
  trivial
