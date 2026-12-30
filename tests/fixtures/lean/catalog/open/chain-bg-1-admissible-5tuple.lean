-- @lean-policy: 4
import SwarmProofs.Chains.BoundedGaps.Defs.V1

/-- Track 4 Blueprint Foundation BG-1 [Admissible 5-Tuple `(0, 2, 6, 8, 12)` of Diameter 12]:
    Day-1 calibration witness for Maynard–Tao under Elliott–Halberstam: proves that the 5-tuple
    `![0, 2, 6, 8, 12]` is admissible (misses a residue class modulo every prime `p`) and has
    exact diameter `12`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  IsAdmissibleTuple (![0, 2, 6, 8, 12] : Fin 5 → ℕ) ∧
  tupleDiam (![0, 2, 6, 8, 12] : Fin 5 → ℕ) = 12
