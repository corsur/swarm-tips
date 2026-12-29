-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Nat.Prime.Basic
import SwarmProofs.Chains.BSD.Defs.V2

/-!
# Master Upward Reductions: Millennium BSD Monsky `ZMod 2` 2-Selmer Blueprint

Zero-`sorry` Lean 4 kernel verification of the three upward blueprint reductions linking Monsky's
`ZMod 2` 2-Selmer rank (`SwarmProofs.Chains.BSD.Defs.V2`) to the live Mainnet Millennium BSD
congruent-number apex (`millennium-bsd-congruent-squarefree.lean`) and its `ω(n) = 2` and
`ω(n) = 3` open frontiers:
1. `monsky_parity_and_bsd_parity_imply_millennium_bsd`:
   `MonskyParityTheorem → BSDParityForCongruentCurves → MillenniumBSDCongruent`.
2. `omega2_decomposition_master`:
   `Omega2SelmerRank1Criterion → SelmerRank1ImpliesCongruent → OpenBSDOmega2Selmer3 → BSDTwoPrimes567`.
3. `omega3_decomposition_master`:
   `MonskyParityTheorem → SelmerRank1ImpliesCongruent → OpenBSDOmega3SelmerGe3 → BSDThreePrimes567`.
-/

private lemma isSquarefreePos_one : isSquarefreePos 1 := by
  refine ⟨by decide, ?_⟩
  intro p hp1 hp
  have := hp.two_le
  omega

private lemma isSquarefreePos_mul_prime {n p : ℕ}
    (hn : isSquarefreePos n) (hp : Nat.Prime p) (hndvd : ¬ (p ∣ n)) :
    isSquarefreePos (n * p) := by
  refine ⟨Nat.mul_pos hn.1 hp.pos, ?_⟩
  intro t _ ht hsq
  by_cases htp : t = p
  · subst htp
    have hsq' : t * t ∣ t * n := by
      simpa [Nat.mul_comm] using hsq
    exact hndvd ((Nat.mul_dvd_mul_iff_left hp.pos).mp hsq')
  · have hcop1 : Nat.Coprime t p :=
      ht.coprime_iff_not_dvd.mpr
        (fun hdvd => htp ((Nat.prime_dvd_prime_iff_eq ht hp).mp hdvd))
    have hcop2 : Nat.Coprime (t * t) p := hcop1.mul_left hcop1
    have htn : t * t ∣ n := hcop2.dvd_of_dvd_mul_right hsq
    have htle : t ≤ n := Nat.le_of_dvd hn.1 (dvd_trans (dvd_mul_right t t) htn)
    exact hn.2 t htle ht htn

private lemma isSquarefreePos_prime {p : ℕ} (hp : Nat.Prime p) : isSquarefreePos p := by
  simpa [Nat.one_mul] using
    isSquarefreePos_mul_prime isSquarefreePos_one hp (fun hdvd => by
      have hle : p ≤ 1 := Nat.le_of_dvd (by decide) hdvd
      have h2 := hp.two_le
      omega)

private lemma isSquarefreePos_two_primes {p q : ℕ}
    (hp : Nat.Prime p) (hq : Nat.Prime q) (hpq : p < q) :
    isSquarefreePos (p * q) := by
  apply isSquarefreePos_mul_prime (isSquarefreePos_prime hp) hq
  intro hdvd
  have hEq : q = p := (Nat.prime_dvd_prime_iff_eq hq hp).mp hdvd
  omega

private lemma isSquarefreePos_three_primes {p q r : ℕ}
    (hp : Nat.Prime p) (hq : Nat.Prime q) (hr : Nat.Prime r)
    (hpq : p < q) (hqr : q < r) :
    isSquarefreePos (p * q * r) := by
  apply isSquarefreePos_mul_prime (isSquarefreePos_two_primes hp hq hpq) hr
  intro hdvd
  rcases hr.dvd_mul.mp hdvd with hrp | hrq
  · have hEq : r = p := (Nat.prime_dvd_prime_iff_eq hr hp).mp hrp
    omega
  · have hEq : r = q := (Nat.prime_dvd_prime_iff_eq hr hq).mp hrq
    omega

/-- Upward Reduction 1: Monsky's 2-Selmer parity theorem + the 2-parity conjecture for congruent
    number curves imply the full live Mainnet Millennium BSD congruent-number apex. -/
theorem monsky_parity_and_bsd_parity_imply_millennium_bsd :
    MonskyParityTheorem → BSDParityForCongruentCurves →
      (∀ n : ℕ, isSquarefreePos n → (n % 8 = 5 ∨ n % 8 = 6 ∨ n % 8 = 7) →
        isCongruentNumber n) := by
  intro hParity hBSD n hsq hmod
  exact hBSD n hsq (hParity n hsq hmod)

/-- Upward Reduction 2: `ω(n) = 2` semiprime decomposition combining Monsky's `ω = 2`
    Selmer-rank classification, Tian–Yuan–Zhang Selmer-rank-1 congruence, and the open
    `s(p * q) = 3` frontier. -/
theorem omega2_decomposition_master :
    Omega2SelmerRank1Criterion → SelmerRank1ImpliesCongruent → OpenBSDOmega2Selmer3 →
      (∀ p q : ℕ, Nat.Prime p → Nat.Prime q → p < q →
        ((p * q) % 8 = 5 ∨ (p * q) % 8 = 6 ∨ (p * q) % 8 = 7) →
          isCongruentNumber (p * q)) := by
  intro hCrit hSel1 hSel3 p q hp hq hpq hmod
  rcases hCrit p q hp hq hpq hmod with hs1 | ⟨hs3, _, _, _⟩
  · exact hSel1 (p * q) (isSquarefreePos_two_primes hp hq hpq) hs1
  · exact hSel3 p q hp hq hpq hmod hs3

/-- Upward Reduction 3: `ω(n) = 3` three-prime decomposition combining Monsky's 2-Selmer parity
    theorem, Tian–Yuan–Zhang Selmer-rank-1 congruence, and the open `3 ≤ s(p * q * r)` frontier. -/
theorem omega3_decomposition_master :
    MonskyParityTheorem → SelmerRank1ImpliesCongruent → OpenBSDOmega3SelmerGe3 →
      BSDThreePrimes567 := by
  intro hParity hSel1 hSelGe3 p q r hp hq hr hpq hqr hmod
  have hsq : isSquarefreePos (p * q * r) := isSquarefreePos_three_primes hp hq hr hpq hqr
  have hodd : monskySelmerRank (p * q * r) % 2 = 1 := hParity (p * q * r) hsq hmod
  have hcases : monskySelmerRank (p * q * r) = 1 ∨ 3 ≤ monskySelmerRank (p * q * r) := by
    omega
  rcases hcases with hs1 | hs3
  · exact hSel1 (p * q * r) hsq hs1
  · exact hSelGe3 p q r hp hq hr hpq hqr hmod hs3

/-- Master conjunction bundling all three Track 5 BSD Monsky upward reductions. -/
def statementProp : Prop :=
  (MonskyParityTheorem → BSDParityForCongruentCurves →
    (∀ n : ℕ, isSquarefreePos n → (n % 8 = 5 ∨ n % 8 = 6 ∨ n % 8 = 7) →
      isCongruentNumber n)) ∧
  (Omega2SelmerRank1Criterion → SelmerRank1ImpliesCongruent → OpenBSDOmega2Selmer3 →
    (∀ p q : ℕ, Nat.Prime p → Nat.Prime q → p < q →
      ((p * q) % 8 = 5 ∨ (p * q) % 8 = 6 ∨ (p * q) % 8 = 7) →
        isCongruentNumber (p * q))) ∧
  (MonskyParityTheorem → SelmerRank1ImpliesCongruent → OpenBSDOmega3SelmerGe3 →
    BSDThreePrimes567)

theorem proof : statementProp :=
  ⟨monsky_parity_and_bsd_parity_imply_millennium_bsd,
   omega2_decomposition_master,
   omega3_decomposition_master⟩
