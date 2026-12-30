-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.KRW.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-krw-3-univ-iter-comp-circuit.lean`:
    evaluates `univIteratedComp 2 1` on concrete inputs (all-ones truth table vs all-zeros truth
    table), confirming non-constancy and exact truth-table indexing. -/
theorem nonvacuous_krw_3_univ_iter_comp_circuit :
    univIteratedComp 2 1 (fun _ => true) = true ∧
    univIteratedComp 2 1 (fun _ => false) = false ∧
    bitsToNat (b := 2) ![true, true] = 3 := by
  decide
