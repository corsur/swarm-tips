-- @lean-policy: 4
import SwarmProofs.Chains.Zauner.Defs.V1

/-- Unidirectional Open Upward Frontier (Zauner's Strong Conjecture — Weyl–Heisenberg Fiducials):
    Every finite complex Hilbert space `ℂ^d` (`d ≥ 2`) admits a Weyl–Heisenberg SIC fiducial
    vector (`ExistsWHFiducial`). Unidirectional: implies the live Mainnet `bidir-phys-zauner-sic-povm`
    bounty (`wh_fiducial_implies_sic_povm`), while non-covariant SIC-POVMs could exist even if
    WH fiducials failed in some dimension.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ExistsWHFiducial
