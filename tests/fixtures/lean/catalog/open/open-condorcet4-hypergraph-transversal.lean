-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.Condorcet.Defs.V1

/-- Bidirectional Open Problem (Condorcet Dimension `≤ 4` — Majority-Hypergraph Transversal):
    Every finite strict-preference election admits a size-`≤ 4` transversal hitting every majority
    upper-set hyperedge `majUpperSet rank V c`. Kernel-verified equivalent (`↔`) to the live
    Mainnet `bidir-phil-condorcet-winning-set-4` bounty (`condorcet4_hypergraph_iff_parent`).
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  Condorcet4HypergraphTransversal
