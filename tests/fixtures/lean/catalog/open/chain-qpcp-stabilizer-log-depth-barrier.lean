-- @lean-policy: 4
import SwarmProofs.Chains.QuantumCircuits.Defs.V1

/-- Track 1 Blueprint Rung [Stabilizer Log-Depth Synthesis Barrier]:
    Moore–Nilsson / Aaronson–Gottesman / Jiang–Sun–Teng–Wu depth-`O(log n)` synthesis theorem:
    every reduced state on `n` system qubits of any `(n + a)`-qubit stabilizer state can be
    reproduced by a valid ancilla-assisted 2-qubit quantum circuit of depth at most `C_stab · log n`.
    Together with `QPCPSuperLogDepthV2`, implies `NLStabV2` in
    `proofs/millennium-chains/quantum_pcp_upward_blueprint.lean`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  StabilizerLogDepthBarrier
