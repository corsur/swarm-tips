-- @lean-policy: 4
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Track 3 Stage A2 Engine [Dobrushin–Shlosman (1985) Finite-Volume Block Mixing Engine]:
    For any `β > 0`, satisfying the finite-volume Dobrushin–Shlosman block mixing condition
    `YMBlockDobrushin β` at a single finite radius `R ≥ 1` implies the full volume-independent
    4D mass gap `YMUniformGapAt β`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  YMBlockDobrushinEngine
