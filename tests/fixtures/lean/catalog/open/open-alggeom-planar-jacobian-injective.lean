-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.PlanarJacobian.Defs.V1

/-- Bidirectional Open Problem (Planar Jacobian Conjecture — Global Injectivity Formulation):
    Every polynomial endomorphism `(P, Q) : ℂ² → ℂ²` with constant nonzero Jacobian determinant is
    globally injective. Combined with `BBR2`, this is equivalent to the full Planar Jacobian
    Conjecture (`bbr2_and_injective_imply_full`).
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  PlanarJacobianInjective
