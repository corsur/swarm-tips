-- @lean-policy: 4
import SwarmProofs.Chains.BoundedGaps.Defs.V1

/-- Track 4 Unconditional Calibration Rung C3a [Polymath8b `M_{50}^{[ε]} > 4` on `ε`-Enlarged Simplex]:
    Existence of `ε ∈ [0, 1]` such that `MaynardVariationalBound 49 ε 4` holds on the Polymath8b
    `ε`-enlarged simplex `polymathSimplex 50 ε` (essential because `M_{50} < 4` on `Δ_{50}`).
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  PolymathM50EpsGt4
