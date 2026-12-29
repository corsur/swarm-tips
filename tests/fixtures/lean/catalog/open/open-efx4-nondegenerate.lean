-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.EFX.Defs.V1

/-- Bidirectional Open Problem (EFX-4 — Non-Degenerate Valuation Reduction):
    Every non-degenerate (strictly positive, subset-sum-injective) 4-agent additive instance
    admits a complete EFX allocation. Kernel-verified equivalent (`↔`) to the live Mainnet
    `bidir-phil-efx-four-agents` bounty via pure-`ℕ` binary perturbation
    (`efx4_nondegenerate_iff_parent`).
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  EFX4NonDegenerate
