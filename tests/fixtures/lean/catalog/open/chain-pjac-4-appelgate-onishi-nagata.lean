-- @lean-policy: 4
import SwarmProofs.Chains.PlanarJacobian.Defs.V1

/-- Planar Jacobian Blueprint [Foundation 4]:
    Appelgate–Onishi (1985) / Nagata (1988) Degree-GCD Criterion: every unit-Jacobian pair
    `(P, Q) ∈ ℂ[X₀, X₁]²` whose degree GCD is at most `8` or prime admits a polynomial inverse.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  AppelgateOnishiNagata
