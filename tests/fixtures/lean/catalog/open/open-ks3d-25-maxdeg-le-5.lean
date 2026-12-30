-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.KochenSpecker.Defs.V1

/-- Bidirectional Open Problem (3D Kochen–Specker Order `≤ 25` — Sparse Branch `Δ(G) ≤ 5`):
    No minimal 3D-embeddable Kochen–Specker graph of order `≤ 25` has maximum degree `≤ 5`.
    Together with `open-ks3d-25-maxdeg-ge-6`, this is kernel-verified equivalent (`↔`) to the live
    `bidir-phys-kochen-specker-3d-sub-le25` frontier (`ks3d_sparse_hub_iff 25`).
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  KS3D_MaxDegLe5 25
