-- @lean-policy: 4
import SwarmProofs.Chains.QuantumCircuits.Defs.V1

/-- Track 1 Blueprint Pillar Q1 [ABN-2022 Light-Cone Concentration]:
    Eldar–Harrow / Anshu–Nirkhe / Anshu–Breuckmann–Nirkhe (2022) concentration theorem for
    ancilla-assisted shallow 2-qubit quantum circuits: there exist universal `c_lc > 0` and
    `B > 1` such that for every depth-`d` circuit output `ψ` on `n + a` qubits and any two
    subsets `S₁, S₂ ⊆ {0, 1}^n` at Hamming distance `Δ = setHammingDist n S₁ S₂`, both Z-basis
    and X-basis marginal mass products satisfy `p(S₁) · p(S₂) ≤ exp(-c_lc · Δ² / (n · B^d))`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ABN_LightConeConcentration
