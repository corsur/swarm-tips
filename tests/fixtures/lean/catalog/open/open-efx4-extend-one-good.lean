-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.EFX.Defs.V1

/-- Bidirectional Open Problem (EFX-4 — Single-Good Partial EFX Extension Frontier):
    Every envy-cycle-free incomplete partial EFX allocation on a non-degenerate 4-agent additive
    instance can be replaced by a partial EFX allocation allocating strictly more goods.
    Kernel-verified equivalent (`↔`) to `EFX4NonDegenerate` and `EFX4Parent`
    (`efx4_extend_one_good_iff_nondegenerate`).
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  EFX4ExtendOneGood
