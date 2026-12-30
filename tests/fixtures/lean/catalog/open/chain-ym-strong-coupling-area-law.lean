-- @lean-policy: 4
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Track 3 Stage A2 Foundation [Osterwalder–Seiler (1978) Strong-Coupling Wilson Area Law]:
    There exists `β₀ > 0` such that for all `0 < β ≤ β₀`, rectangular `R × T` Wilson loop
    expectations in 4D `SU(2)` lattice gauge theory obey an exponential area law
    `|⟨W_{R × T}⟩_{L, β}| ≤ C · exp(-σ · R · T)` with strictly positive string tension `σ > 0`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  YMStrongCouplingAreaLaw
