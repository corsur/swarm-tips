-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Track 3 Open Upward Target [Time-Axis Spatial-Plaquette Mass Gap at `β = 10`]:
    Asserts uniform Euclidean time-axis exponential decay of spatial-plaquette correlations at
    weak coupling `β = 10` (`YMTimeAxisGapAt 10`). Together with `YMTimeAxisEngine`, proved in
    `proofs/millennium-chains/ym_upward_blueprint.lean` to imply `YMBeta10Gap`.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  YMTimeAxisGapAt (10 : ℝ)
