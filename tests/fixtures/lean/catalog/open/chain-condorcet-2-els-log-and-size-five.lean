-- @lean-policy: 4
import SwarmProofs.Chains.Condorcet.Defs.V1

/-- Condorcet-4 Blueprint [Foundation 2]:
    Elkind–Lang–Saffidine (2011) `⌊log₂ m⌋ + 1` Condorcet winning set bound and
    Song–Nguyen–Lin (2025/2026) universal size-`≤ 5` Condorcet winning set theorem.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  CondorcetELSLogAndSize5
