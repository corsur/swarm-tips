-- @lean-policy: 4
-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Collatz.Defs.V1

/-- Logarithmic-density-1 Collatz sub-conjecture: the set of positive integers whose Collatz
    orbit reaches `1` has logarithmic density `1`. -/
def statementProp : Prop := CollatzLogDensityOne
