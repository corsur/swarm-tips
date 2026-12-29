-- @lean-policy: 4
-- swarm:polarity=bidirectional
-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.BoolFourier.Defs.V2

/-- Mansour's Conjecture (1994, width-`w` DNF Fourier concentration):
    there exists a universal constant `C > 0` such that for every width-`w` DNF `f` and
    `ε > 0`, a Fourier family `ℱ` of size `≤ exp(C · w / ε)` captures weight `≥ 1 - ε`. -/
def statementProp : Prop := BoolFourierMansour
