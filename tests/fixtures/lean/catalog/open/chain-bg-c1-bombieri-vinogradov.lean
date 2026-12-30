-- @lean-policy: 4
import SwarmProofs.Chains.BoundedGaps.Defs.V1

/-- Track 4 Unconditional Calibration Rung C1 [Bombieri–Vinogradov Theorem (`ϑ = 1/2`)]:
    Primes in arithmetic progressions unconditionally have level of distribution `ϑ = 1 / 2`.
    Implied by Elliott–Halberstam (`HasLevelOfDistribution 1`) and combined with C2a + C3a + BG-3
    to prove `PrimeGapLe 246` in `proofs/millennium-chains/bounded_gaps_upward_chain.lean`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  HasLevelOfDistribution (1 / 2)
