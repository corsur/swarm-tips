-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Nat.Prime.Basic
import SwarmProofs.Chains.BSD.Defs.V1

/-!
# Master Reduction Verification: Millennium BSD Congruent Number Multi-Level DAG

Zero-`sorry` Lean 4 kernel verification linking the live Mainnet Millennium BSD congruent-number
apex (`millennium-bsd-congruent-squarefree.lean`) to its `ω(n) = 3` and `ω(n) = 4` squarefree
children and the exact 3-way residue-class conjunctive decomposition of `ω(n) = 3`:
1. `MillenniumBSDCongruent → BSDThreePrimes567` (proving `p * q * r` is `isSquarefreePos` for
   any distinct primes `p < q < r`);
2. `MillenniumBSDCongruent → BSDFourPrimes567` (proving `p * q * r * s` is `isSquarefreePos`
   for any distinct primes `p < q < r < s`);
3. `(BSDThreePrimesMod5 ∧ BSDThreePrimesMod6 ∧ BSDThreePrimesMod7) ↔ BSDThreePrimes567`
   (proving exact 3-way conjunctive equivalence, including `p = 2` whenever `p < q < r` are
   primes with `(p * q * r) % 8 = 6`).

All statements match their on-chain catalog files verbatim.
-/

/-- A positive integer `n` is squarefree if no prime `p ≤ n` has `p² ∣ n`. -/
def isSquarefreePos (n : ℕ) : Prop :=
  0 < n ∧ ∀ p ≤ n, Nat.Prime p → ¬ (p * p ∣ n)

/-- Live Mainnet Millennium Apex (`millennium-bsd-congruent-squarefree.lean`). -/
def MillenniumBSDCongruent : Prop :=
  ∀ (n : ℕ), isSquarefreePos n → (n % 8 = 5 ∨ n % 8 = 6 ∨ n % 8 = 7) →
    isCongruentNumber n

/-- Universal `ω(n) = 3` slice (`open-bsd-congruent-three-primes-567.lean`). -/
def BSDThreePrimes567 : Prop :=
  ∀ (p q r : ℕ), Nat.Prime p → Nat.Prime q → Nat.Prime r →
    p < q → q < r →
    ((p * q * r) % 8 = 5 ∨ (p * q * r) % 8 = 6 ∨ (p * q * r) % 8 = 7) →
      isCongruentNumber (p * q * r)

/-- Universal `ω(n) = 4` slice (`open-bsd-congruent-four-primes-567.lean`). -/
def BSDFourPrimes567 : Prop :=
  ∀ (p q r s : ℕ), Nat.Prime p → Nat.Prime q → Nat.Prime r → Nat.Prime s →
    p < q → q < r → r < s →
    ((p * q * r * s) % 8 = 5 ∨ (p * q * r * s) % 8 = 6 ∨ (p * q * r * s) % 8 = 7) →
      isCongruentNumber (p * q * r * s)

/-- Residue `5 (mod 8)` slice of `ω(n) = 3` (`open-bsd-congruent-three-primes-mod8-5.lean`). -/
def BSDThreePrimesMod5 : Prop :=
  ∀ (p q r : ℕ), Nat.Prime p → Nat.Prime q → Nat.Prime r →
    p < q → q < r → (p * q * r) % 8 = 5 →
      isCongruentNumber (p * q * r)

/-- Residue `6 (mod 8)` slice of `ω(n) = 3` (`open-bsd-congruent-three-primes-mod8-6.lean`). -/
def BSDThreePrimesMod6 : Prop :=
  ∀ (q r : ℕ), Nat.Prime q → Nat.Prime r →
    2 < q → q < r → (2 * q * r) % 8 = 6 →
      isCongruentNumber (2 * q * r)

/-- Residue `7 (mod 8)` slice of `ω(n) = 3` (`open-bsd-congruent-three-primes-mod8-7.lean`). -/
def BSDThreePrimesMod7 : Prop :=
  ∀ (p q r : ℕ), Nat.Prime p → Nat.Prime q → Nat.Prime r →
    p < q → q < r → (p * q * r) % 8 = 7 →
      isCongruentNumber (p * q * r)

/-- Master Reduction Theorem for the Millennium BSD Congruent Number Frontier DAG. -/
def statementProp : Prop :=
  (MillenniumBSDCongruent → BSDThreePrimes567) ∧
  (MillenniumBSDCongruent → BSDFourPrimes567) ∧
  ((BSDThreePrimesMod5 ∧ BSDThreePrimesMod6 ∧ BSDThreePrimesMod7) ↔ BSDThreePrimes567)

lemma isSquarefreePos_one : isSquarefreePos 1 := by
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

private lemma isSquarefreePos_four_primes {p q r s : ℕ}
    (hp : Nat.Prime p) (hq : Nat.Prime q) (hr : Nat.Prime r) (hs : Nat.Prime s)
    (hpq : p < q) (hqr : q < r) (hrs : r < s) :
    isSquarefreePos (p * q * r * s) := by
  apply isSquarefreePos_mul_prime (isSquarefreePos_three_primes hp hq hr hpq hqr) hs
  intro hdvd
  rcases hs.dvd_mul.mp hdvd with hspq | hsr
  · rcases hs.dvd_mul.mp hspq with hsp | hsq
    · have hEq : s = p := (Nat.prime_dvd_prime_iff_eq hs hp).mp hsp
      omega
    · have hEq : s = q := (Nat.prime_dvd_prime_iff_eq hs hq).mp hsq
      omega
  · have hEq : s = r := (Nat.prime_dvd_prime_iff_eq hs hr).mp hsr
    omega

private lemma bsd_apex_implies_three_primes_aux :
    MillenniumBSDCongruent → BSDThreePrimes567 := by
  intro hApex p q r hp hq hr hpq hqr hmod
  exact hApex (p * q * r) (isSquarefreePos_three_primes hp hq hr hpq hqr) hmod

private lemma bsd_apex_implies_four_primes_aux :
    MillenniumBSDCongruent → BSDFourPrimes567 := by
  intro hApex p q r s hp hq hr hs hpq hqr hrs hmod
  exact hApex (p * q * r * s) (isSquarefreePos_four_primes hp hq hr hs hpq hqr hrs) hmod

private lemma bsd_three_primes_mod_decomp_aux :
    (BSDThreePrimesMod5 ∧ BSDThreePrimesMod6 ∧ BSDThreePrimesMod7) ↔ BSDThreePrimes567 := by
  constructor
  · rintro ⟨h5, h6, h7⟩ p q r hp hq hr hpq hqr hmod
    rcases hmod with hm5 | hm6 | hm7
    · exact h5 p q r hp hq hr hpq hqr hm5
    · have h2dvd : 2 ∣ p * q * r := Nat.dvd_of_mod_eq_zero (by omega)
      have h2p : 2 ∣ p ∨ 2 ∣ q ∨ 2 ∣ r := by
        rcases Nat.prime_two.dvd_mul.mp h2dvd with hpq2 | hr2
        · rcases Nat.prime_two.dvd_mul.mp hpq2 with hp2 | hq2
          · exact Or.inl hp2
          · exact Or.inr (Or.inl hq2)
        · exact Or.inr (Or.inr hr2)
      have hp_eq2 : p = 2 := by
        have h2le : 2 ≤ p := hp.two_le
        rcases h2p with hp2 | hq2 | hr2
        · exact ((Nat.prime_dvd_prime_iff_eq Nat.prime_two hp).mp hp2).symm
        · have hq_eq2 : 2 = q := (Nat.prime_dvd_prime_iff_eq Nat.prime_two hq).mp hq2
          omega
        · have hr_eq2 : 2 = r := (Nat.prime_dvd_prime_iff_eq Nat.prime_two hr).mp hr2
          omega
      subst hp_eq2
      exact h6 q r hq hr hpq hqr hm6
    · exact h7 p q r hp hq hr hpq hqr hm7
  · intro hAll
    refine ⟨?_, ?_, ?_⟩
    · intro p q r hp hq hr hpq hqr hm5
      exact hAll p q r hp hq hr hpq hqr (Or.inl hm5)
    · intro q r hq hr h2q hqr hm6
      exact hAll 2 q r Nat.prime_two hq hr h2q hqr (Or.inr (Or.inl hm6))
    · intro p q r hp hq hr hpq hqr hm7
      exact hAll p q r hp hq hr hpq hqr (Or.inr (Or.inr hm7))

theorem proof : statementProp :=
  ⟨bsd_apex_implies_three_primes_aux,
   bsd_apex_implies_four_primes_aux,
   bsd_three_primes_mod_decomp_aux⟩

theorem bsd_apex_implies_three_primes : MillenniumBSDCongruent → BSDThreePrimes567 :=
  proof.1

theorem bsd_apex_implies_four_primes : MillenniumBSDCongruent → BSDFourPrimes567 :=
  proof.2.1

theorem bsd_three_primes_mod_decomp :
    (BSDThreePrimesMod5 ∧ BSDThreePrimesMod6 ∧ BSDThreePrimesMod7) ↔ BSDThreePrimes567 :=
  proof.2.2
