-- @lean-policy: 4
import SwarmProofs.Chains.EFX.Defs.V1

/-- EFX-4 Blueprint [Foundation 1]:
    Lipton–Markakis–Mossel–Saberi (2004) Envy-Cycle Elimination Lemma for partial EFX allocations
    of 4 additive agents: every partial EFX allocation can be rotated into an envy-cycle-free
    partial EFX allocation preserving the exact set of unallocated goods.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  EnvyCycleElimination
