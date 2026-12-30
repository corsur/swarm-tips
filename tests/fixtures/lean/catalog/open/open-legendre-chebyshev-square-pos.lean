-- @lean-policy: 4
-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Collatz.Defs.V1

/-- Chebyshev-function reformulation of Legendre's Conjecture:
    `θ((n+1)² - 1) - θ(n²) > 0` for every positive integer `n ≥ 1`. -/
def statementProp : Prop := ChebyshevSquareIntervalPos
