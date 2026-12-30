-- @lean-policy: 4
import SwarmProofs.Chains.Zauner.Defs.V1

/-- Unidirectional Open Upward Frontier (Appleby–Flammia–Kopp 2025 Overlap-Phase Conjecture):
    Every dimension `d ≥ 2` admits an AFK overlap-phase matrix (`ExistsAFKOverlapPhases`,
    `arXiv:2501.03970`). Unidirectional: implies `ExistsWHFiducial` via the Hermitian spectral
    theorem and hence the live Mainnet `bidir-phys-zauner-sic-povm` bounty.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ExistsAFKOverlapPhases
