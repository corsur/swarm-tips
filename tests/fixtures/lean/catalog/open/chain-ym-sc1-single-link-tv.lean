-- @lean-policy: 4
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Track 3 Stage A1 Blueprint [SC1 — Single-Link Dobrushin Total-Variation Contraction]:
    For 4D `SU(2)` Wilson lattice gauge theory (`L ≥ 4`, `β > 0`), the single-link Dobrushin
    interdependence coefficient `C_{e, e'}(L, β)` is nonnegative, vanishes whenever links `e, e'`
    share no elementary plaquette, and satisfies `C_{e, e'}(L, β) ≤ 1 - exp(-4β)` whenever they
    share a plaquette. Combined with SC2–SC4 in `proofs/millennium-chains/ym_upward_blueprint.lean`
    to prove `YMStrongCouplingGap` at `β₀ = 1/100`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  YM_SC1_SingleLinkTV
