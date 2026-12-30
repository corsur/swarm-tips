-- @lean-policy: 4
import SwarmProofs.Chains.Condorcet.Defs.V1

/-- Condorcet-4 Blueprint [Foundation 1]:
    Kreweras (1965) / Fishburn (1984) Maximal Lottery (Minimax) Theorem: every finite
    strict-preference election admits a probability distribution over candidates with expected
    pairwise opposition at most `n / 2` against every rival.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  CondorcetMinimaxAndFractional
