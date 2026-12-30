-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.KRW.Defs.V1

/-- Surviving Post-Dec-2026 Weak Asymmetric KRW Conjecture [Parent]:
    After the Dec 24, 2026 disproof of strong near-additive KRW (`arXiv:2612.41222`), the weak
    multiplicative-attenuation form survives wide open: there exist universal `k ≥ 1` and `c : ℕ`
    such that for all non-constant Boolean functions `f` and `g`,
    `k · D(f) + D(g) ≤ k · D(f ◇ g) + c` (equivalently `D(f ◇ g) ≥ D(f) + D(g)/k - c/k`).
    Proved in `proofs/millennium-chains/krw_p_not_nc1_chain.lean` to imply `KRWSelfWeak`,
    `KRWExistInnerMux` (with Shannon), and `SIZE(n²) ⊄ NC¹` (`open-pnp-size-n2-not-nc1`).
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  KRWAsymWeak
