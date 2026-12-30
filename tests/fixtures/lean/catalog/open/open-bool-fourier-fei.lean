-- @lean-policy: 4
-- swarm:polarity=bidirectional
-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.BoolFourier.Defs.V2

/-- Fourier–Entropy–Influence (FEI) Conjecture (Friedgut–Kalai 1996):
    there exists a universal constant `C > 0` such that `H(f) ≤ C · I(f)` for every
    Boolean function `f : (Fin n → Bool) → Bool`. -/
def statementProp : Prop := BoolFourierFEI
