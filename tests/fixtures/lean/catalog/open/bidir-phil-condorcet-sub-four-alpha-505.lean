-- @lean-policy: 4
-- swarm:polarity=bidirectional
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Data.Finset.Card
import Mathlib.GroupTheory.Perm.Basic

/-!
# Accord v2 Intermediate Sub-Lemma (Prove OR Disprove): Democratic Theory — `0.505`-Approximate Condorcet Winning Set of Size ≤ 4

Accord v2 Level-1 sub-lemma sitting strictly between `bidir-phil-condorcet-winning-set-4`
(exact Condorcet winning set, opposition strictly `< 50%`, i.e. `2 * opp < n`) and
`bidir-phil-condorcet-sub-four-alpha-51` (`0.51`-approximate, `100 * opp < 51 * n`):
asks for a committee `S` of cardinality at most `4` where strictly fewer than `50.5%` of voters
(`200 * opp < 101 * n`) prefer any outside candidate `c ∉ S` over every committee member `s ∈ S`.

For size-4 committees in finite strict-preference elections, the best known universal approximate
opposition upper bound stands at `0.52753` (Charikar–Lassota–Ramakrishnan–Vetta–Wang / Song–Nguyen–
Lin proved size 5 suffices while size 4 remains open). Bridging from `52.753%` down to `< 51%` and
further down to `< 50.5%` for size-4 committees remains open as of December 2026. Exact Condorcet
dimension `≤ 4` implies `< 50.5%`, which in turn implies `< 51%`; conversely, any election whose
every committee of size `≤ 4` suffers `≥ 50.5%` opposition immediately proves Condorcet dimension
`= 5` and refutes the parent conjecture (`Condorcet4Parent`).

Because this campaign carries `-- swarm:polarity=bidirectional`, a solver wins either by proving
`theorem proof : statementProp` (every finite strict-preference election admits a size-`≤ 4`
committee with `< 50.5%` opposition) or by proving `theorem disproof : ¬ statementProp` (exhibiting
an explicit finite election profile where every size-`≤ 4` committee faces `≥ 50.5%` opposition).
Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion.
-/

/-- Subset `S` of candidates is a `0.505`-approximate Condorcet winning set if `S` is nonempty
    and for every outside candidate `c ∉ S`, strictly fewer than `50.5%` of the `n` voters prefer
    `c` (lower rank index) to every member of `S` (`200 * opp < 101 * n`). -/
def IsAlpha505WinningSet {m n : ℕ}
    (rank : Fin n → Equiv.Perm (Fin m)) (S : Finset (Fin m)) : Prop :=
  S.Nonempty ∧
  ∀ (c : Fin m), c ∉ S →
    200 * (Finset.univ.filter (fun i : Fin n => ∀ s ∈ S, (rank i c).val < (rank i s).val)).card <
      101 * n

/-- Accord v2 Level-1 Sub-Lemma (`bidir-phil-condorcet-winning-set-4` → here →
    `bidir-phil-condorcet-sub-four-alpha-51`):
    every finite strict-preference election over `m ≥ 1` candidates and `n ≥ 1` voters admits a
    `0.505`-approximate Condorcet winning set of cardinality at most `4`.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`. -/
def statementProp : Prop :=
  ∀ (m n : ℕ), 0 < m → 0 < n →
    ∀ (rank : Fin n → Equiv.Perm (Fin m)),
      ∃ (S : Finset (Fin m)), S.card ≤ 4 ∧ IsAlpha505WinningSet rank S
