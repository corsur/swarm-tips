-- @lean-policy: 4
import SwarmProofs.Chains.BoundedGaps.Defs.V1

/-- Track 4 Unconditional Calibration Target C4 [Polymath8b (2014) Bounded Prime Gaps `H₁ ≤ 246`]:
    For every `N : ℕ`, there exist primes `N ≤ p < q` with `q - p ≤ 246`. Proved from
    C1 + C2a + C3a + BG-3 in `proofs/millennium-chains/bounded_gaps_upward_chain.lean`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  PrimeGapLe 246
