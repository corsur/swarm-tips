-- @lean-policy: 4
import SwarmProofs.Chains.KRW.Defs.V1

/-- Track 2 / Track D Foundation D3 [Demenkov–Kulikov (2011) `3n` Affine Disperser Lower Bound]:
    Every straight-line `B₂` Boolean circuit computing an `(n, d)`-affine disperser over `𝔽₂^n`
    requires size `s ≥ 3n - 3d - 6` (written in `ℕ` as `3 * n ≤ s + 3 * d + 6`).
    Note: As of Oct 2026, Mishra–Santhanam advanced the best explicit `B₂` lower bound to
    `4n - O(log n)` for affine extractors/dispersers; Demenkov–Kulikov's `3n - 3d - O(1)` gate
    elimination remains the clean foundational rung above `chain-pnp-circuit-1` and `2`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  AffineDisperserB2LowerBound
