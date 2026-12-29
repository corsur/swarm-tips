-- @lean-policy: 4
import SwarmProofs.Chains.BSD.Defs.V2

/-- Open Upward Frontier (BSD `ω(n) = 3` Selmer-Rank-`≥ 3` Three-Prime Slice):
    Every product of three distinct primes `p < q < r` with `p * q * r ≡ 5, 6, or 7 (mod 8)` and
    Monsky 2-Selmer rank `≥ 3` is a congruent number. Combined with `MonskyParityTheorem` and
    `SelmerRank1ImpliesCongruent`, this implies `open-bsd-congruent-three-primes-567`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  OpenBSDOmega3SelmerGe3
