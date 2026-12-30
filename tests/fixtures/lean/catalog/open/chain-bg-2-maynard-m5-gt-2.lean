-- @lean-policy: 4
import SwarmProofs.Chains.BoundedGaps.Defs.V1

/-- Track 4 Blueprint Foundation BG-2 [Maynard (2015) `M_5 > 2` Variational Bound]:
    On the standard 5-dimensional simplex `polymathSimplex 5 0`, there exists a multivariate
    polynomial `P : MvPolynomial (Fin 5) ℝ` with `maynardI 4 0 P > 0` and
    `2 · maynardI 4 0 P < ∑_{m=0}^4 maynardJ 4 0 P m`. Combined with Elliott–Halberstam (`ϑ = 1`)
    and `MaynardTaoSieveEngine`, yields `PrimeGapLe 12`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  MaynardVariationalBound 4 0 2
