-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.KRW.Defs.V1

/-- Millennium Complexity Frontier [`SIZE(n²) ⊄ NC¹`, Exact Zero-Log Formulation]:
    For every constant `C : ℕ`, there exists an input length `N ≥ 2` and a Boolean function
    `F : (Fin N → Bool) → Bool` computed by a `B₂` circuit of size `s ≤ N²` whose De Morgan
    formula depth strictly exceeds `C · L` for every `L` with `2^L ≤ N` (i.e., `D(F) > C ⌊log₂ N⌋`).
    Proved in `proofs/millennium-chains/krw_p_not_nc1_chain.lean` to follow from
    `ShannonFormulaDepthLB` and `KRWSelfWeak` (and hence `KRWAsymWeak`).
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  SizeN2NotInNC1
