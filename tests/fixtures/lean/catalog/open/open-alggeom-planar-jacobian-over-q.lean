-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.PlanarJacobian.Defs.V1

/-- Bidirectional Open Problem (Planar Jacobian Conjecture over `ℚ`):
    Every polynomial pair `(P, Q) ∈ ℚ[X₀, X₁]²` with constant nonzero Jacobian determinant admits
    a two-sided polynomial inverse over `ℚ[X₀, X₁]`. Kernel-verified equivalent to the complex
    Planar Jacobian Conjecture via `full_implies_over_q` and `LefschetzQToC`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  PlanarJacobianOverQ
