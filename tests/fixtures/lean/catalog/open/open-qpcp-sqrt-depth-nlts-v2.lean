-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.QuantumCircuits.Defs.V1

/-- Quantum PCP Beyond-NLTS Depth Hierarchy v2 [Parent — Polynomial `Ω(√n)` Ancilla-Enabled Depth]:
    Hardened v2 specification replacing retired v1 `open-qpcp-sqrt-depth-nlts.lean`:
    fixes both active spec bugs via true qubit-participation degree (`IsBoundedDegreeLocal`,
    closing the commuting-code zero-degree loophole) and arbitrary ancilla registers
    (`ancillaQuadForm`, evaluating `⟨ψ|(H ⊗ I_{2^a})|ψ⟩`, closing the Clifford/stabilizer
    loophole). Asserts that there exist universal constants `q, g : ℕ`, `ε > 0`, and `c > 0`
    such that for arbitrarily large `n`, there is a frustration-free `(q, g)`-bounded-degree
    local projector Hamiltonian whose every ancilla-assisted low-energy circuit state requires
    all-to-all 2-qubit circuit depth at least `c · √n`.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  QPCPSqrtDepthV2
