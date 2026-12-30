-- @lean-policy: 4
-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Collatz.Defs.V1

/-- Syracuse parity-vector cycle Diophantine equation: for every nonempty list `a` of
    positive 2-adic exponents, the only positive integer solution `x` to
    `2^(a.sum) * x = 3^(a.length) * x + syrNum a` is `x = 1`. -/
def statementProp : Prop := SyracuseParityNoSol
