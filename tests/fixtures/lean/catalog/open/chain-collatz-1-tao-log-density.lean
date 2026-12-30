-- @lean-policy: 4
-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Collatz.Defs.V1

/-- Terence Tao (2019/2022) Theorem 1.1: for every diverging threshold function `f : ℕ → ℝ`,
    the set of positive integers whose Collatz orbit attains a value `≤ f(n)` has
    logarithmic density `1`. -/
def statementProp : Prop := TaoLogDensityAlmostBounded
