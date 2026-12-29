-- @lean-policy: 4
import SwarmProofs.Chains.KochenSpecker.Defs.V1

/-- 3D Kochen–Specker Blueprint [Foundation 1]:
    Arends–Ouaknine–Wampler (2011) 18-Vertex Lower Bound: no minimal 3D-embeddable
    Kochen–Specker graph exists on `≤ 17` vertices (kernel-verified equivalent to `NoKSSet3DLe 17`).
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  KS3D_GraphBound_18
