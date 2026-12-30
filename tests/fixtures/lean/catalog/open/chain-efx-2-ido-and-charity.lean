-- @lean-policy: 4
import SwarmProofs.Chains.EFX.Defs.V1

/-- EFX-4 Blueprint [Foundation 2]:
    Plaut–Roughgarden (2018) Identical-Order (IDO) EFX existence and Berger–Cohen–Feldman–Fiat
    (2022) EFX-with-at-most-one-charity-good theorem for 4 strictly positive additive agents.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  EFXIdoAndCharity
