-- @lean-policy: 4
import SwarmProofs.Chains.QuantumCircuits.Defs.V1

/-- Track 1 Blueprint Pillar Q3 [ABN-2022 Clustered Good CSS Codes]:
    Existence of a family of frustration-free `(q, g)`-bounded-degree CSS codes (Panteleev–Kalachev
    / Leverrier–Zémor quantum Tanner codes) whose low-Z-syndrome and low-X-syndrome sets each
    admit pairwise-disjoint cluster coverings with linear Hamming separation `≥ δ · n` and
    sub-exponential cluster size product `|A| · |B| ≤ 2^n · exp(-η · n)`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ABN_ExistsClusteredGoodCSS
