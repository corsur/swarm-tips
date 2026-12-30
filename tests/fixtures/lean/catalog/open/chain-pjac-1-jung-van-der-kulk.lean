-- @lean-policy: 4
import SwarmProofs.Chains.PlanarJacobian.Defs.V1

/-- Planar Jacobian Blueprint [Foundation 1]:
    Jung (1942) / van der Kulk (1953) Tameness Theorem: every polynomial automorphism of `ℂ²`
    (`HasPolyInverse2 P Q`) is tame (`IsTameAuto2 P Q`), i.e., a finite composition of invertible
    affine maps and elementary triangular shears.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  JungVanDerKulk
