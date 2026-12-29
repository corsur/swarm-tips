-- @lean-policy: 4
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Track 3 Stage A2 Foundation [Osterwalder–Seiler (1978) Reflection Positivity]:
    For every even lattice size `L ≥ 4`, inverse coupling `β > 0`, and bounded observable `f`
    supported on the strict positive-time half-lattice `halfLatticeLinks L`,
    `⟨f · (Θ f)⟩_{L, β} ≥ 0`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  YMReflectionPositivity
