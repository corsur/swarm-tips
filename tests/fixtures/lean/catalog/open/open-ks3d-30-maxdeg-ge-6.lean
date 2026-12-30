-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.KochenSpecker.Defs.V1

/-- Bidirectional Open Problem (3D Kochen–Specker Order `≤ 30` — Hub Branch `Δ(G) ≥ 6`):
    No minimal 3D-embeddable Kochen–Specker graph of order `≤ 30` has a vertex of degree `≥ 6`.
    Together with `open-ks3d-30-maxdeg-le-5`, this is kernel-verified equivalent (`↔`) to the live
    Mainnet `bidir-phys-kochen-specker-3d-lt31` bounty (`ks3d_sparse_hub_iff 30`).
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  KS3D_MaxDegGe6 30
