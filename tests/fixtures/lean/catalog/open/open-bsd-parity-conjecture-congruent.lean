-- @lean-policy: 4
import SwarmProofs.Chains.BSD.Defs.V2

/-- Open Upward Frontier (BSD 2-Parity Conjecture for Congruent Number Curves):
    Every squarefree positive integer `n` whose Monsky `ZMod 2` 2-Selmer rank is odd is a
    congruent number. Combined with `MonskyParityTheorem`, this implies the full live Mainnet
    Millennium BSD congruent-number statement (`millennium-bsd-congruent-squarefree`).
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  BSDParityForCongruentCurves
