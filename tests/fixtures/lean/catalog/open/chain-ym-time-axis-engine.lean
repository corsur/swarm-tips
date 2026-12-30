-- @lean-policy: 4
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Track 3 Stage A2 Engine [Osterwalder–Seiler Time-Axis Transfer-Matrix Engine]:
    For any `β > 0`, a uniform time-axis exponential decay gap for spatial plaquettes
    (`YMTimeAxisGapAt β`) implies the full 4D plaquette–plaquette mass gap `YMUniformGapAt β`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  YMTimeAxisEngine
