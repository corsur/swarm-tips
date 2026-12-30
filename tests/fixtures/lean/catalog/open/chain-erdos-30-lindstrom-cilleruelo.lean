-- @lean-policy: 4
-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Collatz.Defs.V1

/-- Lindström (1969) / Cilleruelo (2010) classical upper bound for Sidon sets:
    every Sidon set `A ⊆ {1, ..., N}` (`N ≥ 1`) satisfies `|A| ≤ √N + N^{1/4} + 1`. -/
def statementProp : Prop := LindstromSidonBound
