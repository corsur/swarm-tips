-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.YangMills.Defs.V1

/-!
# Master Reduction Verification: 4D SU(2) Wilson Lattice Yang–Mills Mass Gap Hierarchy

Zero-`sorry` Lean 4 kernel verification linking the 3-level 4D `SU(2)` Wilson lattice Yang–Mills
uniform mass gap hierarchy using the single canonical Haar measure in
`SwarmProofs.Chains.YangMills.Defs.V1`:
1. `YMUniformGap` (`open-ym-su2-uniform-mass-gap.lean`),
2. `YMWeakCouplingGap` (`open-ym-sub-su2-weak-coupling-gap.lean`),
3. `YMBeta10Gap` (`open-ym-sub-su2-beta10-uniform-gap.lean`).
-/

/-- Master Reduction Theorem for the 4D `SU(2)` Yang–Mills lattice mass gap hierarchy. -/
def statementProp : Prop :=
  (YMUniformGap → YMWeakCouplingGap) ∧
  (YMWeakCouplingGap → YMBeta10Gap) ∧
  (¬ YMBeta10Gap → ¬ YMWeakCouplingGap) ∧
  (¬ YMWeakCouplingGap → ¬ YMUniformGap)

lemma ym_uniform_implies_weak_coupling_aux : YMUniformGap → YMWeakCouplingGap := by
  intro hFull β hβ
  exact hFull β (by linarith)

lemma ym_weak_coupling_implies_beta10_aux : YMWeakCouplingGap → YMBeta10Gap := by
  intro hWeak
  exact hWeak 10 (by norm_num)

theorem proof : statementProp :=
  ⟨ym_uniform_implies_weak_coupling_aux,
   ym_weak_coupling_implies_beta10_aux,
   fun hnot hWeak => hnot (ym_weak_coupling_implies_beta10_aux hWeak),
   fun hnot hFull => hnot (ym_uniform_implies_weak_coupling_aux hFull)⟩

theorem ym_uniform_implies_weak_coupling : YMUniformGap → YMWeakCouplingGap := proof.1

theorem ym_weak_coupling_implies_beta10 : YMWeakCouplingGap → YMBeta10Gap := proof.2.1

theorem ym_not_beta10_implies_not_weak_coupling : ¬ YMBeta10Gap → ¬ YMWeakCouplingGap :=
  proof.2.2.1

theorem ym_not_weak_coupling_implies_not_uniform : ¬ YMWeakCouplingGap → ¬ YMUniformGap :=
  proof.2.2.2
