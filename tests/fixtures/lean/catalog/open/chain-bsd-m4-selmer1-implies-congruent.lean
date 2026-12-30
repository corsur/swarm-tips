-- @lean-policy: 4
import SwarmProofs.Chains.BSD.Defs.V2

/-- BSD Monsky Blueprint [Foundation M4]:
    Tian (2014) / Tian–Yuan–Zhang (2017) Selmer-rank-1 Congruence Theorem: every squarefree
    positive integer `n` with `monskySelmerRank n = 1` is a congruent number.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  SelmerRank1ImpliesCongruent
