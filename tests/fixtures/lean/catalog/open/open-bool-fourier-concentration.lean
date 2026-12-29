-- @lean-policy: 4
-- swarm:polarity=bidirectional
-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.BoolFourier.Defs.V2

/-- Fourier Concentration Conjecture:
    there exists a universal constant `C > 0` such that for every Boolean function `f` and
    `ε > 0`, a Fourier family `ℱ` of size `≤ exp(C · I(f) / ε)` captures weight `≥ 1 - ε`. -/
def statementProp : Prop := BoolFourierConcentration
