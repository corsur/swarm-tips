-- @lean-policy: 4
import SwarmProofs.Chains.BSD.Defs.V2

/-- BSD Monsky Blueprint [Foundation M2]:
    Classical 2-Descent Rank-Zero Criterion: if a squarefree positive integer `n` has
    `monskySelmerRank n = 0`, then `E_n(ℚ)` has rank `0` and `n` is not a congruent number.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  TwoDescentRankZero
