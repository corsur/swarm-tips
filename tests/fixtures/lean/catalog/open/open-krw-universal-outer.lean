-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.KRW.Defs.V1

/-- Surviving Weak Universal-Outer KRW Conjecture (Gavinsky–Meir–Weinstein–Wigderson Program):
    There exist universal `k ≥ 1` and `c : ℕ` such that for every `n ≥ 1` and non-constant inner
    function `g : (Fin m → Bool) → Bool`, the Karchmer–Wigderson depth of the universal-outer
    composition relation `U_n ◇ g` satisfies `k · n + D(g) ≤ k · KW(U_n ◇ g) + c`.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  KRWUniversalOuter
