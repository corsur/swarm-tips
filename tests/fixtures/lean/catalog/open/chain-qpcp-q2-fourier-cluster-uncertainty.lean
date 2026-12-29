-- @lean-policy: 4
import SwarmProofs.Chains.QuantumCircuits.Defs.V1

/-- Track 1 Blueprint Pillar Q2 [ABN-2022 Quantum Fourier–Cluster Uncertainty Principle]:
    Donoho–Stark / ABN-2022 uncertainty bound for arbitrary ancilla-assisted unit-norm quantum
    states `ψ ∈ ℂ^{2^(n+a)}`: for any bitstring subsets `A, B ⊆ {0, 1}^n`,
    `p_Z(A) + p_X(B) ≤ 1 + √(|A| · |B| / 2^n)`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ABN_FourierClusterUncertainty
