-- @lean-policy: 4
import SwarmProofs.Chains.BSD.Defs.V2

/-- BSD Monsky Blueprint [Foundation 3b]:
    Monsky (1990) `2p` Theorem: every integer `2 * q` with prime `q ≡ 3` or `7 (mod 8)` is a
    congruent number (`isCongruentNumber (2 * q)`).
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  Monsky2PTheorem
