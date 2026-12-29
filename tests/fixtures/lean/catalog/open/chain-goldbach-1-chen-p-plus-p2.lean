-- @lean-policy: 4
-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Collatz.Defs.V1

/-- Chen Jingrun (1973) `p + P₂` Theorem: every sufficiently large even integer is the sum
    of a prime `p` and an integer `m` that is either prime or a product of two primes. -/
def statementProp : Prop := ChenGoldbachPPlusP2
