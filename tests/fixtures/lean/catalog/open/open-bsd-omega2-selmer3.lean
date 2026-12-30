-- @lean-policy: 4
import SwarmProofs.Chains.BSD.Defs.V2

/-- Open Upward Frontier (BSD `ω(n) = 2` Selmer-Rank-3 Semiprimes):
    Every semiprime `p * q` (`p < q` prime) with `p * q ≡ 5, 6, or 7 (mod 8)` and Monsky
    2-Selmer rank `3` is a congruent number. Combined with `Omega2SelmerRank1Criterion` and
    `SelmerRank1ImpliesCongruent`, this resolves the entire `ω(n) = 2` congruent-semiprime slice.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  OpenBSDOmega2Selmer3
