-- @lean-policy: 4
-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Collatz.Defs.V1

/-- Prime-gap exponent `0.51` conjecture (strictly below Baker–Harman–Pintz `0.525` and
    implied by Legendre's Conjecture): for all sufficiently large `x`, there is a prime
    in `(x, x + x^{51/100}]`. -/
def statementProp : Prop := PrimeGapPow51
