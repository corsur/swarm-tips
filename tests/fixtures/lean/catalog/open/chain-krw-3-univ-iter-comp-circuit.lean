-- @lean-policy: 4
import SwarmProofs.Chains.KRW.Defs.V1

/-- Track 2 Blueprint Foundation KRW-3 [Explicit `B₂` Circuit Upper Bound for Universal Iterated Composition]:
    For all `b ≥ 2`, `r ≥ 1`, `univIteratedComp b r` on `2^b + b^r` input bits is computed by a
    straight-line `B₂` circuit of size at most `6 · b^(r - 1) · 2^b + 1` (via `b`-ary tree
    evaluation of `b`-bit truth-table multiplexers).
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  UnivIterCompCircuitUpper
