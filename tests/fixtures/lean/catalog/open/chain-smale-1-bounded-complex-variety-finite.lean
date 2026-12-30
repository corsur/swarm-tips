-- @lean-policy: 4
import SwarmProofs.Chains.Smale.Defs.V1

/-- Smale's 6th Problem Blueprint [Foundation 1]:
    Complex Affine Variety Finiteness: every bounded complex affine algebraic variety in `ℂ^d`
    is finite. Combined with `NoComplexSingularSeqAK6`, this implies Smale's 6th Problem for
    `N = 6` bodies with all positive masses (`ak_complex_no_singular_implies_smale6`).
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  BoundedComplexAffineVarietyIsFinite
