-- @lean-policy: 4
-- swarm:polarity=bidirectional
import SwarmProofs.Chains.QuantumCircuits.Defs.V1

/-- Quantum PCP Beyond-NLTS Depth Hierarchy v2 [Child L1 — Super-Logarithmic `Ω((log n)²)` Depth]:
    Hardened v2 specification replacing retired v1 `open-qpcp-superlog-depth-nlts.lean`:
    sits strictly between `open-qpcp-sqrt-depth-nlts-v2.lean` (`Ω(√n)`) and
    `chain-quantum-info-4-nlts-v2.lean` (`Ω(log n)` NLTS), using true qubit-participation degree
    (`IsBoundedDegreeLocal`) and arbitrary ancilla registers (`ancillaQuadForm`). Breaks past
    the Anshu–Breuckmann–Nirkhe (2022) `B^d` light-cone barrier to super-logarithmic depth
    `c · (log n)²`.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  QPCPSuperLogDepthV2
