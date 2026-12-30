/-
Copyright 2026 Swarm Tips contributors
SPDX-License-Identifier: Apache-2.0
-/

import SwarmProofs.Chains.BSD.Defs.V1
import SwarmProofs.Chains.RHLagarias.Defs.V1
import Mathlib.Data.ZMod.Basic
import Mathlib.Data.Matrix.Basic
import Mathlib.LinearAlgebra.Matrix.Rank
import Mathlib.Data.Nat.Factors
import Mathlib.NumberTheory.LegendreSymbol.JacobiSymbol

/-- Universal `ω(n) = 3` slice of the Birch and Swinnerton-Dyer congruent-number conjecture
    (verbatim match to `open-bsd-congruent-three-primes-567.lean`). -/
def BSDThreePrimes567 : Prop :=
  ∀ (p q r : ℕ), Nat.Prime p → Nat.Prime q → Nat.Prime r →
    p < q → q < r →
    ((p * q * r) % 8 = 5 ∨ (p * q * r) % 8 = 6 ∨ (p * q * r) % 8 = 7) →
      isCongruentNumber (p * q * r)

/-- Additive `ZMod 2` Legendre/Jacobi bit: `1` iff the Jacobi symbol `(a / p) = -1`, else `0`.
    Avoids `[Fact p.Prime]` typeclass boilerplate completely. -/
def legendreBit (a : ℤ) (p : ℕ) : ZMod 2 :=
  if jacobiSym a p = -1 then 1 else 0

/-- Sorted deduplicated list of odd prime factors of `n`. -/
def oddPrimeList (n : ℕ) : List ℕ :=
  (n.primeFactorsList.filter (fun p => p ≠ 2)).dedup

/-- Off-diagonal quadratic-residue incidence block `A ∈ M_{k×k}(ZMod 2)` for Monsky's 2-Selmer
    matrix: `A_{i,j} = legendreBit (p_j) (p_i)` for `i ≠ j`, and diagonal entries equal the row
    sums `∑_{j ≠ i} A_{i,j}` (equivalently `legendreBit (n / p_i) (p_i)`). -/
def monskyBlockA (ps : List ℕ) : Matrix (Fin ps.length) (Fin ps.length) (ZMod 2) :=
  Matrix.of fun i j =>
    if i = j then
      Finset.sum (Finset.univ.erase i) (fun l => legendreBit (ps.get l : ℤ) (ps.get i))
    else
      legendreBit (ps.get j : ℤ) (ps.get i)

/-- Diagonal block `D_{-1} = diag(legendreBit (-1) p_i)` over `ZMod 2`. -/
def monskyDiagNeg1 (ps : List ℕ) : Matrix (Fin ps.length) (Fin ps.length) (ZMod 2) :=
  Matrix.diagonal (fun i => legendreBit (-1) (ps.get i))

/-- Diagonal block `D_2 = diag(legendreBit 2 p_i)` over `ZMod 2`. -/
def monskyDiagTwo (ps : List ℕ) : Matrix (Fin ps.length) (Fin ps.length) (ZMod 2) :=
  Matrix.diagonal (fun i => legendreBit 2 (ps.get i))

/-- Monsky's `2k × 2k` `ZMod 2` 2-Selmer matrix for odd squarefree `n = ∏ p_i`:
    `[[A + D_2, D_2], [D_2, A + D_{-1} + D_2]]`. -/
def monskyMatrixOdd (ps : List ℕ) :
    Matrix (Fin ps.length ⊕ Fin ps.length) (Fin ps.length ⊕ Fin ps.length) (ZMod 2) :=
  Matrix.fromBlocks
    (monskyBlockA ps + monskyDiagTwo ps)
    (monskyDiagTwo ps)
    (monskyDiagTwo ps)
    (monskyBlockA ps + monskyDiagNeg1 ps + monskyDiagTwo ps)

/-- Monsky's `2k × 2k` symmetric `ZMod 2` 2-Selmer matrix for even squarefree `n = 2 ∏ p_i`:
    `[[D_2, A + D_2], [Aᵀ + D_2, D_{-1}]]`. -/
def monskyMatrixEven (ps : List ℕ) :
    Matrix (Fin ps.length ⊕ Fin ps.length) (Fin ps.length ⊕ Fin ps.length) (ZMod 2) :=
  Matrix.fromBlocks
    (monskyDiagTwo ps)
    (monskyBlockA ps + monskyDiagTwo ps)
    (Matrix.transpose (monskyBlockA ps) + monskyDiagTwo ps)
    (monskyDiagNeg1 ps)

/-- Monsky 2-Selmer rank `s(n) = dim_{F_2} Sel_2(E_n) - 2 = 2k - rank_{F_2}(M_n)` of the
    congruent-number elliptic curve `E_n : y² = x³ - n² x`. -/
noncomputable def monskySelmerRank (n : ℕ) : ℕ :=
  let ps := oddPrimeList n
  2 * ps.length -
    if n % 2 = 1 then (monskyMatrixOdd ps).rank else (monskyMatrixEven ps).rank

/-- Monsky (1990) `2p` Theorem: every `2q` with prime `q ≡ 3` or `7 (mod 8)` is congruent. -/
def Monsky2PTheorem : Prop :=
  ∀ (q : ℕ), Nat.Prime q → (q % 8 = 3 ∨ q % 8 = 7) → isCongruentNumber (2 * q)

/-- Monsky (1990) 2-Selmer Parity Theorem: every squarefree `n ≡ 5, 6, 7 (mod 8)` has odd
    2-Selmer rank `s(n) ≡ 1 (mod 2)`. -/
def MonskyParityTheorem : Prop :=
  ∀ (n : ℕ), isSquarefreePos n → (n % 8 = 5 ∨ n % 8 = 6 ∨ n % 8 = 7) →
    monskySelmerRank n % 2 = 1

/-- Classical 2-descent rank-zero criterion: if `s(n) = 0`, then `rank(E_n(ℚ)) = 0`, so `n` is
    not a congruent number. -/
def TwoDescentRankZero : Prop :=
  ∀ (n : ℕ), isSquarefreePos n → monskySelmerRank n = 0 → ¬ isCongruentNumber n

/-- Exact `ω(n) = 2` Monsky 2-Selmer rank classification for semiprimes `p < q` with
    `p * q ≡ 5, 6, or 7 (mod 8)`: either `s(p * q) = 1`, or `s(p * q) = 3` (which occurs
    precisely when `2 < p`, one prime is `≡ 1 (mod 8)` and the other `≡ 5, 7 (mod 8)`, and
    `(p / q) = +1`). -/
def Omega2SelmerRank1Criterion : Prop :=
  ∀ (p q : ℕ), Nat.Prime p → Nat.Prime q → p < q →
    ((p * q) % 8 = 5 ∨ (p * q) % 8 = 6 ∨ (p * q) % 8 = 7) →
      monskySelmerRank (p * q) = 1 ∨
      (monskySelmerRank (p * q) = 3 ∧ 2 < p ∧
        ((p % 8 = 1 ∧ (q % 8 = 5 ∨ q % 8 = 7)) ∨
         (q % 8 = 1 ∧ (p % 8 = 5 ∨ p % 8 = 7))) ∧
        jacobiSym (p : ℤ) q = 1)

/-- Tian (2014) / Tian–Yuan–Zhang (2017) Selmer-rank-1 congruence theorem: every squarefree
    positive integer `n` with Monsky 2-Selmer rank `s(n) = 1` is a congruent number. -/
def SelmerRank1ImpliesCongruent : Prop :=
  ∀ (n : ℕ), isSquarefreePos n → monskySelmerRank n = 1 → isCongruentNumber n

/-- Open 2-Parity Conjecture for congruent-number curves `E_n`: every squarefree positive `n`
    with odd Monsky 2-Selmer rank `s(n) ≡ 1 (mod 2)` has positive Mordell–Weil rank, hence is a
    congruent number. -/
def BSDParityForCongruentCurves : Prop :=
  ∀ (n : ℕ), isSquarefreePos n → monskySelmerRank n % 2 = 1 → isCongruentNumber n

/-- Open `ω(n) = 2` Selmer-rank-3 BSD frontier: every semiprime `p * q` (`p < q` prime) with
    `p * q ≡ 5, 6, or 7 (mod 8)` and Monsky 2-Selmer rank `s(p * q) = 3` is a congruent number. -/
def OpenBSDOmega2Selmer3 : Prop :=
  ∀ (p q : ℕ), Nat.Prime p → Nat.Prime q → p < q →
    ((p * q) % 8 = 5 ∨ (p * q) % 8 = 6 ∨ (p * q) % 8 = 7) →
      monskySelmerRank (p * q) = 3 → isCongruentNumber (p * q)

/-- Open `ω(n) = 3` Selmer-rank-`≥ 3` BSD frontier: every squarefree product `p * q * r`
    (`p < q < r` prime) with `p * q * r ≡ 5, 6, or 7 (mod 8)` and Monsky 2-Selmer rank
    `3 ≤ s(p * q * r)` is a congruent number. -/
def OpenBSDOmega3SelmerGe3 : Prop :=
  ∀ (p q r : ℕ), Nat.Prime p → Nat.Prime q → Nat.Prime r → p < q → q < r →
    ((p * q * r) % 8 = 5 ∨ (p * q * r) % 8 = 6 ∨ (p * q * r) % 8 = 7) →
      3 ≤ monskySelmerRank (p * q * r) → isCongruentNumber (p * q * r)

-- Computable sanity checks on Legendre bits, odd prime lists, and Monsky matrix entries:
#guard legendreBit (-1) 3 = 1
#guard legendreBit (-1) 5 = 0
#guard legendreBit 2 3 = 1
#guard legendreBit 2 5 = 1
#guard legendreBit 2 7 = 0
#guard legendreBit 2 17 = 0
#guard oddPrimeList 30 = [3, 5]
#guard oddPrimeList 105 = [3, 5, 7]
#guard monskyMatrixOdd [5] (Sum.inl ⟨0, by decide⟩) (Sum.inl ⟨0, by decide⟩) = 1
#guard monskyMatrixOdd [5] (Sum.inr ⟨0, by decide⟩) (Sum.inr ⟨0, by decide⟩) = 1
#guard monskyMatrixEven [3] (Sum.inl ⟨0, by decide⟩) (Sum.inl ⟨0, by decide⟩) = 1
#guard monskyMatrixEven [3] (Sum.inr ⟨0, by decide⟩) (Sum.inr ⟨0, by decide⟩) = 1
#guard monskyMatrixEven [5] (Sum.inr ⟨0, by decide⟩) (Sum.inr ⟨0, by decide⟩) = 0
