-- @lean-policy: 4
import SwarmProofs.Chains.BoundedGaps.Defs.V1

/-- Track 4 Unconditional Calibration Rung C2a [Engelsma / Polymath8b Admissible 50-Tuple of Diameter ≤ 246]:
    Existence of an admissible 50-tuple `h : Fin 50 → ℕ` with `tupleDiam h ≤ 246`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  Admissible50Diam246
