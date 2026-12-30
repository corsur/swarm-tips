-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.Condorcet.Defs.V1

/-- Bidirectional Open Problem (Condorcet Dimension `≤ 4` — Probabilistic First-Moment Certificate):
    Every finite strict-preference election admits a probability distribution `μ` over nonempty
    committees of size `≤ 4` whose expected number of blocking outside candidates is `< 1`.
    Kernel-verified equivalent (`↔`) to the live Mainnet `bidir-phil-condorcet-winning-set-4`
    bounty (`condorcet4_prob_cert_iff_parent`).
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  Condorcet4ProbabilisticCert
