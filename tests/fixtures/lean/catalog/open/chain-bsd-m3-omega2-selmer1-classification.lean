-- @lean-policy: 4
import SwarmProofs.Chains.BSD.Defs.V2

/-- BSD Monsky Blueprint [Foundation M3]:
    Exact `ω(n) = 2` Monsky 2-Selmer rank classification for semiprimes `p < q` with
    `p * q ≡ 5, 6, or 7 (mod 8)`: either `monskySelmerRank (p * q) = 1`, or
    `monskySelmerRank (p * q) = 3` in the exact Legendre-symbol `+1` family.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  Omega2SelmerRank1Criterion
