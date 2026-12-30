-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.Condorcet.Defs.V1

/-- Bidirectional Open Problem (Weak Condorcet Winning Set Size `≤ 4`):
    Every finite strict-preference election admits a nonempty committee `S` of size `≤ 4` with
    opposition `≤ n / 2` against every outside candidate. Kernel-verified equivalent (`↔`) to
    `Condorcet4Odd` (`condorcet4_weak_iff_odd`) and implied by `Condorcet4Parent`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  Condorcet4Weak
