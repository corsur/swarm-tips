-- @lean-policy: 4
import SwarmProofs.Chains.PlanarJacobian.Defs.V1

/-- Planar Jacobian Blueprint [Foundation 3]:
    Lefschetz Principle (`ℚ → ℂ`) for the Planar Jacobian Conjecture: the conjecture over
    `ℚ[X₀, X₁]` (`PlanarJacobianOverQ`) implies the full conjecture over `ℂ[X₀, X₁]`
    (`PlanarJacobianFull`).
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  LefschetzQToC
