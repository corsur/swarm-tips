-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Track 3 Open Frontier [Wilson Confinement / Positive String Tension Area Law for All `β > 0`]:
    For every inverse coupling `β > 0`, rectangular `R × T` Wilson loop expectations in 4D `SU(2)`
    Wilson lattice gauge theory decay exponentially in the enclosed area `R · T` with strictly
    positive string tension `σ(β) > 0`, uniformly across all lattice sizes `L ≥ max(4, 2R, 2T)`.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  YMWilsonAreaLaw
