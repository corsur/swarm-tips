-- @lean-policy: 4
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Millennium Frontier (Yang–Mills Mass Gap) [Child L1]: 4D `SU(2)` weak-coupling uniform mass
    gap for all `β ≥ 4`, using the canonical shared Haar probability measure in
    `SwarmProofs.Chains.YangMills.Defs.V1`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  YMWeakCouplingGap
