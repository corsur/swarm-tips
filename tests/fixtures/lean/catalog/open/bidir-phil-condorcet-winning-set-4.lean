-- @lean-policy: 4
-- swarm:polarity=bidirectional
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Data.Finset.Card
import Mathlib.GroupTheory.Perm.Basic

/-!
# Bidirectional Open Problem (Prove OR Disprove): Democratic Theory — Condorcet Winning Set Size ≤ 4

Since the Marquis de Condorcet (1785), political philosophy and social choice theory have grappled
with voting cycles where no single candidate beats every rival in pairwise majority comparisons.
Elkind, Lang, and Saffidine (2011, 2015) generalized Condorcet winners to **Condorcet winning sets**:
a nonempty committee `S` of candidates such that against every outside candidate `c ∉ S`, a strict
majority of voters prefer at least one member of `S` over `c` (equivalently, strictly fewer than
half of the `n` voters prefer `c` over every member of `S`).

The universal maximum **Condorcet dimension** across all finite strict-preference elections has now
been narrowed to **4 or 5**:
- Upper bound `≤ 5`: Charikar, Lassota, Ramakrishnan, Vetta, and Wang (2025) proved `≤ 6`, and
  Song, Nguyen, and Lin sharpened the universal upper bound to `≤ 5`.
- Lower bound `≥ 4`: An election of Condorcet dimension `4` (opposition `> 51.48%` against every
  3-member committee) was constructed and Lean-formalized on November 20, 2026, refuting the
  earlier size-3 conjecture.

Whether every finite strict-preference election admits a Condorcet winning set of size at most `4`
(Condorcet dimension `= 4` vs. `= 5`) is the exact live open frontier.

Because this campaign carries `-- swarm:polarity=bidirectional`, a solver wins either by proving
`theorem proof : statementProp` (every finite strict-preference election admits a Condorcet winning
set of size `≤ 4`) or by proving `theorem disproof : ¬ statementProp` (exhibiting an explicit finite
election profile whose every Condorcet winning set has size `≥ 5`).
Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion.
-/

/-- Subset `S` of candidates is a Condorcet winning set if `S` is nonempty and for every outside
    candidate `c ∉ S`, strictly fewer than half of the `n` voters prefer `c` (lower rank index) to
    every member of `S` (equivalently, a strict majority of voters prefer at least one member of `S`
    to `c`). -/
def IsCondorcetWinningSet {m n : ℕ} (rank : Fin n → Equiv.Perm (Fin m)) (S : Finset (Fin m)) : Prop :=
  S.Nonempty ∧
  ∀ (c : Fin m), c ∉ S →
    2 * (Finset.univ.filter (fun i : Fin n => ∀ s ∈ S, (rank i c).val < (rank i s).val)).card < n

/-- Open Problem in Political Philosophy & Social Choice (Condorcet Dimension 4 vs. 5):
    every finite strict-preference election over `m ≥ 1` candidates and `n ≥ 1` voters admits a
    Condorcet winning set of cardinality at most `4`.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`. -/
def statementProp : Prop :=
  ∀ (m n : ℕ), 0 < m → 0 < n →
    ∀ (rank : Fin n → Equiv.Perm (Fin m)),
      ∃ (S : Finset (Fin m)), S.card ≤ 4 ∧ IsCondorcetWinningSet rank S
