-- @lean-policy: 4
import SwarmProofs.Chains.QuantumCircuits.Defs.V1

/-- Track 1 Blueprint Rung [NLStab v2 — No Low-Energy Stabilizer States]:
    Hardened v2 formulation with true qubit participation degree (`IsBoundedDegreeLocal`) and
    arbitrary ancilla registers (`ancillaQuadForm`): there exist universal `q, g : ℕ` and `ε > 0`
    such that for arbitrarily large `n`, there exists a frustration-free `(q, g)`-bounded-degree
    local projector Hamiltonian whose every ancilla-assisted stabilizer state has energy strictly
    exceeding `ε · m`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  NLStabV2
