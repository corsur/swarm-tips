-- @lean-policy: 4
import SwarmProofs.Chains.BoundedGaps.Defs.V1

/-- Track 4 Blueprint Foundation BG-3 [Maynard–Tao (2015) / Polymath8b (2014) Sieve Engine]:
    Any admissible `(k + 1)`-tuple (`k ≥ 1`), level of distribution `ϑ ∈ (0, 1]`, and variational
    cutoff on `polymathSimplex (k + 1) ε` with `ϑ (1 + ε) ≤ 1` and `2 ≤ ϑ · M` (giving strict
    ratio `ϑ · (∑ J / I) > 2`) produces infinitely many prime pairs with gap `≤ tupleDiam h`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  MaynardTaoSieveEngine
