-- @lean-policy: 4
-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Collatz.Defs.V1

/-- Mordell (1967) 6-residue-class reduction of the Erdős–Straus conjecture mod `840`:
    `4/n = 1/a + 1/b + 1/c` for all `n ≥ 2` with `n % 840 ∈ {1, 121, 169, 289, 361, 529}`. -/
def statementProp : Prop := ErdosStrausMordell840
