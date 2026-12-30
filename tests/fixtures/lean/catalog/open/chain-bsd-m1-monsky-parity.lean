-- @lean-policy: 4
import SwarmProofs.Chains.BSD.Defs.V2

/-- BSD Monsky Blueprint [Foundation M1]:
    Monsky (1990) 2-Selmer Parity Theorem: for every squarefree positive integer
    `n ≡ 5, 6, or 7 (mod 8)`, Monsky's `ZMod 2` 2-Selmer rank `monskySelmerRank n` is odd.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  MonskyParityTheorem
