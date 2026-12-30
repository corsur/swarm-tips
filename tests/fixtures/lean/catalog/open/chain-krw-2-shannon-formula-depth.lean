-- @lean-policy: 4
import SwarmProofs.Chains.KRW.Defs.V1

/-- Track 2 Blueprint Foundation KRW-2 [Shannon (1949) Formula Depth Counting Bound]:
    For every `b ≥ 6`, there exists a non-constant `b`-bit Boolean function `f` whose minimum
    De Morgan formula depth satisfies `b ≤ 2 · dmDepthOf f` (i.e., `D(f) ≥ b / 2`).
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ShannonFormulaDepthLB
