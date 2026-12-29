-- @lean-policy: 4
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Track 3 Stage A1 Blueprint [SC3 — Plaquette-Graph Neumann Series Exponential Decay]:
    For any nonnegative link-interaction matrix `A` supported on `SharesPlaquette` with entries
    `≤ r` and `18 r < 1`, its Neumann series `D = ∑_{k=0}^∞ A^k` decays exponentially in the 4D
    torus distance `torusDist4` at explicit rate `log(1 / (18 r)) / 2`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  YM_SC3_PlaquetteGraphNeumann
