-- @lean-policy: 4
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Millennium Frontier (Yang–Mills Mass Gap) [Parent]: 4D `SU(2)` Wilson lattice gauge theory
    uniform mass gap across all inverse couplings `β > 0` and all lattice sizes `L ≥ 4`, using
    the canonical shared Haar probability measure in `SwarmProofs.Chains.YangMills.Defs.V1`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  YMUniformGap
