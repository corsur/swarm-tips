-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.Condorcet.Defs.V1

/-- Bidirectional Open Problem (Odd-Electorate Condorcet Winning Set Size `≤ 4`):
    Every strict-preference election with an odd number of voters admits a strict Condorcet
    winning set of size `≤ 4`. Kernel-verified equivalent (`↔`) to `Condorcet4Weak`
    (`condorcet4_weak_iff_odd`).
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  Condorcet4Odd
