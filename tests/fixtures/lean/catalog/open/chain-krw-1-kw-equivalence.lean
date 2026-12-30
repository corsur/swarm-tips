-- @lean-policy: 4
import SwarmProofs.Chains.KRW.Defs.V1

/-- Track 2 Blueprint Foundation KRW-1 [Karchmer–Wigderson (1990) Equivalence]:
    For every non-constant Boolean function `f : (Fin n → Bool) → Bool` and depth `d : ℕ`,
    `f` is computed by a De Morgan formula of depth `≤ d` if and only if the Karchmer–Wigderson
    communication game `KW(f)` admits a deterministic protocol of depth `≤ d`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  KWEquivalence
