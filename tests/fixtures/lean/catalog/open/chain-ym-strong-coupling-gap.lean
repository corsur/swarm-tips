-- @lean-policy: 4
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Track 3 Stage A1 Foundation [Osterwalder–Seiler (1978) Strong-Coupling Uniform Mass Gap]:
    There exists a coupling threshold `β₀ > 0` such that 4D `SU(2)` Wilson lattice gauge theory
    exhibits a volume-independent exponential mass gap `YMUniformGapAt β` for every `0 < β ≤ β₀`.
    Proved from SC1–SC4 in `proofs/millennium-chains/ym_upward_blueprint.lean` at `β₀ = 1/100`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  YMStrongCouplingGap
