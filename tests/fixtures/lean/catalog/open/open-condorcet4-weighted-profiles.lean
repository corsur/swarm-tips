-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.Condorcet.Defs.V1

/-- Bidirectional Open Problem (Condorcet Dimension `≤ 4` — Weighted Profiles Equivalence):
    Every finite integer-weighted strict-preference election of positive total weight admits a
    Condorcet winning set of size `≤ 4`. Kernel-verified equivalent (`↔`) to the live Mainnet
    `bidir-phil-condorcet-winning-set-4` bounty (`condorcet4_weighted_iff_parent`).
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  Condorcet4Weighted
