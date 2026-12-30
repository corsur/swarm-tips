-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Algebra.MvPolynomial.Basic
import Mathlib.Algebra.MvPolynomial.Monad
import Mathlib.Algebra.MvPolynomial.PDeriv
import Mathlib.Algebra.MvPolynomial.CommRing
import Mathlib.Algebra.MvPolynomial.Degrees
import Mathlib.Algebra.MvPolynomial.Equiv
import Mathlib.Algebra.Polynomial.Basic
import Mathlib.Algebra.Polynomial.Derivative
import Mathlib.Algebra.Polynomial.Degree.Defs
import Mathlib.Data.Complex.Basic
import Mathlib.Data.Rat.Cast.Defs
import Mathlib.Algebra.Algebra.Rat
import Mathlib.LinearAlgebra.Basis.VectorSpace
import Mathlib.RingTheory.MvPolynomial.Homogeneous
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.LinearCombination
import Mathlib.Tactic.NormNum
import Mathlib.Tactic.Ring
import SwarmProofs.Chains.PlanarJacobian.Defs.V1

/-!
# Master Upward Reductions: Planar Jacobian Conjecture (`n = 2`, Keller 1939)

Zero-`sorry` Lean 4 kernel verification of the four Track 6 upward reductions linking
`SwarmProofs.Chains.PlanarJacobian.Defs.V1` to the live Planar Jacobian Conjecture
(`open-alggeom-planar-jacobian.lean`):
1. `degree_divisibility_implies_planar_jacobian : DegreeDivisibilityJC → PlanarJacobianFull`
   (completely elementary zero-`sorry` proof via scaling normalization, strong induction on
   `P.totalDegree + Q.totalDegree`, Euler's homogeneous identity, univariate dehomogenization
   Wronskian proportionality over char `0`, and elementary shear degree reduction);
2. `bbr2_and_injective_imply_full : BBR2 → PlanarJacobianInjective → PlanarJacobianFull`;
3. `full_implies_over_q : PlanarJacobianFull → PlanarJacobianOverQ`
   (via `ℚ`-linear retraction `π : ℂ →ₗ[ℚ] ℚ` and inverse uniqueness);
4. `lefschetz_and_over_q_imply_full : LefschetzQToC → PlanarJacobianOverQ → PlanarJacobianFull`.
-/

-- ============================================================================
-- 1. Composition & Jacobian Algebra Helpers
-- ============================================================================

private lemma polyComp2R_X0 {R : Type*} [CommSemiring R] (f g : MvPolynomial (Fin 2) R) :
    polyComp2R f g (MvPolynomial.X 0) = f := by
  simp [polyComp2R]

private lemma polyComp2R_X1 {R : Type*} [CommSemiring R] (f g : MvPolynomial (Fin 2) R) :
    polyComp2R f g (MvPolynomial.X 1) = g := by
  simp [polyComp2R]

private lemma polyComp2R_id {R : Type*} [CommSemiring R] (h : MvPolynomial (Fin 2) R) :
    polyComp2R (MvPolynomial.X 0) (MvPolynomial.X 1) h = h := by
  unfold polyComp2R
  have hvec : (![MvPolynomial.X (0 : Fin 2), MvPolynomial.X (1 : Fin 2)] :
      Fin 2 → MvPolynomial (Fin 2) R) = MvPolynomial.X := by
    funext i; fin_cases i <;> rfl
  rw [hvec, MvPolynomial.bind₁_X_left]
  rfl

private lemma polyComp2R_assoc {R : Type*} [CommSemiring R]
    (f g u v h : MvPolynomial (Fin 2) R) :
    polyComp2R f g (polyComp2R u v h) =
      polyComp2R (polyComp2R f g u) (polyComp2R f g v) h := by
  unfold polyComp2R
  have hfn : (fun i : Fin 2 => (MvPolynomial.bind₁ ![f, g]) (![u, v] i)) =
      ![(MvPolynomial.bind₁ ![f, g]) u, (MvPolynomial.bind₁ ![f, g]) v] := by
    funext i; fin_cases i <;> rfl
  rw [MvPolynomial.bind₁_bind₁, hfn]

private lemma hasPolyInverse2_scale {P Q : MvPolynomial (Fin 2) ℂ} {c : ℂ} (hc : c ≠ 0) :
    HasPolyInverse2 (MvPolynomial.C c⁻¹ * P) Q → HasPolyInverse2 P Q := by
  rintro ⟨R₁, S₁, hR₁, hS₁, hP₁, hQ₁⟩
  let R := polyComp2 (MvPolynomial.C c⁻¹ * MvPolynomial.X 0) (MvPolynomial.X 1) R₁
  let S := polyComp2 (MvPolynomial.C c⁻¹ * MvPolynomial.X 0) (MvPolynomial.X 1) S₁
  have hcompP : polyComp2 P Q (MvPolynomial.C c⁻¹ * MvPolynomial.X 0) = MvPolynomial.C c⁻¹ * P := by
    simp [polyComp2, polyComp2R]
  have hcompQ : polyComp2 P Q (MvPolynomial.X 1) = Q := by
    simp [polyComp2, polyComp2R]
  refine ⟨R, S, ?_, ?_, ?_, ?_⟩
  · change polyComp2R P Q (polyComp2R (MvPolynomial.C c⁻¹ * MvPolynomial.X 0) (MvPolynomial.X 1) R₁) = _
    rw [polyComp2R_assoc, show polyComp2R P Q (MvPolynomial.C c⁻¹ * MvPolynomial.X 0) = MvPolynomial.C c⁻¹ * P from hcompP,
      show polyComp2R P Q (MvPolynomial.X 1) = Q from hcompQ]
    exact hR₁
  · change polyComp2R P Q (polyComp2R (MvPolynomial.C c⁻¹ * MvPolynomial.X 0) (MvPolynomial.X 1) S₁) = _
    rw [polyComp2R_assoc, show polyComp2R P Q (MvPolynomial.C c⁻¹ * MvPolynomial.X 0) = MvPolynomial.C c⁻¹ * P from hcompP,
      show polyComp2R P Q (MvPolynomial.X 1) = Q from hcompQ]
    exact hS₁
  · have hstep : polyComp2R R S (MvPolynomial.C c⁻¹ * P) =
        MvPolynomial.C c⁻¹ * MvPolynomial.X 0 := by
      have := congrArg (polyComp2R (MvPolynomial.C c⁻¹ * MvPolynomial.X 0) (MvPolynomial.X 1)) hP₁
      rw [polyComp2R_assoc] at this
      simpa [R, S, polyComp2, polyComp2R_X0] using this
    have hmul : polyComp2R R S (MvPolynomial.C c⁻¹ * P) =
        MvPolynomial.C c⁻¹ * polyComp2R R S P := by
      simp [polyComp2R]
    rw [hmul] at hstep
    have hmulc := congrArg (fun x => MvPolynomial.C c * x) hstep
    simp only [← mul_assoc, ← map_mul, mul_inv_cancel₀ hc, map_one, one_mul] at hmulc
    exact hmulc
  · have := congrArg (polyComp2R (MvPolynomial.C c⁻¹ * MvPolynomial.X 0) (MvPolynomial.X 1)) hQ₁
    rw [polyComp2R_assoc] at this
    simpa [R, S, polyComp2, polyComp2R_X1] using this

private lemma hasPolyInverse2_swap {P Q : MvPolynomial (Fin 2) ℂ} :
    HasPolyInverse2 Q (-P) → HasPolyInverse2 P Q := by
  rintro ⟨R₁, S₁, hR₁, hS₁, hQ₁, hP₁⟩
  let R := polyComp2 (MvPolynomial.X 1) (-MvPolynomial.X 0) R₁
  let S := polyComp2 (MvPolynomial.X 1) (-MvPolynomial.X 0) S₁
  have h1 : polyComp2R P Q (MvPolynomial.X 1) = Q := by simp [polyComp2R]
  have h2 : polyComp2R P Q (-MvPolynomial.X 0) = -P := by simp [polyComp2R]
  refine ⟨R, S, ?_, ?_, ?_, ?_⟩
  · change polyComp2R P Q (polyComp2R (MvPolynomial.X 1) (-MvPolynomial.X 0) R₁) = _
    rw [polyComp2R_assoc, h1, h2]; exact hR₁
  · change polyComp2R P Q (polyComp2R (MvPolynomial.X 1) (-MvPolynomial.X 0) S₁) = _
    rw [polyComp2R_assoc, h1, h2]; exact hS₁
  · have h := congrArg (polyComp2R (MvPolynomial.X 1) (-MvPolynomial.X 0)) hP₁
    rw [polyComp2R_assoc] at h
    have hneg : polyComp2R R S (-P) = -polyComp2R R S P := by simp [polyComp2R]
    have hX : polyComp2R (MvPolynomial.X 1) (-MvPolynomial.X 0) (MvPolynomial.X (1 : Fin 2) : MvPolynomial (Fin 2) ℂ) =
        -MvPolynomial.X 0 := by
      simp [polyComp2R]
    change polyComp2R R S (-P) =
        polyComp2R (MvPolynomial.X 1) (-MvPolynomial.X 0) (MvPolynomial.X (1 : Fin 2)) at h
    rw [hneg, hX] at h
    exact neg_inj.mp h
  · have h := congrArg (polyComp2R (MvPolynomial.X 1) (-MvPolynomial.X 0)) hQ₁
    rw [polyComp2R_assoc] at h
    have hX : polyComp2R (MvPolynomial.X (1 : Fin 2) : MvPolynomial (Fin 2) ℂ) (-MvPolynomial.X 0)
        (MvPolynomial.X (0 : Fin 2)) = MvPolynomial.X 1 := by
      simp [polyComp2R]
    simpa [R, S, polyComp2, hX] using h

private lemma hasPolyInverse2_shear {P Q : MvPolynomial (Fin 2) ℂ} (lam : ℂ) (k : ℕ) :
    HasPolyInverse2 P (Q - MvPolynomial.C lam * P ^ k) → HasPolyInverse2 P Q := by
  rintro ⟨R₁, S₁, hR₁, hS₁, hP₁, hQ₁⟩
  let τ0 : MvPolynomial (Fin 2) ℂ := MvPolynomial.X 0
  let τ1 : MvPolynomial (Fin 2) ℂ := MvPolynomial.X 1 - MvPolynomial.C lam * (MvPolynomial.X 0) ^ k
  let R := polyComp2 τ0 τ1 R₁
  let S := polyComp2 τ0 τ1 S₁
  have h1 : polyComp2R P Q τ0 = P := by simp [polyComp2R, τ0]
  have h2 : polyComp2R P Q τ1 = Q - MvPolynomial.C lam * P ^ k := by simp [polyComp2R, τ1]
  refine ⟨R, S, ?_, ?_, ?_, ?_⟩
  · change polyComp2R P Q (polyComp2R τ0 τ1 R₁) = _
    rw [polyComp2R_assoc, h1, h2]; exact hR₁
  · change polyComp2R P Q (polyComp2R τ0 τ1 S₁) = _
    rw [polyComp2R_assoc, h1, h2]; exact hS₁
  · have h := congrArg (polyComp2R τ0 τ1) hP₁
    rw [polyComp2R_assoc] at h
    simpa [R, S, polyComp2, τ0, polyComp2R_X0] using h
  · have hP : polyComp2R R S P = MvPolynomial.X 0 := by
      have h := congrArg (polyComp2R τ0 τ1) hP₁
      rw [polyComp2R_assoc] at h
      simpa [R, S, polyComp2, τ0, polyComp2R_X0] using h
    have h := congrArg (polyComp2R τ0 τ1) hQ₁
    rw [polyComp2R_assoc] at h
    have hsub : polyComp2R R S (Q - MvPolynomial.C lam * P ^ k) =
        polyComp2R R S Q - MvPolynomial.C lam * (polyComp2R R S P) ^ k := by
      simp [polyComp2R]
    change polyComp2R R S (Q - MvPolynomial.C lam * P ^ k) =
        polyComp2R τ0 τ1 (MvPolynomial.X (1 : Fin 2)) at h
    rw [hsub, hP, polyComp2R_X1] at h
    dsimp [τ1] at h
    exact sub_left_inj.mp (by linear_combination h)

private lemma jacobianDet2_scale (c : ℂ) (P Q : MvPolynomial (Fin 2) ℂ) :
    jacobianDet2 (MvPolynomial.C c * P) Q = MvPolynomial.C c * jacobianDet2 P Q := by
  unfold jacobianDet2 jacobianDet2R
  simp
  ring

private lemma jacobianDet2_swap (P Q : MvPolynomial (Fin 2) ℂ) :
    jacobianDet2 Q (-P) = jacobianDet2 P Q := by
  unfold jacobianDet2 jacobianDet2R
  simp
  ring

private lemma pderiv_pow_poly (i : Fin 2) (P : MvPolynomial (Fin 2) ℂ) (k : ℕ) :
    MvPolynomial.pderiv i (P ^ k) = (k : MvPolynomial (Fin 2) ℂ) * P ^ (k - 1) * MvPolynomial.pderiv i P := by
  induction k with
  | zero => simp
  | succ k ih =>
    rw [pow_succ, Derivation.leibniz, ih]
    cases k with
    | zero => simp
    | succ k =>
      simp only [Nat.add_sub_cancel]
      push_cast
      rw [pow_succ]
      ring

private lemma jacobianDet2_shear (P Q : MvPolynomial (Fin 2) ℂ) (lam : ℂ) (k : ℕ) :
    jacobianDet2 P (Q - MvPolynomial.C lam * P ^ k) = jacobianDet2 P Q := by
  unfold jacobianDet2 jacobianDet2R
  simp only [map_sub, MvPolynomial.pderiv_C_mul, pderiv_pow_poly]
  ring

private lemma totalDegree_pos_of_jacobianDet2_eq_one {P Q : MvPolynomial (Fin 2) ℂ}
    (hdet : jacobianDet2 P Q = 1) : 1 ≤ P.totalDegree ∧ 1 ≤ Q.totalDegree := by
  constructor
  · by_contra h0
    have hP0 : P.totalDegree = 0 := by omega
    have hPeq : P = MvPolynomial.C (MvPolynomial.coeff 0 P) :=
      MvPolynomial.totalDegree_eq_zero_iff_eq_C.mp hP0
    rw [hPeq] at hdet
    unfold jacobianDet2 jacobianDet2R at hdet
    simp at hdet
  · by_contra h0
    have hQ0 : Q.totalDegree = 0 := by omega
    have hQeq : Q = MvPolynomial.C (MvPolynomial.coeff 0 Q) :=
      MvPolynomial.totalDegree_eq_zero_iff_eq_C.mp hQ0
    rw [hQeq] at hdet
    unfold jacobianDet2 jacobianDet2R at hdet
    simp at hdet

-- ============================================================================
-- 2. Base Case: Affine Maps (`P.totalDegree = 1 ∧ Q.totalDegree = 1`)
-- ============================================================================

private lemma affine_form_of_totalDegree_le_one (F : MvPolynomial (Fin 2) ℂ)
    (hdeg : F.totalDegree ≤ 1) :
    ∃ a₀ a₁ a₂ : ℂ,
      F = MvPolynomial.C a₀ + MvPolynomial.C a₁ * MvPolynomial.X 0 +
          MvPolynomial.C a₂ * MvPolynomial.X 1 := by
  let s0 : Fin 2 →₀ ℕ := 0
  let s1 : Fin 2 →₀ ℕ := Finsupp.single 0 1
  let s2 : Fin 2 →₀ ℕ := Finsupp.single 1 1
  refine ⟨MvPolynomial.coeff s0 F, MvPolynomial.coeff s1 F, MvPolynomial.coeff s2 F, ?_⟩
  ext m
  have hsum : m 0 + m 1 = m.sum (fun _ e => e) := by
    rw [Finsupp.sum_fintype _ _ (fun _ => rfl), Fin.sum_univ_two]
  by_cases hm : m 0 + m 1 ≤ 1
  · have hcases : m = s0 ∨ m = s1 ∨ m = s2 := by
      by_cases h0 : m 0 = 0
      · by_cases h1 : m 1 = 0
        · left; ext i; fin_cases i <;> simp [s0, h0, h1]
        · right; right; ext i; fin_cases i <;> simp [s2, h0]; omega
      · right; left; ext i; fin_cases i <;> simp [s1] <;> omega
    have h01 : s0 ≠ s1 := by
      intro h; have := congrArg (fun f : Fin 2 →₀ ℕ => f 0) h; simp [s0, s1] at this
    have h02 : s0 ≠ s2 := by
      intro h; have := congrArg (fun f : Fin 2 →₀ ℕ => f 1) h; simp [s0, s2] at this
    have h12 : s1 ≠ s2 := by
      intro h; have := congrArg (fun f : Fin 2 →₀ ℕ => f 0) h; simp [s1, s2] at this
    rcases hcases with rfl | rfl | rfl
    · simp [MvPolynomial.coeff_add, MvPolynomial.coeff_C_mul, MvPolynomial.coeff_C,
        MvPolynomial.coeff_X, s0, s1, s2, h01, h02, Ne.symm h01, Ne.symm h02]
    · simp [MvPolynomial.coeff_add, MvPolynomial.coeff_C_mul, MvPolynomial.coeff_C,
        MvPolynomial.coeff_X, s0, s1, s2, h01, h12, Ne.symm h01, Ne.symm h12]
    · simp [MvPolynomial.coeff_add, MvPolynomial.coeff_C_mul, MvPolynomial.coeff_C,
        MvPolynomial.coeff_X, s0, s1, s2, h02, h12, Ne.symm h02, Ne.symm h12]
  · have hne0 : m ≠ s0 := by intro h; subst h; simp [s0] at hm
    have hne1 : m ≠ s1 := by intro h; subst h; simp [s1] at hm
    have hne2 : m ≠ s2 := by intro h; subst h; simp [s2] at hm
    have hFm : MvPolynomial.coeff m F = 0 := by
      by_contra hnz
      have hmem : m ∈ F.support := MvPolynomial.mem_support_iff.mpr hnz
      have hle : m.sum (fun _ e => e) ≤ F.totalDegree := MvPolynomial.le_totalDegree hmem
      omega
    rw [hFm]
    simp [MvPolynomial.coeff_add, MvPolynomial.coeff_C_mul, MvPolynomial.coeff_C,
      MvPolynomial.coeff_X, s0, s1, s2, Ne.symm hne0, Ne.symm hne1, Ne.symm hne2]

private lemma affine_hasPolyInverse2 {P Q : MvPolynomial (Fin 2) ℂ}
    (hP : P.totalDegree ≤ 1) (hQ : Q.totalDegree ≤ 1) (hdet : jacobianDet2 P Q = 1) :
    HasPolyInverse2 P Q := by
  rcases affine_form_of_totalDegree_le_one P hP with ⟨a₀, a₁, a₂, rfl⟩
  rcases affine_form_of_totalDegree_le_one Q hQ with ⟨b₀, b₁, b₂, rfl⟩
  have hdetC : a₁ * b₂ - a₂ * b₁ = 1 := by
    have h0 : MvPolynomial.pderiv (0 : Fin 2)
        (MvPolynomial.C a₀ + MvPolynomial.C a₁ * MvPolynomial.X 0 + MvPolynomial.C a₂ * MvPolynomial.X 1) =
        MvPolynomial.C a₁ := by simp
    have h1 : MvPolynomial.pderiv (1 : Fin 2)
        (MvPolynomial.C a₀ + MvPolynomial.C a₁ * MvPolynomial.X 0 + MvPolynomial.C a₂ * MvPolynomial.X 1) =
        MvPolynomial.C a₂ := by simp
    have h2 : MvPolynomial.pderiv (0 : Fin 2)
        (MvPolynomial.C b₀ + MvPolynomial.C b₁ * MvPolynomial.X 0 + MvPolynomial.C b₂ * MvPolynomial.X 1) =
        MvPolynomial.C b₁ := by simp
    have h3 : MvPolynomial.pderiv (1 : Fin 2)
        (MvPolynomial.C b₀ + MvPolynomial.C b₁ * MvPolynomial.X 0 + MvPolynomial.C b₂ * MvPolynomial.X 1) =
        MvPolynomial.C b₂ := by simp
    unfold jacobianDet2 jacobianDet2R at hdet
    rw [h0, h1, h2, h3] at hdet
    have hev := congrArg (MvPolynomial.eval ![0, 0]) hdet
    simpa using hev
  let R : MvPolynomial (Fin 2) ℂ :=
    MvPolynomial.C b₂ * (MvPolynomial.X 0 - MvPolynomial.C a₀) -
    MvPolynomial.C a₂ * (MvPolynomial.X 1 - MvPolynomial.C b₀)
  let S : MvPolynomial (Fin 2) ℂ :=
    -MvPolynomial.C b₁ * (MvPolynomial.X 0 - MvPolynomial.C a₀) +
     MvPolynomial.C a₁ * (MvPolynomial.X 1 - MvPolynomial.C b₀)
  have hC : (MvPolynomial.C a₁ * MvPolynomial.C b₂ - MvPolynomial.C a₂ * MvPolynomial.C b₁ :
      MvPolynomial (Fin 2) ℂ) = 1 := by
    rw [← map_mul, ← map_mul, ← map_sub, hdetC, map_one]
  refine ⟨R, S, ?_, ?_, ?_, ?_⟩
  · simp only [polyComp2R, R, map_sub, map_mul, map_add, MvPolynomial.bind₁_X_right,
      MvPolynomial.bind₁_C_right, Matrix.cons_val_zero, Matrix.cons_val_one, Matrix.head_cons]
    linear_combination (MvPolynomial.X (0 : Fin 2)) * hC
  · simp only [polyComp2R, S, map_sub, map_mul, map_add, map_neg, MvPolynomial.bind₁_X_right,
      MvPolynomial.bind₁_C_right, Matrix.cons_val_zero, Matrix.cons_val_one, Matrix.head_cons]
    linear_combination (MvPolynomial.X (1 : Fin 2)) * hC
  · simp only [polyComp2R, R, S, map_sub, map_mul, map_add, map_neg, MvPolynomial.bind₁_X_right,
      MvPolynomial.bind₁_C_right, Matrix.cons_val_zero, Matrix.cons_val_one, Matrix.head_cons]
    linear_combination (MvPolynomial.X (0 : Fin 2) - MvPolynomial.C a₀) * hC
  · simp only [polyComp2R, R, S, map_sub, map_mul, map_add, map_neg, MvPolynomial.bind₁_X_right,
      MvPolynomial.bind₁_C_right, Matrix.cons_val_zero, Matrix.cons_val_one, Matrix.head_cons]
    linear_combination (MvPolynomial.X (1 : Fin 2) - MvPolynomial.C b₀) * hC

-- ============================================================================
-- 3. Homogeneous Components, Euler Identity, & Univariate Dehomogenization
-- ============================================================================

private lemma monomial_eq_C_mul_X_pow (s : Fin 2 →₀ ℕ) (c : ℂ) :
    MvPolynomial.monomial s c =
      MvPolynomial.C c * (MvPolynomial.X 0) ^ (s 0) * (MvPolynomial.X 1) ^ (s 1) := by
  rw [MvPolynomial.monomial_eq, Finsupp.prod_fintype _ _ (fun _ => pow_zero _), Fin.prod_univ_two]
  ring

private lemma homComp_eq_self {A : MvPolynomial (Fin 2) ℂ} {d : ℕ} (hA : A.IsHomogeneous d) :
    MvPolynomial.homogeneousComponent d A = A :=
  MvPolynomial.homogeneousComponent_eq_self hA

private lemma homComp_eq_zero_of_ne {A : MvPolynomial (Fin 2) ℂ} {m n : ℕ}
    (hA : A.IsHomogeneous n) (hne : m ≠ n) :
    MvPolynomial.homogeneousComponent m A = 0 := by
  rw [MvPolynomial.homogeneousComponent_of_mem hA, if_neg hne]

private lemma pderiv_monomial_isHomogeneous (i : Fin 2) (s : Fin 2 →₀ ℕ) (c : ℂ) (d : ℕ)
    (hs : s 0 + s 1 = d) :
    (MvPolynomial.pderiv i (MvPolynomial.monomial s c)).IsHomogeneous (d - 1) := by
  rw [monomial_eq_C_mul_X_pow]
  fin_cases i
  · change (MvPolynomial.pderiv (0 : Fin 2)
      (MvPolynomial.C c * (MvPolynomial.X 0) ^ (s 0) * (MvPolynomial.X 1) ^ (s 1))).IsHomogeneous (d - 1)
    simp only [MvPolynomial.pderiv_C_mul, Derivation.leibniz, pderiv_pow_poly,
      MvPolynomial.pderiv_X_self, MvPolynomial.pderiv_X_of_ne (by decide : (1 : Fin 2) ≠ 0),
      mul_zero, add_zero, mul_one, smul_eq_mul]
    cases h0 : s 0 with
    | zero =>
      simp only [pow_zero, Nat.cast_zero, zero_mul, mul_zero, add_zero, zero_add]
      have hc0 : (MvPolynomial.pderiv (0 : Fin 2)) (MvPolynomial.C c) = 0 := MvPolynomial.pderiv_C
      rw [hc0, mul_zero, mul_zero]
      exact MvPolynomial.isHomogeneous_zero (Fin 2) ℂ (d - 1)
    | succ a =>
      have hdeg : a + s 1 = d - 1 := by omega
      have hc0 : (MvPolynomial.pderiv (0 : Fin 2)) (MvPolynomial.C c) = 0 := MvPolynomial.pderiv_C
      rw [hc0]
      simp only [mul_zero, add_zero, zero_add]
      have hrew2 :
          (MvPolynomial.X (1 : Fin 2)) ^ (s 1) *
            (MvPolynomial.C c * (((a + 1 : ℕ) : MvPolynomial (Fin 2) ℂ) * (MvPolynomial.X 0) ^ (a + 1 - 1))) =
          MvPolynomial.C (c * ((a + 1 : ℕ) : ℂ)) * (MvPolynomial.X 0) ^ a *
            (MvPolynomial.X 1) ^ (s 1) := by
        simp only [Nat.add_sub_cancel, map_mul, map_natCast]
        ring
      rw [hrew2]
      have hC := MvPolynomial.isHomogeneous_C (Fin 2) (c * ((a + 1 : ℕ) : ℂ))
      have hX0 := (MvPolynomial.isHomogeneous_X ℂ (0 : Fin 2)).pow a
      have hX1 := (MvPolynomial.isHomogeneous_X ℂ (1 : Fin 2)).pow (s 1)
      have hprod := (hC.mul hX0).mul hX1
      simpa [hdeg] using hprod
  · change (MvPolynomial.pderiv (1 : Fin 2)
      (MvPolynomial.C c * (MvPolynomial.X 0) ^ (s 0) * (MvPolynomial.X 1) ^ (s 1))).IsHomogeneous (d - 1)
    simp only [Derivation.leibniz, pderiv_pow_poly,
      MvPolynomial.pderiv_X_self, MvPolynomial.pderiv_X_of_ne (by decide : (0 : Fin 2) ≠ 1),
      mul_zero, zero_mul, zero_add, mul_one, smul_eq_mul]
    cases h1 : s 1 with
    | zero =>
      simp only [pow_zero, Nat.cast_zero, zero_mul, mul_zero, add_zero, zero_add]
      have hc1 : (MvPolynomial.pderiv (1 : Fin 2)) (MvPolynomial.C c) = 0 := MvPolynomial.pderiv_C
      rw [hc1]
      simp only [mul_zero, zero_mul]
      exact MvPolynomial.isHomogeneous_zero (Fin 2) ℂ (d - 1)
    | succ b =>
      have hdeg : s 0 + b = d - 1 := by omega
      have hc1 : (MvPolynomial.pderiv (1 : Fin 2)) (MvPolynomial.C c) = 0 := MvPolynomial.pderiv_C
      rw [hc1]
      simp only [mul_zero, add_zero, zero_add]
      have hrew :
          MvPolynomial.C c * (MvPolynomial.X (0 : Fin 2)) ^ (s 0) *
            (((b + 1 : ℕ) : MvPolynomial (Fin 2) ℂ) * (MvPolynomial.X 1) ^ (b + 1 - 1)) =
          MvPolynomial.C (c * ((b + 1 : ℕ) : ℂ)) * (MvPolynomial.X 0) ^ (s 0) *
            (MvPolynomial.X 1) ^ b := by
        simp only [Nat.add_sub_cancel, map_mul, map_natCast]
        ring
      rw [hrew]
      have hC := MvPolynomial.isHomogeneous_C (Fin 2) (c * ((b + 1 : ℕ) : ℂ))
      have hX0 := (MvPolynomial.isHomogeneous_X ℂ (0 : Fin 2)).pow (s 0)
      have hX1 := (MvPolynomial.isHomogeneous_X ℂ (1 : Fin 2)).pow b
      have hprod := (hC.mul hX0).mul hX1
      simpa [hdeg] using hprod

private lemma pderiv_isHomogeneous {A : MvPolynomial (Fin 2) ℂ} {d : ℕ}
    (hA : A.IsHomogeneous d) (i : Fin 2) :
    (MvPolynomial.pderiv i A).IsHomogeneous (d - 1) := by
  rw [A.as_sum, map_sum]
  apply MvPolynomial.IsHomogeneous.sum
  intro s hs
  have hsum : s 0 + s 1 = d := by
    have := hA (MvPolynomial.mem_support_iff.mp hs)
    rw [Finsupp.weight_apply, Finsupp.sum_fintype _ _ (fun _ => by simp), Fin.sum_univ_two] at this
    simpa using this
  exact pderiv_monomial_isHomogeneous i s (MvPolynomial.coeff s A) d hsum

private lemma euler_homogeneous_2 {A : MvPolynomial (Fin 2) ℂ} {d : ℕ}
    (hA : A.IsHomogeneous d) :
    MvPolynomial.X 0 * MvPolynomial.pderiv 0 A + MvPolynomial.X 1 * MvPolynomial.pderiv 1 A =
      MvPolynomial.C (d : ℂ) * A := by
  rw [A.as_sum, map_sum, map_sum, Finset.mul_sum, Finset.mul_sum, Finset.mul_sum,
    ← Finset.sum_add_distrib]
  apply Finset.sum_congr rfl
  intro s hs
  have hsum : s 0 + s 1 = d := by
    have := hA (MvPolynomial.mem_support_iff.mp hs)
    rw [Finsupp.weight_apply, Finsupp.sum_fintype _ _ (fun _ => by simp), Fin.sum_univ_two] at this
    simpa using this
  rw [monomial_eq_C_mul_X_pow]
  have h0 : MvPolynomial.X (0 : Fin 2) * MvPolynomial.pderiv 0
      (MvPolynomial.C (MvPolynomial.coeff s A) * (MvPolynomial.X 0) ^ (s 0) * (MvPolynomial.X 1) ^ (s 1)) =
      MvPolynomial.C (s 0 : ℂ) *
        (MvPolynomial.C (MvPolynomial.coeff s A) * (MvPolynomial.X 0) ^ (s 0) * (MvPolynomial.X 1) ^ (s 1)) := by
    simp only [MvPolynomial.pderiv_C_mul, Derivation.leibniz, pderiv_pow_poly,
      MvPolynomial.pderiv_X_self, MvPolynomial.pderiv_X_of_ne (by decide : (1 : Fin 2) ≠ 0),
      mul_zero, add_zero, mul_one]
    cases s 0 with
    | zero => simp
    | succ a =>
      simp only [Nat.add_sub_cancel, pow_succ]
      push_cast; simp [map_add, map_natCast]; ring
  have h1 : MvPolynomial.X (1 : Fin 2) * MvPolynomial.pderiv 1
      (MvPolynomial.C (MvPolynomial.coeff s A) * (MvPolynomial.X 0) ^ (s 0) * (MvPolynomial.X 1) ^ (s 1)) =
      MvPolynomial.C (s 1 : ℂ) *
        (MvPolynomial.C (MvPolynomial.coeff s A) * (MvPolynomial.X 0) ^ (s 0) * (MvPolynomial.X 1) ^ (s 1)) := by
    simp only [MvPolynomial.pderiv_C_mul, Derivation.leibniz, pderiv_pow_poly,
      MvPolynomial.pderiv_X_self, MvPolynomial.pderiv_X_of_ne (by decide : (0 : Fin 2) ≠ 1),
      mul_zero, zero_mul, zero_add, mul_one]
    cases s 1 with
    | zero => simp
    | succ b =>
      simp only [Nat.add_sub_cancel, pow_succ]
      push_cast; simp [map_add, map_natCast]; ring
  rw [h0, h1, ← add_mul, ← map_add, ← Nat.cast_add, hsum]

private lemma jacobianDet2_isHomogeneous {A B : MvPolynomial (Fin 2) ℂ} {r s : ℕ}
    (hA : A.IsHomogeneous r) (hB : B.IsHomogeneous s) (hr : 1 ≤ r) (hs : 1 ≤ s) :
    (jacobianDet2 A B).IsHomogeneous (r + s - 2) := by
  have heq : (r - 1) + (s - 1) = r + s - 2 := by omega
  unfold jacobianDet2 jacobianDet2R
  rw [← heq]
  exact ((pderiv_isHomogeneous hA 0).mul (pderiv_isHomogeneous hB 1)).sub
    ((pderiv_isHomogeneous hA 1).mul (pderiv_isHomogeneous hB 0))

private lemma jacobianDet2_homogeneousComponent_top {P Q : MvPolynomial (Fin 2) ℂ}
    (hP : 1 ≤ P.totalDegree) (hQ : 1 ≤ Q.totalDegree) :
    MvPolynomial.homogeneousComponent (P.totalDegree + Q.totalDegree - 2) (jacobianDet2 P Q) =
      jacobianDet2 (MvPolynomial.homogeneousComponent P.totalDegree P)
                   (MvPolynomial.homogeneousComponent Q.totalDegree Q) := by
  let d := P.totalDegree
  let e := Q.totalDegree
  have hPs : P = Finset.sum (Finset.range (d + 1)) (fun r => MvPolynomial.homogeneousComponent r P) :=
    (MvPolynomial.sum_homogeneousComponent P).symm
  have hQs : Q = Finset.sum (Finset.range (e + 1)) (fun s => MvPolynomial.homogeneousComponent s Q) :=
    (MvPolynomial.sum_homogeneousComponent Q).symm
  have hbil : jacobianDet2 P Q =
      Finset.sum (Finset.range (d + 1)) (fun r =>
        Finset.sum (Finset.range (e + 1)) (fun s =>
          jacobianDet2 (MvPolynomial.homogeneousComponent r P)
                       (MvPolynomial.homogeneousComponent s Q))) := by
    conv_lhs => rw [hPs, hQs]
    unfold jacobianDet2 jacobianDet2R
    simp only [map_sum]
    have hmul01 :
        (Finset.sum (Finset.range (d + 1)) (fun r => MvPolynomial.pderiv 0 (MvPolynomial.homogeneousComponent r P))) *
        (Finset.sum (Finset.range (e + 1)) (fun s => MvPolynomial.pderiv 1 (MvPolynomial.homogeneousComponent s Q))) =
        Finset.sum (Finset.range (d + 1)) (fun r =>
          Finset.sum (Finset.range (e + 1)) (fun s =>
            MvPolynomial.pderiv 0 (MvPolynomial.homogeneousComponent r P) *
            MvPolynomial.pderiv 1 (MvPolynomial.homogeneousComponent s Q))) := by
      rw [Finset.sum_mul]; refine Finset.sum_congr rfl (fun r _ => Finset.mul_sum ..)
    have hmul10 :
        (Finset.sum (Finset.range (d + 1)) (fun r => MvPolynomial.pderiv 1 (MvPolynomial.homogeneousComponent r P))) *
        (Finset.sum (Finset.range (e + 1)) (fun s => MvPolynomial.pderiv 0 (MvPolynomial.homogeneousComponent s Q))) =
        Finset.sum (Finset.range (d + 1)) (fun r =>
          Finset.sum (Finset.range (e + 1)) (fun s =>
            MvPolynomial.pderiv 1 (MvPolynomial.homogeneousComponent r P) *
            MvPolynomial.pderiv 0 (MvPolynomial.homogeneousComponent s Q))) := by
      rw [Finset.sum_mul]; refine Finset.sum_congr rfl (fun r _ => Finset.mul_sum ..)
    rw [hmul01, hmul10, ← Finset.sum_sub_distrib]
    refine Finset.sum_congr rfl (fun r _ => (Finset.sum_sub_distrib ..).symm)
  rw [hbil, map_sum]
  have hinner : ∀ r ∈ Finset.range (d + 1),
      (MvPolynomial.homogeneousComponent (d + e - 2))
        (Finset.sum (Finset.range (e + 1)) (fun s =>
          jacobianDet2 (MvPolynomial.homogeneousComponent r P)
                       (MvPolynomial.homogeneousComponent s Q))) =
      if r = d then
        jacobianDet2 (MvPolynomial.homogeneousComponent d P)
                     (MvPolynomial.homogeneousComponent e Q)
      else 0 := by
    intro r hr
    rw [map_sum]
    have hterm : ∀ s ∈ Finset.range (e + 1),
        (MvPolynomial.homogeneousComponent (d + e - 2))
          (jacobianDet2 (MvPolynomial.homogeneousComponent r P)
                        (MvPolynomial.homogeneousComponent s Q)) =
        if r = d ∧ s = e then
          jacobianDet2 (MvPolynomial.homogeneousComponent d P)
                       (MvPolynomial.homogeneousComponent e Q)
        else 0 := by
      intro s hs
      have hr_le : r ≤ d := Nat.lt_succ_iff.mp (Finset.mem_range.mp hr)
      have hs_le : s ≤ e := Nat.lt_succ_iff.mp (Finset.mem_range.mp hs)
      by_cases hzero : r = 0 ∨ s = 0
      · have hJ0 : jacobianDet2 (MvPolynomial.homogeneousComponent r P)
            (MvPolynomial.homogeneousComponent s Q) = 0 := by
          rcases hzero with rfl | rfl
          · rw [MvPolynomial.homogeneousComponent_zero]; unfold jacobianDet2 jacobianDet2R; simp
          · rw [MvPolynomial.homogeneousComponent_zero]; unfold jacobianDet2 jacobianDet2R; simp
        have hne : ¬ (r = d ∧ s = e) := by omega
        simp [hJ0, hne]
      · push Not at hzero
        have hr1 : 1 ≤ r := by omega
        have hs1 : 1 ≤ s := by omega
        have hhom := jacobianDet2_isHomogeneous
          (MvPolynomial.homogeneousComponent_isHomogeneous r P)
          (MvPolynomial.homogeneousComponent_isHomogeneous s Q) hr1 hs1
        by_cases htop : r = d ∧ s = e
        · rcases htop with ⟨rfl, rfl⟩
          simp only [and_self, ↓reduceIte]
          exact homComp_eq_self hhom
        · simp only [htop, ↓reduceIte]
          have hne_deg : d + e - 2 ≠ r + s - 2 := by omega
          exact homComp_eq_zero_of_ne hhom hne_deg
    rw [Finset.sum_congr rfl hterm]
    by_cases hrd : r = d
    · have hmem : e ∈ Finset.range (e + 1) := Finset.mem_range.mpr (Nat.lt_succ_self e)
      have hite : ∀ s ∈ Finset.range (e + 1),
          (if r = d ∧ s = e then jacobianDet2 (MvPolynomial.homogeneousComponent d P)
            (MvPolynomial.homogeneousComponent e Q) else 0) =
          if s = e then jacobianDet2 (MvPolynomial.homogeneousComponent d P)
            (MvPolynomial.homogeneousComponent e Q) else 0 := fun s _ => by simp [hrd]
      rw [Finset.sum_congr rfl hite, Finset.sum_ite_eq' (Finset.range (e + 1)) e,
        if_pos hmem, if_pos hrd]
    · have hite : ∀ s : ℕ,
          (if r = d ∧ s = e then jacobianDet2 (MvPolynomial.homogeneousComponent d P)
            (MvPolynomial.homogeneousComponent e Q) else 0) = 0 := fun s => by simp [hrd]
      simp_rw [hite, Finset.sum_const_zero, if_neg hrd]
  rw [Finset.sum_congr rfl hinner, Finset.sum_ite_eq' (Finset.range (d + 1)) d]
  simp [Finset.mem_range]
  rfl

private noncomputable def dehomog (F : MvPolynomial (Fin 2) ℂ) : Polynomial ℂ :=
  MvPolynomial.aeval ![Polynomial.X, (1 : Polynomial ℂ)] F

private lemma dehomog_pderiv_zero (F : MvPolynomial (Fin 2) ℂ) :
    dehomog (MvPolynomial.pderiv 0 F) = Polynomial.derivative (dehomog F) := by
  induction F using MvPolynomial.induction_on with
  | C a => simp [dehomog]
  | add p q hp hq =>
    unfold dehomog at hp hq ⊢
    rw [map_add, map_add, map_add, map_add, hp, hq]
  | mul_X p i hp =>
    unfold dehomog at hp ⊢
    fin_cases i
    · change (MvPolynomial.aeval ![Polynomial.X, (1 : Polynomial ℂ)])
        ((MvPolynomial.pderiv (0 : Fin 2)) (p * MvPolynomial.X 0)) =
        Polynomial.derivative ((MvPolynomial.aeval ![Polynomial.X, (1 : Polynomial ℂ)]) (p * MvPolynomial.X 0))
      simp only [Derivation.leibniz, MvPolynomial.pderiv_X_self, map_add, map_mul,
        MvPolynomial.aeval_X, Matrix.cons_val_zero, mul_one, Polynomial.derivative_mul,
        Polynomial.derivative_X, smul_eq_mul]
      rw [hp]; ring
    · change (MvPolynomial.aeval ![Polynomial.X, (1 : Polynomial ℂ)])
        ((MvPolynomial.pderiv (0 : Fin 2)) (p * MvPolynomial.X 1)) =
        Polynomial.derivative ((MvPolynomial.aeval ![Polynomial.X, (1 : Polynomial ℂ)]) (p * MvPolynomial.X 1))
      simp only [Derivation.leibniz,
        MvPolynomial.pderiv_X_of_ne (by decide : (1 : Fin 2) ≠ 0), map_add, map_mul,
        MvPolynomial.aeval_X, Matrix.cons_val_one, Matrix.cons_val_zero, mul_zero,
        map_zero, zero_add, smul_eq_mul, Polynomial.derivative_mul, Polynomial.derivative_one]
      rw [hp]; ring

private lemma dehomog_monomial (s : Fin 2 →₀ ℕ) (c : ℂ) :
    dehomog (MvPolynomial.monomial s c) = Polynomial.C c * Polynomial.X ^ (s 0) := by
  rw [monomial_eq_C_mul_X_pow]
  simp [dehomog]

private lemma dehomog_eq_zero_imp_eq_zero {H : MvPolynomial (Fin 2) ℂ} {e : ℕ}
    (hH : H.IsHomogeneous e) (hd : dehomog H = 0) : H = 0 := by
  ext m
  simp only [MvPolynomial.coeff_zero]
  by_contra hnz
  have hm_sum : m 0 + m 1 = e := by
    have := hH hnz
    rw [Finsupp.weight_apply, Finsupp.sum_fintype _ _ (fun _ => by simp), Fin.sum_univ_two] at this
    simpa using this
  have hcoeff : Polynomial.coeff (dehomog H) (m 0) = MvPolynomial.coeff m H := by
    conv_lhs => rw [H.as_sum]
    simp only [dehomog, map_sum, Polynomial.finsetSum_coeff]
    have hterm : ∀ s ∈ H.support,
        Polynomial.coeff (MvPolynomial.aeval ![Polynomial.X, (1 : Polynomial ℂ)]
          (MvPolynomial.monomial s (MvPolynomial.coeff s H))) (m 0) =
        if s = m then MvPolynomial.coeff m H else 0 := by
      intro s hs
      have hdm : MvPolynomial.aeval ![Polynomial.X, (1 : Polynomial ℂ)]
          (MvPolynomial.monomial s (MvPolynomial.coeff s H)) =
          Polynomial.C (MvPolynomial.coeff s H) * Polynomial.X ^ (s 0) := dehomog_monomial s _
      rw [hdm, Polynomial.coeff_C_mul, Polynomial.coeff_X_pow]
      have hs_sum : s 0 + s 1 = e := by
        have := hH (MvPolynomial.mem_support_iff.mp hs)
        rw [Finsupp.weight_apply, Finsupp.sum_fintype _ _ (fun _ => by simp), Fin.sum_univ_two] at this
        simpa using this
      by_cases hsm : s = m
      · subst hsm; simp
      · have h0ne : s 0 ≠ m 0 := by
          intro h0
          apply hsm
          ext i; fin_cases i
          · exact h0
          · change s 1 = m 1; omega
        simp [hsm, Ne.symm h0ne]
    rw [Finset.sum_congr rfl hterm]
    simp [MvPolynomial.mem_support_iff.mpr hnz]
  rw [hd, Polynomial.coeff_zero] at hcoeff
  exact hnz hcoeff.symm

private lemma poly_natDegree_derivative_charZero {p : Polynomial ℂ} (hp : p.natDegree ≠ 0) :
    (Polynomial.derivative p).natDegree = p.natDegree - 1 := by
  apply le_antisymm (Polynomial.natDegree_derivative_le p)
  apply Polynomial.le_natDegree_of_ne_zero
  rw [Polynomial.coeff_derivative]
  have h1 : p.natDegree - 1 + 1 = p.natDegree := by omega
  have h2 : ((p.natDegree - 1 : ℕ) : ℂ) + 1 = (p.natDegree : ℂ) := by
    exact_mod_cast h1
  rw [h1, h2]
  have hp_ne : p ≠ 0 := by intro h0; subst h0; simp at hp
  have hlc : p.coeff p.natDegree ≠ 0 := Polynomial.leadingCoeff_ne_zero.mpr hp_ne
  have hnat : ((p.natDegree : ℕ) : ℂ) ≠ 0 := Nat.cast_ne_zero.mpr hp
  exact mul_ne_zero hlc hnat

private lemma poly_wronskian_deg_eq {u b : Polynomial ℂ} (hu : u ≠ 0) (hb : b ≠ 0)
    (hw : b * Polynomial.derivative u = u * Polynomial.derivative b) :
    b.natDegree = u.natDegree := by
  by_cases hu0 : u.natDegree = 0
  · have hdu : Polynomial.derivative u = 0 := Polynomial.derivative_eq_zero.mpr hu0
    rw [hdu, mul_zero] at hw
    have hdb : Polynomial.derivative b = 0 := (mul_eq_zero.mp hw.symm).resolve_left hu
    have hb0 : b.natDegree = 0 := Polynomial.derivative_eq_zero.mp hdb
    omega
  · have hb0 : b.natDegree ≠ 0 := by
      intro hbz
      have hdb : Polynomial.derivative b = 0 := Polynomial.derivative_eq_zero.mpr hbz
      rw [hdb, mul_zero] at hw
      have hdu : Polynomial.derivative u = 0 := (mul_eq_zero.mp hw).resolve_left hb
      exact hu0 (Polynomial.derivative_eq_zero.mp hdu)
    have hlc := congrArg Polynomial.leadingCoeff hw
    rw [Polynomial.leadingCoeff_mul, Polynomial.leadingCoeff_mul] at hlc
    have hdu_lc : (Polynomial.derivative u).leadingCoeff = u.leadingCoeff * (u.natDegree : ℂ) := by
      have hdeg := poly_natDegree_derivative_charZero hu0
      rw [Polynomial.leadingCoeff, hdeg, Polynomial.coeff_derivative]
      have h1 : u.natDegree - 1 + 1 = u.natDegree := by omega
      have h2 : ((u.natDegree - 1 : ℕ) : ℂ) + 1 = (u.natDegree : ℂ) := by
        exact_mod_cast h1
      rw [h1, h2, Polynomial.leadingCoeff]
    have hdb_lc : (Polynomial.derivative b).leadingCoeff = b.leadingCoeff * (b.natDegree : ℂ) := by
      have hdeg := poly_natDegree_derivative_charZero hb0
      rw [Polynomial.leadingCoeff, hdeg, Polynomial.coeff_derivative]
      have h1 : b.natDegree - 1 + 1 = b.natDegree := by omega
      have h2 : ((b.natDegree - 1 : ℕ) : ℂ) + 1 = (b.natDegree : ℂ) := by
        exact_mod_cast h1
      rw [h1, h2, Polynomial.leadingCoeff]
    rw [hdu_lc, hdb_lc] at hlc
    have hprod_ne : b.leadingCoeff * u.leadingCoeff ≠ 0 :=
      mul_ne_zero (Polynomial.leadingCoeff_ne_zero.mpr hb) (Polynomial.leadingCoeff_ne_zero.mpr hu)
    have hcast : (u.natDegree : ℂ) = (b.natDegree : ℂ) := by
      have hsub : (b.leadingCoeff * u.leadingCoeff) * ((u.natDegree : ℂ) - (b.natDegree : ℂ)) = 0 := by
        linear_combination hlc
      have := (mul_eq_zero.mp hsub).resolve_left hprod_ne
      exact sub_eq_zero.mp this
    exact (Nat.cast_injective hcast).symm

private lemma poly_wronskian_prop {u b : Polynomial ℂ} (hu : u ≠ 0)
    (hw : b * Polynomial.derivative u = u * Polynomial.derivative b) :
    ∃ lam : ℂ, b = Polynomial.C lam * u := by
  by_cases hb : b = 0
  · exact ⟨0, by simp [hb]⟩
  · have hdeg := poly_wronskian_deg_eq hu hb hw
    let lam : ℂ := b.leadingCoeff / u.leadingCoeff
    let r : Polynomial ℂ := b - Polynomial.C lam * u
    have hrw : r * Polynomial.derivative u = u * Polynomial.derivative r := by
      dsimp [r]
      simp only [map_sub, Polynomial.derivative_C_mul]
      linear_combination hw
    have hr0 : r = 0 := by
      by_contra hrne
      have hrdeg : r.natDegree = u.natDegree := poly_wronskian_deg_eq hu hrne hrw
      have hcoeff_zero : Polynomial.coeff r u.natDegree = 0 := by
        dsimp [r, lam]
        rw [Polynomial.coeff_sub, Polynomial.coeff_C_mul, ← hdeg,
          ← Polynomial.leadingCoeff, hdeg, ← Polynomial.leadingCoeff]
        have hulc : u.leadingCoeff ≠ 0 := Polynomial.leadingCoeff_ne_zero.mpr hu
        field_simp [hulc]; ring
      have hrlc : r.leadingCoeff ≠ 0 := Polynomial.leadingCoeff_ne_zero.mpr hrne
      rw [Polynomial.leadingCoeff, hrdeg] at hrlc
      exact hrlc hcoeff_zero
    exact ⟨lam, sub_eq_zero.mp hr0⟩

private lemma homogeneous_jacobian_zero_proportional
    {A B : MvPolynomial (Fin 2) ℂ} {d k : ℕ}
    (hd : 1 ≤ d) (hk : 1 ≤ k) (hA : A.IsHomogeneous d) (hB : B.IsHomogeneous (k * d))
    (hAne : A ≠ 0) (hJ : jacobianDet2 A B = 0) :
    ∃ lam : ℂ, B = MvPolynomial.C lam * A ^ k := by
  have hJeq : MvPolynomial.pderiv 0 A * MvPolynomial.pderiv 1 B =
      MvPolynomial.pderiv 1 A * MvPolynomial.pderiv 0 B := by
    unfold jacobianDet2 jacobianDet2R at hJ
    exact sub_eq_zero.mp hJ
  have hEulA := euler_homogeneous_2 hA
  have hEulB := euler_homogeneous_2 hB
  have hder0 : MvPolynomial.C (k : ℂ) * B * MvPolynomial.pderiv 0 A =
      A * MvPolynomial.pderiv 0 B := by
    have hmul : MvPolynomial.C ((k * d : ℕ) : ℂ) * B * MvPolynomial.pderiv 0 A =
        MvPolynomial.C (d : ℂ) * A * MvPolynomial.pderiv 0 B := by
      linear_combination
        MvPolynomial.X 1 * hJeq + MvPolynomial.pderiv 0 B * hEulA - MvPolynomial.pderiv 0 A * hEulB
    have hCmul : MvPolynomial.C (d : ℂ) * (MvPolynomial.C (k : ℂ) * B * MvPolynomial.pderiv 0 A -
        A * MvPolynomial.pderiv 0 B) = 0 := by
      have hkd : (MvPolynomial.C ((k * d : ℕ) : ℂ) : MvPolynomial (Fin 2) ℂ) =
          MvPolynomial.C (d : ℂ) * MvPolynomial.C (k : ℂ) := by
        rw [Nat.cast_mul, map_mul]; ring
      linear_combination hmul - (B * MvPolynomial.pderiv 0 A) * hkd
    have hd_ne : (MvPolynomial.C (d : ℂ) : MvPolynomial (Fin 2) ℂ) ≠ 0 := by
      intro h
      have h0 : (d : ℂ) = 0 := MvPolynomial.C_injective (Fin 2) ℂ (by rw [h, map_zero])
      have hd0 : d = 0 := Nat.cast_eq_zero.mp h0
      omega
    exact sub_eq_zero.mp ((mul_eq_zero.mp hCmul).resolve_left hd_ne)
  let U : MvPolynomial (Fin 2) ℂ := A ^ k
  have hU_hom : U.IsHomogeneous (k * d) := by
    simpa [Nat.mul_comm] using hA.pow k
  have hU_ne : U ≠ 0 := pow_ne_zero k hAne
  have hU_wron : B * MvPolynomial.pderiv 0 U = U * MvPolynomial.pderiv 0 B := by
    dsimp [U]
    rw [pderiv_pow_poly]
    have hAk : A ^ (k - 1) * A = A ^ k := by
      have : k - 1 + 1 = k := by omega
      rw [← pow_succ, this]
    have hCk : (k : MvPolynomial (Fin 2) ℂ) = MvPolynomial.C (k : ℂ) := by simp
    rw [hCk]
    linear_combination A ^ (k - 1) * hder0 + MvPolynomial.pderiv 0 B * hAk
  have hde_wron : dehomog B * Polynomial.derivative (dehomog U) =
      dehomog U * Polynomial.derivative (dehomog B) := by
    rw [← dehomog_pderiv_zero, ← dehomog_pderiv_zero]
    unfold dehomog
    rw [← map_mul, ← map_mul, hU_wron]
  have hdeU_ne : dehomog U ≠ 0 := fun hz => hU_ne (dehomog_eq_zero_imp_eq_zero hU_hom hz)
  rcases poly_wronskian_prop hdeU_ne hde_wron with ⟨lam, hlam⟩
  refine ⟨lam, ?_⟩
  have hdiff_hom : (B - MvPolynomial.C lam * U).IsHomogeneous (k * d) :=
    hB.sub (by simpa using (MvPolynomial.isHomogeneous_C (Fin 2) lam).mul hU_hom)
  have hdiff_de : dehomog (B - MvPolynomial.C lam * U) = 0 := by
    unfold dehomog at hlam ⊢
    rw [map_sub, map_mul, MvPolynomial.aeval_C, hlam]
    simp
  exact sub_eq_zero.mp (dehomog_eq_zero_imp_eq_zero hdiff_hom hdiff_de)

private lemma homogeneousComponent_top_ne_zero {F : MvPolynomial (Fin 2) ℂ} (hF : F ≠ 0) :
    MvPolynomial.homogeneousComponent F.totalDegree F ≠ 0 := by
  have hsupp : F.support.Nonempty := MvPolynomial.support_nonempty.mpr hF
  obtain ⟨m, hm, hmax⟩ := Finset.exists_max_image F.support (fun s => s.sum (fun _ e => e)) hsupp
  have hdeg_sum : m.sum (fun _ e => e) = F.totalDegree := by
    apply le_antisymm (MvPolynomial.le_totalDegree hm)
    unfold MvPolynomial.totalDegree
    exact Finset.sup_le (fun s hs => hmax s hs)
  have hdeg : m.degree = F.totalDegree := by
    change m.sum (fun _ e => e) = F.totalDegree
    exact hdeg_sum
  intro hz
  have hc := congrArg (MvPolynomial.coeff m) hz
  rw [MvPolynomial.coeff_homogeneousComponent, MvPolynomial.coeff_zero,
    if_pos hdeg] at hc
  exact MvPolynomial.mem_support_iff.mp hm hc

private lemma totalDegree_sub_shear_lt {P Q : MvPolynomial (Fin 2) ℂ} {k : ℕ} {lam : ℂ}
    (hP : 1 ≤ P.totalDegree) (hk : 1 ≤ k) (hdegQ : Q.totalDegree = k * P.totalDegree)
    (htop : MvPolynomial.homogeneousComponent Q.totalDegree Q =
            MvPolynomial.C lam * (MvPolynomial.homogeneousComponent P.totalDegree P) ^ k) :
    (Q - MvPolynomial.C lam * P ^ k).totalDegree < Q.totalDegree := by
  let d := P.totalDegree
  let e := Q.totalDegree
  have he_pos : 1 ≤ e := by
    change 1 ≤ Q.totalDegree
    rw [hdegQ]
    exact Nat.mul_pos hk hP
  have hPk_deg : (P ^ k).totalDegree ≤ e := by
    calc (P ^ k).totalDegree ≤ k * P.totalDegree := MvPolynomial.totalDegree_pow P k
      _ = e := hdegQ.symm
  have hPk_top : MvPolynomial.homogeneousComponent e (P ^ k) =
      (MvPolynomial.homogeneousComponent d P) ^ k := by
    have hgen : ∀ j : ℕ, MvPolynomial.homogeneousComponent (j * d) (P ^ j) =
        (MvPolynomial.homogeneousComponent d P) ^ j := by
      intro j
      induction j with
      | zero => simp
      | succ j ih =>
        rw [pow_succ, pow_succ, ← ih]
        have hPsum := (MvPolynomial.sum_homogeneousComponent P).symm
        have hPjsum := (MvPolynomial.sum_homogeneousComponent (P ^ j)).symm
        have hPjd : (P ^ j).totalDegree ≤ j * d := MvPolynomial.totalDegree_pow P j
        have hmul : P ^ j * P =
            Finset.sum (Finset.range ((P ^ j).totalDegree + 1)) (fun r =>
              Finset.sum (Finset.range (d + 1)) (fun s =>
                MvPolynomial.homogeneousComponent r (P ^ j) *
                MvPolynomial.homogeneousComponent s P)) := by
          calc P ^ j * P
              = (Finset.sum (Finset.range ((P ^ j).totalDegree + 1))
                  (fun r => MvPolynomial.homogeneousComponent r (P ^ j))) *
                (Finset.sum (Finset.range (d + 1))
                  (fun s => MvPolynomial.homogeneousComponent s P)) := by rw [← hPjsum, ← hPsum]
            _ = _ := by
                rw [Finset.sum_mul]
                refine Finset.sum_congr rfl (fun r _ => ?_)
                rw [Finset.mul_sum]
        rw [hmul, map_sum]
        have hinner : ∀ r ∈ Finset.range ((P ^ j).totalDegree + 1),
            MvPolynomial.homogeneousComponent ((j + 1) * d)
              (Finset.sum (Finset.range (d + 1)) (fun s =>
                MvPolynomial.homogeneousComponent r (P ^ j) *
                MvPolynomial.homogeneousComponent s P)) =
            if r = j * d then
              MvPolynomial.homogeneousComponent (j * d) (P ^ j) *
              MvPolynomial.homogeneousComponent d P
            else 0 := by
          intro r hr
          rw [map_sum]
          have hterm : ∀ s ∈ Finset.range (d + 1),
              MvPolynomial.homogeneousComponent ((j + 1) * d)
                (MvPolynomial.homogeneousComponent r (P ^ j) *
                 MvPolynomial.homogeneousComponent s P) =
              if r = j * d ∧ s = d then
                MvPolynomial.homogeneousComponent (j * d) (P ^ j) *
                MvPolynomial.homogeneousComponent d P
              else 0 := by
            intro s hs
            have hrle : r ≤ j * d := le_trans (Nat.lt_succ_iff.mp (Finset.mem_range.mp hr)) hPjd
            have hsle : s ≤ d := Nat.lt_succ_iff.mp (Finset.mem_range.mp hs)
            have hhom := (MvPolynomial.homogeneousComponent_isHomogeneous r (P ^ j)).mul
              (MvPolynomial.homogeneousComponent_isHomogeneous s P)
            by_cases hboth : r = j * d ∧ s = d
            · rcases hboth with ⟨rfl, rfl⟩
              simp only [and_self, ↓reduceIte]
              have hdegEq : j * d + d = (j + 1) * d := by ring
              rw [← hdegEq]
              exact homComp_eq_self hhom
            · simp only [hboth, ↓reduceIte]
              have hne : (j + 1) * d ≠ r + s := by
                have hjd : (j + 1) * d = j * d + d := by ring
                omega
              exact homComp_eq_zero_of_ne hhom hne
          rw [Finset.sum_congr rfl hterm]
          by_cases hrj : r = j * d
          · subst hrj; simp [Finset.mem_range]
          · simp [hrj]
        rw [Finset.sum_congr rfl hinner]
        by_cases hmem : j * d ∈ Finset.range ((P ^ j).totalDegree + 1)
        · simp [hmem]
        · simp only [Finset.mem_range, not_lt] at hmem
          have hgt : (P ^ j).totalDegree < j * d := by omega
          have hzero : MvPolynomial.homogeneousComponent (j * d) (P ^ j) = 0 :=
            MvPolynomial.homogeneousComponent_eq_zero (j * d) (P ^ j) hgt
          rw [hzero, zero_mul]
          apply Finset.sum_eq_zero
          intro r hr
          have hrlt : r < j * d := by
            have := Finset.mem_range.mp hr
            omega
          simp [ne_of_lt hrlt]
    simpa [e, d, hdegQ] using hgen k
  have hcomp_zero : MvPolynomial.homogeneousComponent e (Q - MvPolynomial.C lam * P ^ k) = 0 := by
    rw [map_sub, show MvPolynomial.C lam * P ^ k = lam • (P ^ k) by rw [MvPolynomial.smul_eq_C_mul],
      map_smul, MvPolynomial.smul_eq_C_mul, hPk_top, htop, sub_self]
  unfold MvPolynomial.totalDegree
  have hlt : ∀ m ∈ (Q - MvPolynomial.C lam * P ^ k).support, m.sum (fun _ v => v) < e := by
    intro m hm
    have hle : m.sum (fun _ v => v) ≤ e := by
      have hsub := MvPolynomial.totalDegree_sub Q (MvPolynomial.C lam * P ^ k)
      have hmul : (MvPolynomial.C lam * P ^ k).totalDegree ≤ e := by
        calc (MvPolynomial.C lam * P ^ k).totalDegree
            ≤ (MvPolynomial.C lam).totalDegree + (P ^ k).totalDegree := MvPolynomial.totalDegree_mul _ _
          _ = (P ^ k).totalDegree := by simp
          _ ≤ e := hPk_deg
      exact le_trans (MvPolynomial.le_totalDegree hm) (le_trans hsub (max_le le_rfl hmul))
    have hne : m.sum (fun _ v => v) ≠ e := by
      intro heq
      have hdeg_m : m.degree = e := heq
      have hc := congrArg (MvPolynomial.coeff m) hcomp_zero
      rw [MvPolynomial.coeff_homogeneousComponent, MvPolynomial.coeff_zero,
        if_pos hdeg_m] at hc
      exact MvPolynomial.mem_support_iff.mp hm hc
    omega
  change (Q - MvPolynomial.C lam * P ^ k).support.sup (fun s => s.sum (fun _ v => v)) < e
  exact (Finset.sup_lt_iff (by omega : 0 < e)).mpr hlt

-- ============================================================================
-- 4. Master Track 6 Theorems
-- ============================================================================

private lemma degree_divisibility_unit_jac (hDiv : DegreeDivisibilityJC) :
    ∀ (N : ℕ) (P Q : MvPolynomial (Fin 2) ℂ),
      P.totalDegree + Q.totalDegree ≤ N →
      jacobianDet2 P Q = 1 →
      HasPolyInverse2 P Q := by
  intro N
  induction N using Nat.strong_induction_on with
  | h N ih =>
    intro P Q hsum hdet
    obtain ⟨hP1, hQ1⟩ := totalDegree_pos_of_jacobianDet2_eq_one hdet
    by_cases hbase : P.totalDegree ≤ 1 ∧ Q.totalDegree ≤ 1
    · exact affine_hasPolyInverse2 hbase.1 hbase.2 hdet
    · have hge3 : 3 ≤ P.totalDegree + Q.totalDegree := by omega
      suffices hstep : ∀ (P' Q' : MvPolynomial (Fin 2) ℂ),
          P'.totalDegree + Q'.totalDegree ≤ N →
          jacobianDet2 P' Q' = 1 →
          P'.totalDegree ∣ Q'.totalDegree →
          2 ≤ Q'.totalDegree →
          HasPolyInverse2 P' Q' by
        rcases hDiv P Q hdet with hPQ | hQP
        · have hle : P.totalDegree ≤ Q.totalDegree := Nat.le_of_dvd (by omega) hPQ
          exact hstep P Q hsum hdet hPQ (by omega)
        · have hle : Q.totalDegree ≤ P.totalDegree := Nat.le_of_dvd (by omega) hQP
          have hdet' : jacobianDet2 Q (-P) = 1 := by rw [jacobianDet2_swap, hdet]
          have hdeg_neg : (-P).totalDegree = P.totalDegree := MvPolynomial.totalDegree_neg P
          apply hasPolyInverse2_swap
          exact hstep Q (-P) (by omega) hdet' (by rwa [hdeg_neg]) (by omega)
      intro P' Q' hsum' hdet' hdvd hQ'2
      obtain ⟨hP'1, hQ'1⟩ := totalDegree_pos_of_jacobianDet2_eq_one hdet'
      rcases hdvd with ⟨k, hk_eq⟩
      have hk1 : 1 ≤ k := by
        rcases Nat.eq_zero_or_pos k with rfl | hpos
        · omega
        · exact hpos
      have hP'ne : P' ≠ 0 := by
        intro h0; subst h0; simp at hP'1
      let A := MvPolynomial.homogeneousComponent P'.totalDegree P'
      let B := MvPolynomial.homogeneousComponent Q'.totalDegree Q'
      have hJtop : jacobianDet2 A B = 0 := by
        rw [← jacobianDet2_homogeneousComponent_top hP'1 hQ'1, hdet']
        have hgt : P'.totalDegree + Q'.totalDegree - 2 ≠ 0 := by omega
        exact homComp_eq_zero_of_ne (MvPolynomial.isHomogeneous_one (Fin 2) ℂ) hgt
      have hA_hom : A.IsHomogeneous P'.totalDegree :=
        MvPolynomial.homogeneousComponent_isHomogeneous _ _
      have hB_hom : B.IsHomogeneous (k * P'.totalDegree) := by
        rw [show k * P'.totalDegree = Q'.totalDegree by linarith]
        exact MvPolynomial.homogeneousComponent_isHomogeneous _ _
      have hAne : A ≠ 0 := homogeneousComponent_top_ne_zero hP'ne
      rcases homogeneous_jacobian_zero_proportional hP'1 hk1 hA_hom hB_hom hAne hJtop with ⟨lam, hlam⟩
      let Q'' := Q' - MvPolynomial.C lam * P' ^ k
      have hdet'' : jacobianDet2 P' Q'' = 1 := by
        dsimp [Q'']
        rw [jacobianDet2_shear, hdet']
      have hltQ : Q''.totalDegree < Q'.totalDegree :=
        totalDegree_sub_shear_lt hP'1 hk1 (by linarith) hlam
      have hsum'' : P'.totalDegree + Q''.totalDegree < N := by omega
      apply hasPolyInverse2_shear lam k
      exact ih (P'.totalDegree + Q''.totalDegree) hsum'' P' Q'' le_rfl hdet''

/-- Upward Reduction 1: Degree divisibility (`deg P ∣ deg Q ∨ deg Q ∣ deg P` for unit-Jacobian
    pairs) implies the full Planar Jacobian Conjecture (`n = 2`). -/
theorem degree_divisibility_implies_planar_jacobian :
    DegreeDivisibilityJC → PlanarJacobianFull := by
  intro hDiv P Q c hc hdet
  let P₁ := MvPolynomial.C c⁻¹ * P
  have hdet₁ : jacobianDet2 P₁ Q = 1 := by
    dsimp [P₁]
    rw [jacobianDet2_scale, hdet, ← map_mul, inv_mul_cancel₀ hc, map_one]
  exact hasPolyInverse2_scale hc
    (degree_divisibility_unit_jac hDiv (P₁.totalDegree + Q.totalDegree) P₁ Q le_rfl hdet₁)

/-- Upward Reduction 2: Białynicki-Birula–Rosenlicht (`BBR2`) + global injectivity imply the full
    Planar Jacobian Conjecture. -/
theorem bbr2_and_injective_imply_full :
    BBR2 → PlanarJacobianInjective → PlanarJacobianFull := by
  intro hBBR hInj P Q c hc hdet
  exact hBBR P Q c hc hdet (hInj P Q c hc hdet)

private lemma map_pderiv_rat_complex (i : Fin 2) (P : MvPolynomial (Fin 2) ℚ) :
    MvPolynomial.pderiv i (MvPolynomial.map (algebraMap ℚ ℂ) P) =
      MvPolynomial.map (algebraMap ℚ ℂ) (MvPolynomial.pderiv i P) := by
  induction P using MvPolynomial.induction_on with
  | C a => simp
  | add p q hp hq => simp [map_add, hp, hq]
  | mul_X p j hp =>
    simp only [map_mul, MvPolynomial.map_X, Derivation.leibniz, hp]
    by_cases hji : j = i
    · subst hji; simp
    · simp [MvPolynomial.pderiv_X_of_ne hji]

private lemma map_polyComp2R_rat_complex (P Q H : MvPolynomial (Fin 2) ℚ) :
    MvPolynomial.map (algebraMap ℚ ℂ) (polyComp2R P Q H) =
      polyComp2 (MvPolynomial.map (algebraMap ℚ ℂ) P)
                (MvPolynomial.map (algebraMap ℚ ℂ) Q)
                (MvPolynomial.map (algebraMap ℚ ℂ) H) := by
  induction H using MvPolynomial.induction_on with
  | C a => simp [polyComp2, polyComp2R]
  | add p q hp hq =>
    unfold polyComp2 polyComp2R at hp hq ⊢
    rw [map_add, map_add, map_add, map_add, hp, hq]
  | mul_X p j hp =>
    simp only [polyComp2, polyComp2R, map_mul, MvPolynomial.map_X,
      MvPolynomial.bind₁_X_right] at hp ⊢
    rw [hp]
    fin_cases j <;> simp [Matrix.cons_val_zero, Matrix.cons_val_one]

private noncomputable def retractPoly (π : ℂ →ₗ[ℚ] ℚ)
    (F : MvPolynomial (Fin 2) ℂ) : MvPolynomial (Fin 2) ℚ :=
  Finset.sum F.support (fun s => MvPolynomial.monomial s (π (MvPolynomial.coeff s F)))

private lemma retractPoly_coeff (π : ℂ →ₗ[ℚ] ℚ) (F : MvPolynomial (Fin 2) ℂ) (m : Fin 2 →₀ ℕ) :
    MvPolynomial.coeff m (retractPoly π F) = π (MvPolynomial.coeff m F) := by
  unfold retractPoly
  rw [MvPolynomial.coeff_sum]
  simp_rw [MvPolynomial.coeff_monomial]
  rw [Finset.sum_ite_eq']
  split_ifs with hm
  · rfl
  · have h0 : MvPolynomial.coeff m F = 0 := MvPolynomial.notMem_support_iff.mp hm
    rw [h0, map_zero]

private lemma retractPoly_add (π : ℂ →ₗ[ℚ] ℚ) (F G : MvPolynomial (Fin 2) ℂ) :
    retractPoly π (F + G) = retractPoly π F + retractPoly π G := by
  ext m
  simp only [MvPolynomial.coeff_add, retractPoly_coeff, map_add]

private lemma retractPoly_zero (π : ℂ →ₗ[ℚ] ℚ) :
    retractPoly π 0 = 0 := by
  ext m
  simp only [MvPolynomial.coeff_zero, retractPoly_coeff, map_zero]

private lemma retractPoly_sum {ι : Type*} (π : ℂ →ₗ[ℚ] ℚ) (s : Finset ι)
    (f : ι → MvPolynomial (Fin 2) ℂ) :
    retractPoly π (Finset.sum s f) = Finset.sum s (fun i => retractPoly π (f i)) := by
  ext m
  simp only [MvPolynomial.coeff_sum, retractPoly_coeff, map_sum]

private lemma retractPoly_map (π : ℂ →ₗ[ℚ] ℚ) (hπ : ∀ q : ℚ, π (algebraMap ℚ ℂ q) = q)
    (H : MvPolynomial (Fin 2) ℚ) :
    retractPoly π (MvPolynomial.map (algebraMap ℚ ℂ) H) = H := by
  ext m
  rw [retractPoly_coeff, MvPolynomial.coeff_map, hπ]

private lemma retractPoly_C_mul_map (π : ℂ →ₗ[ℚ] ℚ) (hπ : ∀ q : ℚ, π (algebraMap ℚ ℂ q) = q)
    (a : ℂ) (H : MvPolynomial (Fin 2) ℚ) :
    retractPoly π (MvPolynomial.C a * MvPolynomial.map (algebraMap ℚ ℂ) H) =
      MvPolynomial.C (π a) * H := by
  ext m
  have h1 : MvPolynomial.coeff m (MvPolynomial.C a * MvPolynomial.map (algebraMap ℚ ℂ) H) =
      (MvPolynomial.coeff m H) • a := by
    rw [MvPolynomial.coeff_C_mul, MvPolynomial.coeff_map, Algebra.smul_def, mul_comm]
  rw [retractPoly_coeff, h1, map_smul, MvPolynomial.coeff_C_mul, smul_eq_mul, mul_comm]

private lemma retractPoly_polyComp2 (π : ℂ →ₗ[ℚ] ℚ) (hπ : ∀ q : ℚ, π (algebraMap ℚ ℂ q) = q)
    (P Q : MvPolynomial (Fin 2) ℚ) (F : MvPolynomial (Fin 2) ℂ) :
    retractPoly π (polyComp2 (MvPolynomial.map (algebraMap ℚ ℂ) P)
                             (MvPolynomial.map (algebraMap ℚ ℂ) Q) F) =
      polyComp2R P Q (retractPoly π F) := by
  conv_lhs => rw [F.as_sum]
  conv_rhs => rw [F.as_sum]
  simp only [polyComp2, polyComp2R]
  rw [map_sum, retractPoly_sum, retractPoly_sum, map_sum]
  apply Finset.sum_congr rfl
  intro s _
  have hL : MvPolynomial.bind₁ ![MvPolynomial.map (algebraMap ℚ ℂ) P, MvPolynomial.map (algebraMap ℚ ℂ) Q]
      (MvPolynomial.monomial s (MvPolynomial.coeff s F)) =
      MvPolynomial.C (MvPolynomial.coeff s F) *
        MvPolynomial.map (algebraMap ℚ ℂ) (P ^ (s 0) * Q ^ (s 1)) := by
    rw [monomial_eq_C_mul_X_pow]
    simp [map_mul, map_pow]
    ring
  have hR : retractPoly π (MvPolynomial.monomial s (MvPolynomial.coeff s F)) =
      MvPolynomial.monomial s (π (MvPolynomial.coeff s F)) := by
    ext m
    rw [retractPoly_coeff, MvPolynomial.coeff_monomial, MvPolynomial.coeff_monomial]
    split_ifs <;> simp
  rw [hL, retractPoly_C_mul_map π hπ, hR, MvPolynomial.monomial_eq,
    Finsupp.prod_fintype _ _ (fun _ => pow_zero _), Fin.prod_univ_two]
  simp [map_mul, map_pow, Matrix.cons_val_zero, Matrix.cons_val_one]

/-- Upward Reduction 3: The Planar Jacobian Conjecture over `ℂ` implies the Planar Jacobian
    Conjecture over `ℚ`, proved via a `ℚ`-linear retraction `π : ℂ →ₗ[ℚ] ℚ` and inverse uniqueness. -/
theorem full_implies_over_q : PlanarJacobianFull → PlanarJacobianOverQ := by
  intro hFull
  refine ⟨fun P Q c hc hdet => ?_⟩
  let ι := algebraMap ℚ ℂ
  have hι_inj : Function.Injective ι := RingHom.injective ι
  let Pℂ := MvPolynomial.map ι P
  let Qℂ := MvPolynomial.map ι Q
  have hdetℂ : jacobianDet2 Pℂ Qℂ = MvPolynomial.C (ι c) := by
    unfold jacobianDet2 jacobianDet2R
    dsimp [Pℂ, Qℂ]
    rw [map_pderiv_rat_complex, map_pderiv_rat_complex, map_pderiv_rat_complex,
      map_pderiv_rat_complex, ← map_mul, ← map_mul, ← map_sub]
    change MvPolynomial.map ι (jacobianDet2R P Q) = MvPolynomial.C (ι c)
    rw [hdet, MvPolynomial.map_C]
  have hcℂ : ι c ≠ 0 := (map_ne_zero ι).mpr hc
  rcases hFull Pℂ Qℂ (ι c) hcℂ hdetℂ with ⟨Rℂ, Sℂ, hRℂ, hSℂ, hPℂ, hQℂ⟩
  obtain ⟨π, hπ_left⟩ := (Algebra.linearMap ℚ ℂ).exists_leftInverse_of_injective
    (LinearMap.ker_eq_bot.mpr hι_inj)
  have hπ : ∀ q : ℚ, π (ι q) = q := fun q => congrArg (fun f => f q) hπ_left
  let R := retractPoly π Rℂ
  let S := retractPoly π Sℂ
  have hPR : polyComp2R P Q R = MvPolynomial.X 0 := by
    dsimp [R]
    have hcomp := retractPoly_polyComp2 π hπ P Q Rℂ
    change retractPoly π (polyComp2R Pℂ Qℂ Rℂ) = polyComp2R P Q (retractPoly π Rℂ) at hcomp
    rw [← hcomp, hRℂ]
    simpa using retractPoly_map π hπ (MvPolynomial.X 0)
  have hPS : polyComp2R P Q S = MvPolynomial.X 1 := by
    dsimp [S]
    have hcomp := retractPoly_polyComp2 π hπ P Q Sℂ
    change retractPoly π (polyComp2R Pℂ Qℂ Sℂ) = polyComp2R P Q (retractPoly π Sℂ) at hcomp
    rw [← hcomp, hSℂ]
    simpa using retractPoly_map π hπ (MvPolynomial.X 1)
  have hmapR : MvPolynomial.map ι R = Rℂ := by
    have h1 : polyComp2 Pℂ Qℂ (MvPolynomial.map ι R) = MvPolynomial.X 0 := by
      rw [← map_polyComp2R_rat_complex, hPR, MvPolynomial.map_X]
    have h2 := congrArg (polyComp2 Rℂ Sℂ) h1
    change polyComp2R Rℂ Sℂ (polyComp2R Pℂ Qℂ (MvPolynomial.map ι R)) =
        polyComp2R Rℂ Sℂ (MvPolynomial.X 0) at h2
    rw [polyComp2R_assoc, hPℂ, hQℂ, polyComp2R_id, polyComp2R_X0] at h2
    exact h2
  have hmapS : MvPolynomial.map ι S = Sℂ := by
    have h1 : polyComp2 Pℂ Qℂ (MvPolynomial.map ι S) = MvPolynomial.X 1 := by
      rw [← map_polyComp2R_rat_complex, hPS, MvPolynomial.map_X]
    have h2 := congrArg (polyComp2 Rℂ Sℂ) h1
    change polyComp2R Rℂ Sℂ (polyComp2R Pℂ Qℂ (MvPolynomial.map ι S)) =
        polyComp2R Rℂ Sℂ (MvPolynomial.X 1) at h2
    rw [polyComp2R_assoc, hPℂ, hQℂ, polyComp2R_id, polyComp2R_X1] at h2
    exact h2
  have hmap_inj : Function.Injective (MvPolynomial.map (σ := Fin 2) ι) :=
    MvPolynomial.map_injective ι hι_inj
  refine ⟨R, S, hPR, hPS, ?_, ?_⟩
  · apply hmap_inj
    rw [map_polyComp2R_rat_complex, hmapR, hmapS, MvPolynomial.map_X]
    exact hPℂ
  · apply hmap_inj
    rw [map_polyComp2R_rat_complex, hmapR, hmapS, MvPolynomial.map_X]
    exact hQℂ

/-- Upward Reduction 4: Lefschetz principle (`ℚ → ℂ`) + the `ℚ`-Planar Jacobian Conjecture imply
    the full `ℂ`-Planar Jacobian Conjecture. -/
theorem lefschetz_and_over_q_imply_full :
    LefschetzQToC → PlanarJacobianOverQ → PlanarJacobianFull :=
  fun hLef hQ => hLef hQ

/-- Master conjunction bundling all four Track 6 Planar Jacobian upward reductions. -/
def statementProp : Prop :=
  (DegreeDivisibilityJC → PlanarJacobianFull) ∧
  (BBR2 → PlanarJacobianInjective → PlanarJacobianFull) ∧
  (PlanarJacobianFull → PlanarJacobianOverQ) ∧
  (LefschetzQToC → PlanarJacobianOverQ → PlanarJacobianFull)

theorem proof : statementProp :=
  ⟨degree_divisibility_implies_planar_jacobian,
   bbr2_and_injective_imply_full,
   full_implies_over_q,
   lefschetz_and_over_q_imply_full⟩
