-- @lean-policy: 4
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Track 3 Stage A1 Blueprint [SC4 — Plaquette Observable Boundedness, Locality & Oscillation]:
    Every 4D `SU(2)` elementary plaquette observable `plaqObs L · x μ ν` satisfies `|plaqObs| ≤ 1`,
    has zero link oscillation outside `plaqLinks L x μ ν`, link oscillation `≤ 2` everywhere, and
    all four links in `plaqLinks L x μ ν` lie within `torusDist4 ≤ 1` of anchor site `x`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  YM_SC4_PlaquetteBounds
