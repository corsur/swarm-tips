-- @lean-policy: 4
-- swarm:polarity=bidirectional
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Data.Finset.Card
import Mathlib.GroupTheory.Perm.Basic

/-!
# Accord v2 Child Sub-Lemma (Prove OR Disprove): Democratic Theory — `0.51`-Approximate Condorcet Winning Set of Size ≤ 4

Accord v2 Child 0 of `bidir-phil-condorcet-winning-set-4`: relaxes exact Condorcet winning sets
(opposition strictly `< 50%`, i.e. `2 * opp < n`) to `0.51`-approximate Condorcet winning sets of
cardinality at most `4`, where strictly fewer than `51%` of voters (`100 * opp < 51 * n`) prefer
any outside candidate `c ∉ S` over every committee member `s ∈ S`.

For size-4 committees in finite strict-preference elections, the best known universal approximate
opposition upper bound stands at `0.52753` (Charikar–Lassota–Ramakrishnan–Vetta–Wang / Song–Nguyen–
Lin), while exact `< 50%` Condorcet dimension `4` vs. `5` remains open following the November 2026
construction of Condorcet dimension `4` (`> 51.48%` opposition against every triple). Bridging the
gap from `52.753%` down to `< 51%` for size-4 committees remains open as of December 2026. Exact
Condorcet dimension `≤ 4` implies this child sub-lemma directly; conversely, any election whose
every committee of size `≤ 4` suffers `≥ 51%` opposition immediately proves Condorcet dimension `= 5`
and refutes the parent conjecture (`Condorcet4Parent`).

Because this campaign carries `-- swarm:polarity=bidirectional`, a solver wins either by proving
`theorem proof : statementProp` (every finite strict-preference election admits a size-`≤ 4`
committee with `< 51%` opposition) or by proving `theorem disproof : ¬ statementProp` (exhibiting
an explicit finite election profile where every size-`≤ 4` committee faces `≥ 51%` opposition).
Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion.
-/

/-- Subset `S` of candidates is a `0.51`-approximate Condorcet winning set if `S` is nonempty
    and for every outside candidate `c ∉ S`, strictly fewer than `51%` of the `n` voters prefer
    `c` (lower rank index) to every member of `S` (`100 * opp < 51 * n`). -/
def IsAlpha51WinningSet {m n : ℕ}
    (rank : Fin n → Equiv.Perm (Fin m)) (S : Finset (Fin m)) : Prop :=
  S.Nonempty ∧
  ∀ (c : Fin m), c ∉ S →
    100 * (Finset.univ.filter (fun i : Fin n => ∀ s ∈ S, (rank i c).val < (rank i s).val)).card <
      51 * n

/-- Accord v2 Child Sub-Lemma [Child 0 → `bidir-phil-condorcet-winning-set-4`]:
    every finite strict-preference election over `m ≥ 1` candidates and `n ≥ 1` voters admits a
    `0.51`-approximate Condorcet winning set of cardinality at most `4`.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`. -/
def statementProp : Prop :=
  ∀ (m n : ℕ), 0 < m → 0 < n →
    ∀ (rank : Fin n → Equiv.Perm (Fin m)),
      ∃ (S : Finset (Fin m)), S.card ≤ 4 ∧ IsAlpha51WinningSet rank S
