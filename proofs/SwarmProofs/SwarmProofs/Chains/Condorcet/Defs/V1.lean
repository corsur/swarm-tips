/-
Copyright 2026 Swarm Tips contributors
SPDX-License-Identifier: Apache-2.0
-/

import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Data.Fintype.Powerset
import Mathlib.Data.Finset.Card
import Mathlib.Data.Real.Basic
import Mathlib.Data.Nat.Log
import Mathlib.GroupTheory.Perm.Basic
import Mathlib.Algebra.BigOperators.Group.Finset.Basic

/-- Number of voters who strictly prefer outside candidate `c` to every member of committee `S`
    (definitionally matches `bidir-phil-condorcet-winning-set-4.lean`). -/
def oppCount {m n : ℕ} (rank : Fin n → Equiv.Perm (Fin m))
    (S : Finset (Fin m)) (c : Fin m) : ℕ :=
  (Finset.univ.filter (fun i : Fin n => ∀ s ∈ S, (rank i c).val < (rank i s).val)).card

/-- Strict Condorcet winning set predicate
    (definitionally identical to `IsCondorcetWinningSet` in `bidir-phil-condorcet-winning-set-4.lean`). -/
def IsCondorcetSet {m n : ℕ} (rank : Fin n → Equiv.Perm (Fin m))
    (S : Finset (Fin m)) : Prop :=
  S.Nonempty ∧
  ∀ (c : Fin m), c ∉ S → 2 * oppCount rank S c < n

/-- Weak Condorcet winning set predicate: at most `n / 2` voters prefer any outside candidate `c`
    to every member of `S`. -/
def IsWeakCondorcetSet {m n : ℕ} (rank : Fin n → Equiv.Perm (Fin m))
    (S : Finset (Fin m)) : Prop :=
  S.Nonempty ∧
  ∀ (c : Fin m), c ∉ S → 2 * oppCount rank S c ≤ n

/-- Total weight of voters who strictly prefer `c` to every member of `S`. -/
def weightedOpp {m n : ℕ} (rank : Fin n → Equiv.Perm (Fin m)) (w : Fin n → ℕ)
    (S : Finset (Fin m)) (c : Fin m) : ℕ :=
  Finset.sum (Finset.univ.filter (fun i : Fin n => ∀ s ∈ S, (rank i c).val < (rank i s).val)) w

/-- Weighted Condorcet winning set predicate for integer voter weights `w : Fin n → ℕ`. -/
def IsWeightedCondorcetSet {m n : ℕ} (rank : Fin n → Equiv.Perm (Fin m)) (w : Fin n → ℕ)
    (S : Finset (Fin m)) : Prop :=
  S.Nonempty ∧
  ∀ (c : Fin m), c ∉ S → 2 * weightedOpp rank w S c < Finset.sum Finset.univ w

/-- Majority upper-set hyperedge `H(V, c)` associated with candidate `c` and voter coalition `V`:
    all candidates ranked at least as high as `c` by at least one voter in `V`. -/
def majUpperSet {m n : ℕ} (rank : Fin n → Equiv.Perm (Fin m))
    (V : Finset (Fin n)) (c : Fin m) : Finset (Fin m) :=
  Finset.univ.filter (fun s : Fin m => ∃ i ∈ V, (rank i s).val ≤ (rank i c).val)

/-- Hypergraph transversal predicate: `S` hits every majority upper-set hyperedge `majUpperSet V c`
    for every candidate `c` and every voter coalition `V` of size at least `n / 2`. -/
def IsMajHypergraphTransversal {m n : ℕ} (rank : Fin n → Equiv.Perm (Fin m))
    (S : Finset (Fin m)) : Prop :=
  ∀ (c : Fin m) (V : Finset (Fin n)), n ≤ 2 * V.card →
    (S ∩ majUpperSet rank V c).Nonempty

/-- Finite set of all nonempty candidate committees of cardinality at most `k`. -/
def committeesLe (m k : ℕ) : Finset (Finset (Fin m)) :=
  Finset.univ.filter (fun S : Finset (Fin m) => S.Nonempty ∧ S.card ≤ k)

/-- Count of outside candidates `c ∉ S` achieving `≥ n / 2` opposition against committee `S`. -/
def condorcetViolationCount {m n : ℕ} (rank : Fin n → Equiv.Perm (Fin m))
    (S : Finset (Fin m)) : ℕ :=
  (Finset.univ.filter (fun c : Fin m => c ∉ S ∧ n ≤ 2 * oppCount rank S c)).card

/-- Live Mainnet parent statement (`bidir-phil-condorcet-winning-set-4.lean`):
    every finite strict-preference election admits a Condorcet winning set of size `≤ 4`. -/
def Condorcet4Parent : Prop :=
  ∀ (m n : ℕ), 0 < m → 0 < n →
    ∀ (rank : Fin n → Equiv.Perm (Fin m)),
      ∃ (S : Finset (Fin m)), S.card ≤ 4 ∧ IsCondorcetSet rank S

/-- Weighted-profile formulation of Condorcet dimension `≤ 4`. -/
def Condorcet4Weighted : Prop :=
  ∀ (m n : ℕ), 0 < m → 0 < n →
    ∀ (rank : Fin n → Equiv.Perm (Fin m)) (w : Fin n → ℕ),
      0 < Finset.sum Finset.univ w →
        ∃ (S : Finset (Fin m)), S.card ≤ 4 ∧ IsWeightedCondorcetSet rank w S

/-- Majority-hypergraph transversal formulation of Condorcet dimension `≤ 4`. -/
def Condorcet4HypergraphTransversal : Prop :=
  ∀ (m n : ℕ), 0 < m → 0 < n →
    ∀ (rank : Fin n → Equiv.Perm (Fin m)),
      ∃ (S : Finset (Fin m)), S.card ≤ 4 ∧ IsMajHypergraphTransversal rank S

/-- Probabilistic-method (first-moment) certificate formulation of Condorcet dimension `≤ 4`:
    every election admits a probability distribution `μ` over nonempty committees of size `≤ 4`
    whose expected number of blocking outside candidates is strictly less than `1`. -/
def Condorcet4ProbabilisticCert : Prop :=
  ∀ (m n : ℕ), 0 < m → 0 < n →
    ∀ (rank : Fin n → Equiv.Perm (Fin m)),
      ∃ (μ : Finset (Fin m) → ℝ),
        (∀ S ∈ committeesLe m 4, 0 ≤ μ S) ∧
        (Finset.sum (committeesLe m 4) μ = 1) ∧
        (Finset.sum (committeesLe m 4)
          (fun S => μ S * (condorcetViolationCount rank S : ℝ)) < 1)

/-- Weak Condorcet winning set size `≤ 4` (opposition `≤ n / 2` for all outside candidates). -/
def Condorcet4Weak : Prop :=
  ∀ (m n : ℕ), 0 < m → 0 < n →
    ∀ (rank : Fin n → Equiv.Perm (Fin m)),
      ∃ (S : Finset (Fin m)), S.card ≤ 4 ∧ IsWeakCondorcetSet rank S

/-- Odd-electorate Condorcet winning set size `≤ 4` (strict opposition `< n / 2` for odd `n`). -/
def Condorcet4Odd : Prop :=
  ∀ (m n : ℕ), 0 < m → Odd n →
    ∀ (rank : Fin n → Equiv.Perm (Fin m)),
      ∃ (S : Finset (Fin m)), S.card ≤ 4 ∧ IsCondorcetSet rank S

/-- Kreweras (1965) / Fishburn (1984) Maximal Lottery (Minimax) Theorem:
    every finite strict-preference election admits a probability lottery `p` over candidates
    whose expected opposition against every candidate `c` is at most `n / 2`. -/
def CondorcetMinimaxAndFractional : Prop :=
  ∀ (m n : ℕ), 0 < m → 0 < n →
    ∀ (rank : Fin n → Equiv.Perm (Fin m)),
      ∃ (p : Fin m → ℝ),
        (∀ s : Fin m, 0 ≤ p s) ∧
        (Finset.sum Finset.univ p = 1) ∧
        (∀ c : Fin m,
          Finset.sum Finset.univ (fun s : Fin m => p s * (oppCount rank {s} c : ℝ)) ≤
            (n : ℝ) / 2)

/-- Elkind–Lang–Saffidine (2011) `⌊log₂ m⌋ + 1` bound and Song–Nguyen–Lin (2025/2026) universal
    size-`≤ 5` Condorcet winning set theorem. -/
def CondorcetELSLogAndSize5 : Prop :=
  (∀ (m n : ℕ), 0 < m → 0 < n →
    ∀ (rank : Fin n → Equiv.Perm (Fin m)),
      ∃ (S : Finset (Fin m)), S.card ≤ Nat.log 2 m + 1 ∧ IsCondorcetSet rank S) ∧
  (∀ (m n : ℕ), 0 < m → 0 < n →
    ∀ (rank : Fin n → Equiv.Perm (Fin m)),
      ∃ (S : Finset (Fin m)), S.card ≤ 5 ∧ IsCondorcetSet rank S)

-- Computable sanity checks on committees and opposition counts:
#guard (committeesLe 3 2).card = 6
#guard oppCount (fun _ : Fin 1 => Equiv.refl (Fin 3)) ({(0 : Fin 3)} : Finset (Fin 3)) 2 = 0
#guard oppCount (fun _ : Fin 1 => Equiv.refl (Fin 3)) ({(2 : Fin 3)} : Finset (Fin 3)) 0 = 1
