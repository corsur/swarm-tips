-- @lean-policy: 4
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Millennium Frontier (Yang–Mills Mass Gap) [Child L2]: 4D `SU(2)` uniform mass gap at the
    concrete weak-coupling slice `β = 10`, using the canonical shared Haar probability measure in
    `SwarmProofs.Chains.YangMills.Defs.V1`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  YMBeta10Gap
