-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.KRW.Defs.V1

/-- Surviving Weak Existential-Inner Multiplexer KRW Stepping Stone:
    There exist universal `k ≥ 1`, `c`, `M₀ : ℕ` such that for every `m ≥ M₀`, there exists a
    non-constant `m`-bit inner function `g` satisfying `k · D(f) + m ≤ k · D(f ◇ g) + c` for EVERY
    non-constant outer function `f`. Implied by `KRWAsymWeak` + `ShannonFormulaDepthLB` in
    `proofs/millennium-chains/krw_p_not_nc1_chain.lean`.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  KRWExistInnerMux
