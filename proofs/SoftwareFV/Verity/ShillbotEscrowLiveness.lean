/-
  ShillbotEscrowLiveness.lean — Multi-Transaction Protocol Liveness (Anti-Fund-Lock)
  and ABI-Entry `calldataload` Dirty-Bits Guards for `ShillbotEscrow.sol` directly on
  the pinned Verity-extracted `shillbotEscrowModel`.

  Policy v8 compliant: zero `sorry`, zero `admit`, zero custom axioms,
  zero `unsafe`/`opaque`/`native_decide`/`bv_decide`/`partial`/`implemented_by`;
  imports restricted to Policy v8 allowlist + local `ShillbotEscrow` &
  `ShillbotEscrowSoundness`.
-/

import ShillbotEscrow
import ShillbotEscrowSoundness
import Verity.Core.Model.DenoteByteExternalCalls
import Compiler.CompilationModel
import Compiler.SolidityImport.EntryPointInvariants
import Compiler.SolidityImport.Transactions
import Mathlib.Algebra.BigOperators.Group.Finset.Basic
import Mathlib.Data.Fintype.BigOperators

namespace ShillbotEscrowLiveness

open Compiler.CompilationModel
open Compiler.CompilationModel.Denote
open Compiler.CompilationModel.SolidityImport
open Compiler.CompilationModel.SolidityImport.Transactions
open Verity.Core
open ShillbotEscrowSoundness

/-! =========================================================================
    SECTION 1: Extended Semantic Accessors, Forward-Stepping Combinators,
               and Solvency-to-Liveness Bridges
    ========================================================================= -/

/-- 32-bit mask (`2^32 - 1`). -/
def u32Mask : Nat := 4294967295

/-- 16-bit mask (`2^16 - 1`). -/
def u16Mask : Nat := 65535

/-- Additional `_tasks` packed-member accessors needed for full liveness proofs. -/
def taskSubmittedAt (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (taskSlot oracle id 7)).val { offset := 64, width := 64 }

def taskVerificationTimeoutSecs (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (taskSlot oracle id 8)).val { offset := 128, width := 32 }

def taskBondSlashTreasuryBps (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (taskSlot oracle id 11)).val { offset := 208, width := 16 }

/-- Auxiliary mapping slot helpers for `workerActiveClaims` (slot 12) and `taskClaimedAt` (slot 13). -/
def workerActiveClaimsSlot (oracle : DenoteOracle) (addr : Nat) : Nat :=
  wordNormalize (oracle.mappingSlot 12 addr)

def taskClaimedAtSlot (oracle : DenoteOracle) (id : Nat) : Nat :=
  wordNormalize (oracle.mappingSlot 13 id)

def reopenCooldownSlot (oracle : DenoteOracle) (id addr : Nat) : Nat :=
  wordNormalize (oracle.mappingSlot (oracle.mappingSlot 14 id) addr)

def workerActiveClaimsVal (oracle : DenoteOracle) (world : Verity.ContractState) (addr : Nat) : Nat :=
  readPacked (world.storage (workerActiveClaimsSlot oracle addr)).val { offset := 0, width := 8 }

def taskClaimedAtVal (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (taskClaimedAtSlot oracle id)).val { offset := 0, width := 64 }

theorem taskDeadline_lt (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) :
    taskDeadline oracle world id < 2 ^ 64 := readPacked_lt _ _

theorem taskSubmittedAt_lt (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) :
    taskSubmittedAt oracle world id < 2 ^ 64 := readPacked_lt _ _

theorem taskVerificationTimeoutSecs_lt (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) :
    taskVerificationTimeoutSecs oracle world id < 2 ^ 32 := readPacked_lt _ _

theorem taskChallengeDeadline_lt (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) :
    taskChallengeDeadline oracle world id < 2 ^ 64 := readPacked_lt _ _

theorem taskResolutionDeadline_lt (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) :
    taskResolutionDeadline oracle world id < 2 ^ 64 := readPacked_lt _ _

theorem taskPayment_lt (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) :
    taskPayment oracle world id < 2 ^ 128 := readPacked_lt _ _

theorem taskFee_lt (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) :
    taskFee oracle world id < 2 ^ 128 := readPacked_lt _ _

theorem taskWorker_lt (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) :
    taskWorker oracle world id < 2 ^ 160 := readPacked_lt _ _

theorem treasuryAddr_lt (world : Verity.ContractState) :
    treasuryAddr world < 2 ^ 160 := readPacked_lt _ _

theorem taskChallenger_lt (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) :
    taskChallenger oracle world id < 2 ^ 160 := readPacked_lt _ _

theorem taskBondSlashTreasuryBps_lt (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) :
    taskBondSlashTreasuryBps oracle world id < 2 ^ 16 := readPacked_lt _ _

theorem workerActiveClaimsVal_lt (oracle : DenoteOracle) (world : Verity.ContractState) (addr : Nat) :
    workerActiveClaimsVal oracle world addr < 2 ^ 8 := readPacked_lt _ _

theorem taskClaimedAtVal_lt (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) :
    taskClaimedAtVal oracle world id < 2 ^ 64 := readPacked_lt _ _

theorem bitAnd_u32Mask_eq {x : Nat} (hx : x < 2 ^ 32) :
    (Uint256.and (Uint256.ofNat x) (Uint256.ofNat u32Mask)).val = x :=
  bitAnd_mask_eq (w := 32) (by decide) hx

theorem bitAnd_u16Mask_eq {x : Nat} (hx : x < 2 ^ 16) :
    (Uint256.and (Uint256.ofNat x) (Uint256.ofNat u16Mask)).val = x :=
  bitAnd_mask_eq (w := 16) (by decide) hx

/-! ### Pre-computed `findStructMember` and `evalExpr` helpers -/

private theorem findTaskMember_deadline :
    findStructMember taskMembers "deadline" =
      some { name := "deadline", ty := .uint256, wordOffset := 7, packed := some { offset := 0, width := 64 } } := rfl

private theorem findTaskMember_submittedAt :
    findStructMember taskMembers "submittedAt" =
      some { name := "submittedAt", ty := .uint256, wordOffset := 7, packed := some { offset := 64, width := 64 } } := rfl

private theorem findTaskMember_verificationTimeoutSecs :
    findStructMember taskMembers "verificationTimeoutSecs" =
      some { name := "verificationTimeoutSecs", ty := .uint256, wordOffset := 8, packed := some { offset := 128, width := 32 } } := rfl

private theorem findTaskMember_bondSlashTreasuryBps :
    findStructMember taskMembers "bondSlashTreasuryBps" =
      some { name := "bondSlashTreasuryBps", ty := .uint16, wordOffset := 11, packed := some { offset := 208, width := 16 } } := rfl

private theorem wordNormalize_idem' (n : Nat) : wordNormalize (wordNormalize n) = wordNormalize n := by
  simp only [wordNormalize, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_mod]

theorem evalExpr_structMember_tasks_deadline (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "_tasks" keyExpr "deadline") =
      some (taskDeadline oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_tasks,
    findStructMembers_tasks, findTaskMember_deadline, readFieldWord, Bool.false_eq_true, ↓reduceIte,
    wordNormalize_idem', Verity.ContractState.readSlot, taskDeadline, taskSlot, readPacked]

theorem evalExpr_structMember_tasks_submittedAt (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "_tasks" keyExpr "submittedAt") =
      some (taskSubmittedAt oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_tasks,
    findStructMembers_tasks, findTaskMember_submittedAt, readFieldWord, Bool.false_eq_true, ↓reduceIte,
    wordNormalize_idem', Verity.ContractState.readSlot, taskSubmittedAt, taskSlot, readPacked]

theorem evalExpr_structMember_tasks_verificationTimeoutSecs (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "_tasks" keyExpr "verificationTimeoutSecs") =
      some (taskVerificationTimeoutSecs oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_tasks,
    findStructMembers_tasks, findTaskMember_verificationTimeoutSecs, readFieldWord, Bool.false_eq_true, ↓reduceIte,
    wordNormalize_idem', Verity.ContractState.readSlot, taskVerificationTimeoutSecs, taskSlot, readPacked]

theorem evalExpr_structMember_tasks_bondSlashTreasuryBps (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "_tasks" keyExpr "bondSlashTreasuryBps") =
      some (taskBondSlashTreasuryBps oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_tasks,
    findStructMembers_tasks, findTaskMember_bondSlashTreasuryBps, readFieldWord, Bool.false_eq_true, ↓reduceIte,
    wordNormalize_idem', Verity.ContractState.readSlot, taskBondSlashTreasuryBps, taskSlot, readPacked]

private theorem findFieldWithResolvedSlot_workerActiveClaims :
    findFieldWithResolvedSlot escrowFields "workerActiveClaims" =
      some ({ name := "workerActiveClaims",
              ty := .mappingStruct .address [{ name := "__solidity_value", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 8 } }],
              slot := some 12, isTransient := false, packedBits := none }, 12) := rfl

private theorem findFieldWithResolvedSlot_taskClaimedAt :
    findFieldWithResolvedSlot escrowFields "taskClaimedAt" =
      some ({ name := "taskClaimedAt",
              ty := .mappingStruct .uint256 [{ name := "__solidity_value", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } }],
              slot := some 13, isTransient := false, packedBits := none }, 13) := rfl

theorem evalExpr_structMember_workerActiveClaims (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "workerActiveClaims" keyExpr "__solidity_value") =
      some (workerActiveClaimsVal oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_workerActiveClaims,
    findStructMembers_workerActiveClaims, findStructMember, List.find?, beq_self_eq_true,
    readFieldWord, Bool.false_eq_true, ↓reduceIte, Nat.add_zero, wordNormalize_idem',
    Verity.ContractState.readSlot, workerActiveClaimsVal, workerActiveClaimsSlot, readPacked]

theorem evalExpr_structMember_taskClaimedAt (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "taskClaimedAt" keyExpr "__solidity_value") =
      some (taskClaimedAtVal oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_taskClaimedAt,
    findStructMembers_taskClaimedAt, findStructMember, List.find?, beq_self_eq_true,
    readFieldWord, Bool.false_eq_true, ↓reduceIte, Nat.add_zero, wordNormalize_idem',
    Verity.ContractState.readSlot, taskClaimedAtVal, taskClaimedAtSlot, readPacked]

theorem evalExpr_calldatasize (o : DenoteOracle) (f : List Field) (s : DenoteState) :
    evalExpr o f s .calldatasize = some s.world.calldataSize.val := rfl

theorem evalExpr_slt {o f s a b va vb} (ha : evalExpr o f s a = some va) (hb : evalExpr o f s b = some vb) :
    evalExpr o f s (.slt a b) =
      some (boolWord (decide (
        (Verity.Core.Int256.ofUint256 (Uint256.ofNat va) : Int) <
        (Verity.Core.Int256.ofUint256 (Uint256.ofNat vb) : Int)))) := by
  simp only [evalExpr, ha, hb, Bind.bind, Option.bind]; rfl

theorem evalExpr_mul {o f s a b va vb} (ha : evalExpr o f s a = some va) (hb : evalExpr o f s b = some vb) :
    evalExpr o f s (.mul a b) = some (Uint256.ofNat va * Uint256.ofNat vb).val := by
  simp only [evalExpr, ha, hb, Bind.bind, Option.bind]; rfl

theorem evalExpr_div {o f s a b va vb} (ha : evalExpr o f s a = some va) (hb : evalExpr o f s b = some vb) :
    evalExpr o f s (.div a b) = some (Uint256.div (Uint256.ofNat va) (Uint256.ofNat vb)).val := by
  simp only [evalExpr, ha, hb, Bind.bind, Option.bind]; rfl

/-! ### Aligned `calldataloadWord` Simplification -/

/-- At aligned ABI head offset `4 + 32 * idx`, `calldataloadWord` reads the raw
    `idx`-th 32-byte calldata word modulo `2^256`. -/
theorem calldataloadWord_aligned (selector : Nat) (calldata : List Nat) (idx : Nat) :
    calldataloadWord selector calldata (4 + 32 * idx) = wordNormalize (calldata.getD idx 0) := by
  have hne0 : 4 + 32 * idx ≠ 0 := by omega
  have hnotlt4 : ¬(4 + 32 * idx < 4) := by omega
  have hsub : 4 + 32 * idx - 4 = 32 * idx := by omega
  have hdiv : 32 * idx / 32 = idx := by omega
  have hmod : 32 * idx % 32 = 0 := by omega
  simp only [calldataloadWord, hne0, hnotlt4, hsub, hdiv, hmod, ↓reduceIte,
    wordNormalize, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
    Compiler.Constants.evmModulus]

/-! ### Forward-Execution Combinators (Zero-Backtracking Deterministic Stepping) -/

theorem fwd_ite_true {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {c : Expr} {t e rest : List Stmt} {v : Nat}
    (hc : evalExpr oracle fields s c = some v) (hv : v ≠ 0) :
    execStmtList oracle fields s (.ite c t e :: rest) =
      match execStmtList oracle fields s t with
      | .continue next => execStmtList oracle fields next rest
      | out => out := by
  have hbne : (v != 0) = true := bne_iff_ne.mpr hv
  simp only [execStmtList, execStmt, hc, hbne, ↓reduceIte]
  cases execStmtList oracle fields s t <;> rfl

theorem fwd_ite_true_seq {oracle : DenoteOracle} {fields : List Field} {s s' : DenoteState}
    {c : Expr} {t e rest : List Stmt} {v : Nat}
    (hc : evalExpr oracle fields s c = some v) (hv : v ≠ 0)
    (ht : execStmtList oracle fields s t = .continue s') :
    execStmtList oracle fields s (.ite c t e :: rest) =
      execStmtList oracle fields s' rest := by
  rw [fwd_ite_true hc hv, ht]

theorem fwd_ite_false {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {c : Expr} {t e rest : List Stmt}
    (hc : evalExpr oracle fields s c = some 0) :
    execStmtList oracle fields s (.ite c t e :: rest) =
      match execStmtList oracle fields s e with
      | .continue next => execStmtList oracle fields next rest
      | out => out := by
  simp only [execStmtList, execStmt, hc, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte]
  cases execStmtList oracle fields s e <;> rfl

theorem fwd_ite_false_seq {oracle : DenoteOracle} {fields : List Field} {s s' : DenoteState}
    {c : Expr} {t e rest : List Stmt}
    (hc : evalExpr oracle fields s c = some 0)
    (he : execStmtList oracle fields s e = .continue s') :
    execStmtList oracle fields s (.ite c t e :: rest) =
      execStmtList oracle fields s' rest := by
  rw [fwd_ite_false hc, he]

theorem fwd_ite_empty_then_true {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {c : Expr} {e rest : List Stmt} {v : Nat}
    (hc : evalExpr oracle fields s c = some v) (hv : v ≠ 0) :
    execStmtList oracle fields s (.ite c [] e :: rest) =
      execStmtList oracle fields s rest := by
  rw [fwd_ite_true hc hv]; rfl

theorem fwd_ite_empty_else_false {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {c : Expr} {t rest : List Stmt}
    (hc : evalExpr oracle fields s c = some 0) :
    execStmtList oracle fields s (.ite c t [] :: rest) =
      execStmtList oracle fields s rest := by
  rw [fwd_ite_false hc]; rfl

theorem fwd_ite_revertEmpty_fail {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {c : Expr} {rest : List Stmt}
    (hc : evalExpr oracle fields s c = some 0) :
    execStmtList oracle fields s (.ite c [] [.revertEmpty] :: rest) = .revertWithData [] := by
  rw [fwd_ite_false hc]; rfl

theorem lookup_bind_ite (env : Env) (name key : String) (v : Nat) :
    lookupValue (bindValue env name v) key = if name = key then v else lookupValue env key := by
  by_cases h : name = key
  · subst h; simp [lookup_bind_same']
  · simp [h, lookup_bind_other' env name key v h]

/-- Generic clean-calldata pass step for `.ite (.lt (.calldataload (.literal (4 + 32 * idx))) (.literal bound)) [] [.revertEmpty]`. -/
theorem fwd_abi_guard_pass {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {idx bound : Nat} {rest : List Stmt}
    (hoff : 4 + 32 * idx < 2 ^ 256) (hbnd : bound < 2 ^ 256)
    (hclean : wordNormalize (s.world.calldata.getD idx 0) < bound) :
    execStmtList oracle fields s
      (.ite (.lt (.calldataload (.literal (4 + 32 * idx))) (.literal bound)) [] [.revertEmpty] :: rest) =
      execStmtList oracle fields s rest := by
  have hc : evalExpr oracle fields s
      (.lt (.calldataload (.literal (4 + 32 * idx))) (.literal bound)) = some 1 := by
    rw [evalExpr_lt (evalExpr_calldataload (evalExpr_literal_lt _ _ _ hoff))
      (evalExpr_literal_lt _ _ _ hbnd), calldataloadWord_aligned]
    simp only [decide_eq_true hclean, boolWord, ↓reduceIte]
  exact fwd_ite_empty_then_true hc one_ne_zero

/-- Generic dirty-calldata revert step for `.ite (.lt (.calldataload (.literal (4 + 32 * idx))) (.literal bound)) [] [.revertEmpty]`. -/
theorem fwd_abi_guard_dirty_revert {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {idx bound : Nat} {rest : List Stmt}
    (hoff : 4 + 32 * idx < 2 ^ 256) (hbnd : bound < 2 ^ 256)
    (hdirty : bound ≤ wordNormalize (s.world.calldata.getD idx 0)) :
    execStmtList oracle fields s
      (.ite (.lt (.calldataload (.literal (4 + 32 * idx))) (.literal bound)) [] [.revertEmpty] :: rest) =
      .revertWithData [] := by
  have hnotlt : ¬(wordNormalize (s.world.calldata.getD idx 0) < bound) := by omega
  have hc : evalExpr oracle fields s
      (.lt (.calldataload (.literal (4 + 32 * idx))) (.literal bound)) = some 0 := by
    rw [evalExpr_lt (evalExpr_calldataload (evalExpr_literal_lt _ _ _ hoff))
      (evalExpr_literal_lt _ _ _ hbnd), calldataloadWord_aligned]
    simp only [decide_eq_false hnotlt, boolWord, Bool.false_eq_true, ↓reduceIte]
  exact fwd_ite_revertEmpty_fail hc

theorem fwd_mstore {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {offExpr valExpr : Expr} {off val : Nat} {rest : List Stmt}
    (hoff : evalExpr oracle fields s offExpr = some off)
    (hval : evalExpr oracle fields s valExpr = some val) :
    execStmtList oracle fields s (.mstore offExpr valExpr :: rest) =
      execStmtList oracle fields
        { s with world := s.world.writePhysicalMemoryValue off (Uint256.ofNat val) } rest := by
  simp only [execStmtList, execStmt, hoff, hval]

theorem fwd_stop {oracle : DenoteOracle} {fields : List Field} {s : DenoteState} {rest : List Stmt} :
    execStmtList oracle fields s (.stop :: rest) = .stop { s with observedStop := true } := rfl

theorem finishFrame_stop_observed (init : Verity.ContractState) (s : DenoteState) :
    finishFrame init (.stop { s with observedStop := true }) = .ok ⟨true, [], s.world⟩ := rfl

/-! ### Exact Uint256 Arithmetic Helpers for Forward Execution -/

theorem uint256_add_val_of_lt {a b : Nat} (h : a + b < 2 ^ 256) :
    (Uint256.ofNat a + Uint256.ofNat b).val = a + b := by
  have ha : a < 2 ^ 256 := by omega
  have hb : b < 2 ^ 256 := by omega
  change ((a % 2 ^ 256) + (b % 2 ^ 256)) % 2 ^ 256 = a + b
  rw [Nat.mod_eq_of_lt ha, Nat.mod_eq_of_lt hb, Nat.mod_eq_of_lt h]

theorem uint256_sub_val_of_le {a b : Nat} (ha : a < 2 ^ 256) (hba : b ≤ a) :
    (Uint256.ofNat a - Uint256.ofNat b).val = a - b := by
  have hb : b < 2 ^ 256 := by omega
  have h1 : (Uint256.ofNat a).val = a := by
    simp only [Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt ha]
  have h2 : (Uint256.ofNat b).val = b := by
    simp only [Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt hb]
  change (Uint256.sub (Uint256.ofNat a) (Uint256.ofNat b)).val = a - b
  simp only [Uint256.sub, h1, h2, hba, ↓reduceIte, Uint256.val_ofNat, Uint256.modulus,
    UINT256_MODULUS, Nat.mod_eq_of_lt (by omega : a - b < 2 ^ 256)]

theorem uint256_mul_val_of_lt {a b : Nat} (h : a * b < 2 ^ 256)
    (ha : a < 2 ^ 256) (hb : b < 2 ^ 256) :
    (Uint256.ofNat a * Uint256.ofNat b).val = a * b := by
  change ((a % 2 ^ 256) * (b % 2 ^ 256)) % 2 ^ 256 = a * b
  rw [Nat.mod_eq_of_lt ha, Nat.mod_eq_of_lt hb, Nat.mod_eq_of_lt h]

theorem uint256_div_val_of_lt {a b : Nat} (ha : a < 2 ^ 256) (hb : b < 2 ^ 256) (hbpos : 0 < b) :
    (Uint256.div (Uint256.ofNat a) (Uint256.ofNat b)).val = a / b := by
  have h1 : (Uint256.ofNat a).val = a := by
    simp only [Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt ha]
  have h2 : (Uint256.ofNat b).val = b := by
    simp only [Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt hb]
  have hne : b ≠ 0 := by omega
  have hq : a / b < 2 ^ 256 := Nat.lt_of_le_of_lt (Nat.div_le_self a b) ha
  simp only [Uint256.div, h1, h2, hne, ↓reduceIte, Uint256.val_ofNat, Uint256.modulus,
    UINT256_MODULUS, Nat.mod_eq_of_lt hq]

/-! ### Solvency-to-Liveness Accounting Bridges -/

/-- Any single address's `withdrawable` is bounded by `totalWithdrawable`. -/
theorem withdrawableVal_le_totalWithdrawable (oracle : DenoteOracle) (w : Verity.ContractState)
    {a : Nat} (ha : a < 2 ^ 160) :
    withdrawableVal oracle w a ≤ totalWithdrawable oracle w := by
  unfold totalWithdrawable
  let idx : Fin (2 ^ 160) := ⟨a, ha⟩
  have h := Finset.add_sum_erase Finset.univ
    (fun x : Fin (2 ^ 160) => withdrawableVal oracle w x.val) (Finset.mem_univ idx)
  change withdrawableVal oracle w idx.val ≤ ∑ x : Fin (2 ^ 160), withdrawableVal oracle w x.val
  omega

/-- Any allocated task's active escrow is bounded by `totalActiveEscrow`. -/
theorem taskActiveEscrow_le_totalActiveEscrow (oracle : DenoteOracle) (w : Verity.ContractState)
    {tid : Nat} (htid : tid < nextTaskIdVal w) :
    taskActiveEscrow oracle w tid ≤ totalActiveEscrow oracle w := by
  unfold totalActiveEscrow
  have h := Finset.add_sum_erase (Finset.range (nextTaskIdVal w))
    (taskActiveEscrow oracle w) (Finset.mem_range.mpr htid)
  omega

/-- Any allocated task's active bond is bounded by `totalActiveBond`. -/
theorem taskActiveBond_le_totalActiveBond (oracle : DenoteOracle) (w : Verity.ContractState)
    {tid : Nat} (htid : tid < nextTaskIdVal w) :
    taskActiveBond oracle w tid ≤ totalActiveBond oracle w := by
  unfold totalActiveBond
  have h := Finset.add_sum_erase (Finset.range (nextTaskIdVal w))
    (taskActiveBond oracle w) (Finset.mem_range.mpr htid)
  omega

/-- Under `SolvencyInvariant`, any existing task (`client ≠ 0`, `tid < 2^64`) satisfies `tid < nextTaskIdVal`. -/
theorem tid_lt_nextTaskId_of_solvent {oracle : DenoteOracle} {w : Verity.ContractState}
    (hinv : SolvencyInvariant oracle w) {tid : Nat} (htid : tid < 2 ^ 64)
    (hc : taskClient oracle w tid ≠ 0) :
    tid < nextTaskIdVal w := by
  by_contra h
  exact hc (hinv.2 tid htid (by omega))

/-- Under `SolvencyInvariant`, EVERY pull-payment balance is backed by `selfBalance`. -/
theorem solvency_withdrawable_le_selfBalance {oracle : DenoteOracle} {w : Verity.ContractState}
    (hinv : SolvencyInvariant oracle w) {a : Nat} (ha : a < 2 ^ 160) :
    withdrawableVal oracle w a ≤ w.selfBalance.val := by
  have h1 := withdrawableVal_le_totalWithdrawable oracle w ha
  have h2 := hinv.1
  unfold totalLiabilities at h2
  omega

/-- Under `SolvencyInvariant`, crediting ANY recipient `a < 2^160` up to an active task's
    full `activeEscrow + activeBond` NEVER overflows 256-bit `uint256` (even when all
    recipients alias to the exact same address!). -/
theorem solvency_credit_no_overflow {oracle : DenoteOracle} {w : Verity.ContractState}
    (hinv : SolvencyInvariant oracle w) {tid a : Nat}
    (htid : tid < 2 ^ 64) (hc : taskClient oracle w tid ≠ 0) (ha : a < 2 ^ 160) :
    withdrawableVal oracle w a + taskActiveEscrow oracle w tid + taskActiveBond oracle w tid < 2 ^ 256 := by
  have hlt_nxt := tid_lt_nextTaskId_of_solvent hinv htid hc
  have hw := withdrawableVal_le_totalWithdrawable oracle w ha
  have he := taskActiveEscrow_le_totalActiveEscrow oracle w hlt_nxt
  have hb := taskActiveBond_le_totalActiveBond oracle w hlt_nxt
  have hliab := hinv.1
  unfold totalLiabilities at hliab
  have hbal : w.selfBalance.val < 2 ^ 256 := w.selfBalance.isLt
  omega

/-! =========================================================================
    SECTION 2: Active Task Well-Formedness, Multi-Credit Accounting,
               DecodedCall Helpers, and Shared Forward Combinators
    ========================================================================= -/

/-- Terminal task states (`Finalized = 4`, `Resolved = 6`, `DefaultResolved = 8`):
    all task escrow and challenge bonds have been settled into `withdrawable`. -/
def isTerminalTaskState (st : Nat) : Bool :=
  st == 4 || st == 6 || st == 8

theorem isTerminalTaskState_not_active {st : Nat} (ht : isTerminalTaskState st = true) :
    isActiveEscrowState st = false ∧ st ≠ 5 := by
  simp only [isTerminalTaskState, Bool.or_eq_true, beq_iff_eq] at ht
  rcases ht with (rfl | rfl) | rfl <;> simp [isActiveEscrowState]

theorem isActiveEscrowState_iff (st : Nat) :
    isActiveEscrowState st = true ↔
      st = 0 ∨ st = 1 ∨ st = 2 ∨ st = 3 ∨ st = 5 ∨ st = 7 := by
  simp only [isActiveEscrowState, Bool.or_eq_true, beq_iff_eq]; tauto

/-- Explicit well-formedness predicate for an active (non-terminal) task `tid` in
    `ShillbotEscrow`, matching the exact structural invariants maintained by `createTask`,
    `claimTask`, `submitWork`, `approveTask`, `verifyTaskAttested`, and `challengeTask`:
    1. `tid < 2^64` (valid `uint64` task identifier)
    2. `client ≠ 0` (task exists / was allocated by `createTask`)
    3. `state ∈ {Open (0), Claimed (1), Submitted (2), Verified (3), Disputed (5), Approved (7)}`
    4. Pre-verification states `{0, 1, 2, 7}` have `paymentWei = 0 ∧ feeWei = 0`
    5. Post-verification states `{3, 5}` have `paymentWei + feeWei ≤ escrowWei`.
    Notice: NO assumption on `_paused` (liveness holds EVEN WHILE PAUSED!), NO assumption
    that recipients are distinct (arbitrary aliasing is supported), and NO assumption of
    owner or attester cooperation. -/
structure ActiveTaskWellFormed (oracle : DenoteOracle) (w : Verity.ContractState) (tid : Nat) : Prop where
  tid_lt : tid < 2 ^ 64
  client_ne0 : taskClient oracle w tid ≠ 0
  active_state : isActiveEscrowState (taskState oracle w tid) = true
  pre_verify_zero :
    (taskState oracle w tid = 0 ∨ taskState oracle w tid = 1 ∨
     taskState oracle w tid = 2 ∨ taskState oracle w tid = 7) →
    taskPayment oracle w tid = 0 ∧ taskFee oracle w tid = 0
  post_verify_le :
    (taskState oracle w tid = 3 ∨ taskState oracle w tid = 5) →
    taskPayment oracle w tid + taskFee oracle w tid ≤ taskEscrow oracle w tid

/-- Complete global + task-level liveness state precondition:
    - `SolvencyInvariant oracle w` (inductively proved from genesis across all 51 entry points
      in `ShillbotEscrowSoundness.shillbotEscrow_global_solvency_from_genesis` — automatically
      implies zero 256-bit credit overflow even under full recipient aliasing AND sufficient
      `selfBalance` for every withdrawal!)
    - `reentrancyLockVal w ≠ 2` (standard unlocked `1` or genesis `0`)
    - `ActiveTaskWellFormed oracle w tid`. -/
structure EscrowLivenessState (oracle : DenoteOracle) (w : Verity.ContractState) (tid : Nat) : Prop where
  solvent : SolvencyInvariant oracle w
  unlocked : reentrancyLockVal w ≠ 2
  task_wf : ActiveTaskWellFormed oracle w tid

/-! ### Exact Deterministic Multi-Credit Application & Aliasing-Safe Accounting -/

/-- Single atomic credit `withdrawable[addr] += amt` on a `ContractState`. -/
def creditOne (oracle : DenoteOracle) (w : Verity.ContractState) (addr amt : Nat) :
    Verity.ContractState :=
  w.writePhysicalSlots [withdrawableSlot oracle addr]
    (Uint256.ofNat (withdrawableVal oracle w addr + amt))

/-- Apply a list of `(addr, amount)` credits sequentially to `withdrawable` storage slots. -/
def applyCredits (oracle : DenoteOracle) (w : Verity.ContractState) :
    List (Nat × Nat) → Verity.ContractState
  | [] => w
  | (addr, amt) :: rest => applyCredits oracle (creditOne oracle w addr amt) rest

/-- Exact cumulative wei credited to address `a` across a credit list `credits`
    (automatically sums repeated occurrences when multiple roles alias to `a`). -/
def creditSum (a : Nat) (credits : List (Nat × Nat)) : Nat :=
  ((credits.filter (fun p => p.1 == a)).map Prod.snd).sum

theorem creditSum_nil (a : Nat) : creditSum a [] = 0 := rfl

theorem creditSum_cons (a addr amt : Nat) (rest : List (Nat × Nat)) :
    creditSum a ((addr, amt) :: rest) =
      (if addr = a then amt else 0) + creditSum a rest := by
  unfold creditSum
  by_cases h : addr = a
  · subst h; simp
  · have hb : (addr == a) = false := beq_false_of_ne h
    simp [hb, h]

theorem creditSum_le_total (a : Nat) (credits : List (Nat × Nat)) :
    creditSum a credits ≤ (credits.map Prod.snd).sum := by
  induction credits with
  | nil => simp [creditSum]
  | cons p rest ih =>
    rcases p with ⟨addr, amt⟩
    rw [creditSum_cons]
    simp only [List.map_cons, List.sum_cons]
    split <;> omega

theorem applyCredits_selfBalance (oracle : DenoteOracle) (w : Verity.ContractState)
    (credits : List (Nat × Nat)) :
    (applyCredits oracle w credits).selfBalance = w.selfBalance := by
  induction credits generalizing w with
  | nil => rfl
  | cons p rest ih => exact ih _

theorem applyCredits_thisAddress (oracle : DenoteOracle) (w : Verity.ContractState)
    (credits : List (Nat × Nat)) :
    (applyCredits oracle w credits).thisAddress = w.thisAddress := by
  induction credits generalizing w with
  | nil => rfl
  | cons p rest ih => exact ih _

theorem applyCredits_singleton (oracle : DenoteOracle) (w : Verity.ContractState)
    (addr amt : Nat) :
    applyCredits oracle w [(addr, amt)] =
      w.writePhysicalSlots [withdrawableSlot oracle addr]
        (Uint256.ofNat (withdrawableVal oracle w addr + amt)) := rfl

private theorem writeSlot_same (w : Verity.ContractState) (target : Nat) (v : Uint256) :
    (w.writePhysicalSlots [target] v).storage target = v :=
  Verity.ContractState.storage_writePhysicalSlots_mem w [target] v (by simp)

private theorem writeSlot_other (w : Verity.ContractState) (target s : Nat) (v : Uint256)
    (hne : target ≠ s) :
    (w.writePhysicalSlots [target] v).storage s = w.storage s :=
  Verity.ContractState.storage_writePhysicalSlots_not_mem w [target] v (by simp [Ne.symm hne])

private theorem modifySlot_same (w : Verity.ContractState) (target : Nat) (f : Uint256 → Uint256) :
    (w.modifyPhysicalSlots [target] f).storage target = f (w.storage target) :=
  Verity.ContractState.storage_modifyPhysicalSlots_mem w [target] f (by simp)

private theorem modifySlot_other (w : Verity.ContractState) (target s : Nat) (f : Uint256 → Uint256)
    (hne : target ≠ s) :
    (w.modifyPhysicalSlots [target] f).storage s = w.storage s :=
  Verity.ContractState.storage_modifyPhysicalSlots_not_mem w [target] f (by simp [Ne.symm hne])

theorem withdrawableVal_creditOne (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (w : Verity.ContractState) {addr amt a : Nat}
    (haddr : addr < 2 ^ 160) (ha : a < 2 ^ 160)
    (hovf : withdrawableVal oracle w addr + amt < 2 ^ 256) :
    withdrawableVal oracle (creditOne oracle w addr amt) a =
      withdrawableVal oracle w a + (if addr = a then amt else 0) := by
  by_cases he : addr = a
  · subst he
    simp only [creditOne, withdrawableVal, ↓reduceIte, writeSlot_same,
      Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
    exact Nat.mod_eq_of_lt hovf
  · have hne : withdrawableSlot oracle addr ≠ withdrawableSlot oracle a := by
      intro hEq
      have hm := hcol.withdrawable_inj addr a hEq
      rw [Nat.mod_eq_of_lt haddr, Nat.mod_eq_of_lt ha] at hm
      exact he hm
    simp only [creditOne, withdrawableVal, he, ↓reduceIte, Nat.add_zero, writeSlot_other _ _ _ _ hne]

theorem creditOne_storage_other (oracle : DenoteOracle) (w : Verity.ContractState)
    (addr amt s : Nat) (hne : withdrawableSlot oracle addr ≠ s) :
    (creditOne oracle w addr amt).storage s = w.storage s :=
  writeSlot_other w (withdrawableSlot oracle addr) s _ hne

/-- Set `_tasks[tid].state := newSt` on a `ContractState`. -/
def setTaskStateWorld (oracle : DenoteOracle) (w : Verity.ContractState) (tid newSt : Nat) :
    Verity.ContractState :=
  w.modifyPhysicalSlots [taskSlot oracle tid 1]
    (fun cur => Uint256.ofNat (packedWordWrite cur.val newSt { offset := 160, width := 8 }))

theorem setTaskStateWorld_storage_other (oracle : DenoteOracle) (w : Verity.ContractState)
    (tid newSt s : Nat) (hne : taskSlot oracle tid 1 ≠ s) :
    (setTaskStateWorld oracle w tid newSt).storage s = w.storage s :=
  modifySlot_other w (taskSlot oracle tid 1) s _ hne

theorem setTaskStateWorld_taskState_same (oracle : DenoteOracle) (w : Verity.ContractState)
    (tid newSt : Nat) (hne : newSt < 2 ^ 8) :
    taskState oracle (setTaskStateWorld oracle w tid newSt) tid = newSt := by
  have hlt : ∀ x, packedWordWrite x newSt { offset := 160, width := 8 } < 2 ^ 256 := fun _ => (Uint256.or _ _).isLt
  simp only [taskState, setTaskStateWorld, modifySlot_same, Uint256.val_ofNat, Uint256.modulus,
    UINT256_MODULUS, Nat.mod_eq_of_lt (hlt _),
    readPacked_packedWordWrite_same _ newSt { offset := 160, width := 8 } (by decide)]
  exact Nat.mod_eq_of_lt hne

theorem setTaskStateWorld_taskWorker_same (oracle : DenoteOracle) (w : Verity.ContractState)
    (tid newSt : Nat) :
    taskWorker oracle (setTaskStateWorld oracle w tid newSt) tid = taskWorker oracle w tid := by
  have hlt : ∀ x, packedWordWrite x newSt { offset := 160, width := 8 } < 2 ^ 256 := fun _ => (Uint256.or _ _).isLt
  have hdisj : readPacked (packedWordWrite (w.storage (taskSlot oracle tid 1)).val newSt { offset := 160, width := 8 })
      { offset := 0, width := 160 } =
      readPacked (w.storage (taskSlot oracle tid 1)).val { offset := 0, width := 160 } :=
    readPacked_packedWordWrite_disjoint _ newSt { offset := 160, width := 8 } { offset := 0, width := 160 }
      (by decide) (by decide) (Or.inr (by decide))
  simp only [taskWorker, setTaskStateWorld, modifySlot_same, Uint256.val_ofNat, Uint256.modulus,
    UINT256_MODULUS, Nat.mod_eq_of_lt (hlt _), hdisj]

theorem applyCredits_preserves_other_slot (oracle : DenoteOracle) (w : Verity.ContractState)
    (credits : List (Nat × Nat)) (s : Nat)
    (hne : ∀ p ∈ credits, withdrawableSlot oracle p.1 ≠ s) :
    (applyCredits oracle w credits).storage s = w.storage s := by
  induction credits generalizing w with
  | nil => rfl
  | cons p rest ih =>
    rcases p with ⟨addr, amt⟩
    have h1 : withdrawableSlot oracle addr ≠ s := hne (addr, amt) (by simp)
    have h2 : ∀ q ∈ rest, withdrawableSlot oracle q.1 ≠ s := fun q hq => hne q (by simp [hq])
    rw [applyCredits, ih _ h2, creditOne_storage_other _ _ _ _ _ h1]

theorem applyCredits_withdrawable (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (w : Verity.ContractState) (credits : List (Nat × Nat))
    (haddrs : ∀ p ∈ credits, p.1 < 2 ^ 160)
    (hnoovf : ∀ a, a < 2 ^ 160 → withdrawableVal oracle w a + creditSum a credits < 2 ^ 256)
    (a : Nat) (ha : a < 2 ^ 160) :
    withdrawableVal oracle (applyCredits oracle w credits) a =
      withdrawableVal oracle w a + creditSum a credits := by
  induction credits generalizing w with
  | nil => simp [applyCredits, creditSum]
  | cons p rest ih =>
    rcases p with ⟨addr, amt⟩
    have haddr_lt : addr < 2 ^ 160 := haddrs (addr, amt) (by simp)
    have hrest_addrs : ∀ q ∈ rest, q.1 < 2 ^ 160 := fun q hq => haddrs q (by simp [hq])
    have hovf_addr : withdrawableVal oracle w addr + amt < 2 ^ 256 := by
      have h := hnoovf addr haddr_lt
      rw [creditSum_cons, if_pos rfl] at h; omega
    let w1 := creditOne oracle w addr amt
    have hw1_val : ∀ x, x < 2 ^ 160 →
        withdrawableVal oracle w1 x =
          withdrawableVal oracle w x + (if addr = x then amt else 0) :=
      fun x hx => withdrawableVal_creditOne oracle hcol w haddr_lt hx hovf_addr
    have hnoovf1 : ∀ x, x < 2 ^ 160 → withdrawableVal oracle w1 x + creditSum x rest < 2 ^ 256 := by
      intro x hx
      rw [hw1_val x hx]
      have h := hnoovf x hx
      rw [creditSum_cons] at h; omega
    rw [applyCredits, ih w1 hrest_addrs hnoovf1, hw1_val a ha, creditSum_cons]
    omega

private theorem totalWithdrawable_write_single (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (w : Verity.ContractState) {addr newVal : Nat} (haddr : addr < 2 ^ 160) (hnew : newVal < 2 ^ 256) :
    let w' := w.writePhysicalSlots [withdrawableSlot oracle addr] (Uint256.ofNat newVal)
    totalWithdrawable oracle w' + withdrawableVal oracle w addr =
      totalWithdrawable oracle w + newVal := by
  intro w'
  unfold totalWithdrawable
  let idx : Fin (2 ^ 160) := ⟨addr, haddr⟩
  have h1 := Finset.add_sum_erase Finset.univ
    (fun a : Fin (2 ^ 160) => withdrawableVal oracle w a.val) (Finset.mem_univ idx)
  have h2 := Finset.add_sum_erase Finset.univ
    (fun a : Fin (2 ^ 160) => withdrawableVal oracle w' a.val) (Finset.mem_univ idx)
  have hsame : withdrawableVal oracle w' idx.val = newVal := by
    simp only [w', idx, withdrawableVal, writeSlot_same,
      Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt hnew]
  have hrest : ∑ x ∈ Finset.univ.erase idx, withdrawableVal oracle w' x.val =
      ∑ x ∈ Finset.univ.erase idx, withdrawableVal oracle w x.val := by
    apply Finset.sum_congr rfl
    intro x hx
    have hne : x.val ≠ addr := fun heq => (Finset.mem_erase.mp hx).1 (Fin.ext heq)
    have hne_s : withdrawableSlot oracle addr ≠ withdrawableSlot oracle x.val := by
      intro hEq
      have hm := hcol.withdrawable_inj addr x.val hEq
      rw [Nat.mod_eq_of_lt haddr, Nat.mod_eq_of_lt x.isLt] at hm
      exact hne hm.symm
    simp only [w', withdrawableVal, writeSlot_other _ _ _ _ hne_s]
  change (∑ a : Fin (2 ^ 160), withdrawableVal oracle w' a.val) + withdrawableVal oracle w idx.val =
    (∑ a : Fin (2 ^ 160), withdrawableVal oracle w a.val) + newVal
  omega

theorem applyCredits_totalWithdrawable (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (w : Verity.ContractState) (credits : List (Nat × Nat))
    (haddrs : ∀ p ∈ credits, p.1 < 2 ^ 160)
    (hnoovf : ∀ a, a < 2 ^ 160 → withdrawableVal oracle w a + creditSum a credits < 2 ^ 256) :
    totalWithdrawable oracle (applyCredits oracle w credits) =
      totalWithdrawable oracle w + (credits.map Prod.snd).sum := by
  induction credits generalizing w with
  | nil => simp [applyCredits]
  | cons p rest ih =>
    rcases p with ⟨addr, amt⟩
    have haddr_lt : addr < 2 ^ 160 := haddrs (addr, amt) (by simp)
    have hrest_addrs : ∀ q ∈ rest, q.1 < 2 ^ 160 := fun q hq => haddrs q (by simp [hq])
    have hovf_addr : withdrawableVal oracle w addr + amt < 2 ^ 256 := by
      have h := hnoovf addr haddr_lt
      rw [creditSum_cons, if_pos rfl] at h; omega
    let w1 := creditOne oracle w addr amt
    have hnoovf1 : ∀ x, x < 2 ^ 160 → withdrawableVal oracle w1 x + creditSum x rest < 2 ^ 256 := by
      intro x hx
      rw [withdrawableVal_creditOne oracle hcol w haddr_lt hx hovf_addr]
      have h := hnoovf x hx; rw [creditSum_cons] at h; omega
    have hstep := totalWithdrawable_write_single oracle hcol w haddr_lt hovf_addr
    change totalWithdrawable oracle w1 + withdrawableVal oracle w addr =
      totalWithdrawable oracle w + (withdrawableVal oracle w addr + amt) at hstep
    rw [applyCredits, ih w1 hrest_addrs hnoovf1]
    simp only [List.map_cons, List.sum_cons]
    omega

/-- Universal solvency preservation for settling task `tid` into terminal state `newSt`
    (`4`, `6`, or `8`) and applying `credits` summing to `taskActiveEscrow + taskActiveBond`. -/
theorem solvency_preserved_by_settlement (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    {w0 wPre wFinal : Verity.ContractState} {tid newSt : Nat} {credits : List (Nat × Nat)}
    (hinv0 : SolvencyInvariant oracle w0)
    (htid64 : tid < 2 ^ 64) (hc_ne0 : taskClient oracle w0 tid ≠ 0)
    (hterm : isTerminalTaskState newSt = true) (hnew8 : newSt < 2 ^ 8)
    (hpre : SolvencyStateEq oracle w0 wPre)
    (haddrs : ∀ p ∈ credits, p.1 < 2 ^ 160)
    (hsum_le : (credits.map Prod.snd).sum ≤ taskActiveEscrow oracle w0 tid + taskActiveBond oracle w0 tid)
    (hfinal_eq : SolvencyStateEq oracle
      (applyCredits oracle
        (wPre.modifyPhysicalSlots [taskSlot oracle tid 1]
          (fun cur => Uint256.ofNat (packedWordWrite cur.val newSt { offset := 160, width := 8 })))
        credits)
      wFinal) :
    SolvencyInvariant oracle wFinal ∧
    totalWithdrawable oracle wFinal = totalWithdrawable oracle w0 + (credits.map Prod.snd).sum ∧
    totalActiveEscrow oracle wFinal + taskActiveEscrow oracle w0 tid = totalActiveEscrow oracle w0 ∧
    totalActiveBond oracle wFinal + taskActiveBond oracle w0 tid = totalActiveBond oracle w0 := by
  have hinvPre : SolvencyInvariant oracle wPre := hpre.preserves_solvency hinv0
  have htid_lt : tid < nextTaskIdVal wPre := by
    rw [← hpre.nextTaskId_eq]; exact tid_lt_nextTaskId_of_solvent hinv0 htid64 hc_ne0
  let wState := wPre.modifyPhysicalSlots [taskSlot oracle tid 1]
    (fun cur => Uint256.ofNat (packedWordWrite cur.val newSt { offset := 160, width := 8 }))
  let wCred := applyCredits oracle wState credits
  have hlt_pw : ∀ x, packedWordWrite x newSt { offset := 160, width := 8 } < 2 ^ 256 :=
    fun _ => (Uint256.or _ _).isLt
  have hst_new : taskState oracle wState tid = newSt := by
    simp only [wState, taskState, modifySlot_same,
      Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt (hlt_pw _),
      readPacked_packedWordWrite_same _ newSt { offset := 160, width := 8 } (by decide),
      Nat.mod_eq_of_lt hnew8]
  have hw_state_eq : ∀ a, a < 2 ^ 160 → withdrawableVal oracle wState a = withdrawableVal oracle wPre a := by
    intro a _
    simp only [wState, withdrawableVal,
      modifySlot_other _ _ _ _ (hcol.withdrawable_ne_task a tid 1 (by decide)).symm]
  have hnoovf : ∀ a, a < 2 ^ 160 → withdrawableVal oracle wState a + creditSum a credits < 2 ^ 256 := by
    intro a ha
    rw [hw_state_eq a ha, ← hpre.withdrawable_eq a ha]
    have h1 := creditSum_le_total a credits
    have h2 := solvency_credit_no_overflow hinv0 htid64 hc_ne0 ha
    omega
  have htotW_state : totalWithdrawable oracle wState = totalWithdrawable oracle wPre := by
    unfold totalWithdrawable; exact Finset.sum_congr rfl fun a _ => hw_state_eq a.val a.isLt
  have htotW_cred : totalWithdrawable oracle wCred =
      totalWithdrawable oracle w0 + (credits.map Prod.snd).sum := by
    rw [applyCredits_totalWithdrawable oracle hcol wState credits haddrs hnoovf,
        htotW_state, hpre.totalWithdrawable_eq]
  have hnxt_state : nextTaskIdVal wState = nextTaskIdVal wPre := by
    simp only [wState, nextTaskIdVal,
      modifySlot_other _ _ _ _ (hcol.scalar_ne_task 5 tid 1 (by simp [isScalarSlot]) (by decide)).symm]
  have hnxt_cred : nextTaskIdVal wCred = nextTaskIdVal wPre := by
    rw [← hnxt_state]; simp only [wCred, nextTaskIdVal]
    rw [applyCredits_preserves_other_slot oracle wState credits 5
      (fun p _ => (hcol.scalar_ne_withdrawable 5 p.1 (by simp [isScalarSlot])).symm)]
  have htask_cred : ∀ id off, off < 12 → wCred.storage (taskSlot oracle id off) = wState.storage (taskSlot oracle id off) :=
    fun id off hoff => applyCredits_preserves_other_slot oracle wState credits (taskSlot oracle id off)
      (fun p _ => hcol.withdrawable_ne_task p.1 id off hoff)
  have hterm_not := isTerminalTaskState_not_active hterm
  have hesc_upd : totalActiveEscrow oracle wCred + taskActiveEscrow oracle w0 tid =
      totalActiveEscrow oracle w0 := by
    rw [← hpre.totalActiveEscrow_eq]
    unfold totalActiveEscrow
    rw [hnxt_cred]
    have hmem : tid ∈ Finset.range (nextTaskIdVal wPre) := Finset.mem_range.mpr htid_lt
    have h1 := Finset.add_sum_erase (Finset.range (nextTaskIdVal wPre)) (taskActiveEscrow oracle wPre) hmem
    have h2 := Finset.add_sum_erase (Finset.range (nextTaskIdVal wPre)) (taskActiveEscrow oracle wCred) hmem
    have htid_cred : taskActiveEscrow oracle wCred tid = 0 := by
      simp only [taskActiveEscrow, taskState, htask_cred tid 1 (by decide)]
      change (if isActiveEscrowState (taskState oracle wState tid) then _ else 0) = 0
      rw [hst_new, hterm_not.1]; rfl
    have htid_pre : taskActiveEscrow oracle wPre tid = taskActiveEscrow oracle w0 tid := by
      simp only [taskActiveEscrow, hpre.state_eq tid htid64, hpre.escrow_eq tid htid64]
    have hrest : ∑ x ∈ (Finset.range (nextTaskIdVal wPre)).erase tid, taskActiveEscrow oracle wCred x =
        ∑ x ∈ (Finset.range (nextTaskIdVal wPre)).erase tid, taskActiveEscrow oracle wPre x := by
      apply Finset.sum_congr rfl; intro x hx
      have hmx := Finset.mem_erase.mp hx
      have hx64 : x < 2 ^ 64 := Nat.lt_trans (Finset.mem_range.mp hmx.2) (nextTaskIdVal_lt wPre)
      have hne1 : taskSlot oracle tid 1 ≠ taskSlot oracle x 1 := by
        intro hEq; have hm := (hcol.task_inj tid x 1 1 (by decide) (by decide) hEq).1
        rw [Nat.mod_eq_of_lt htid64, Nat.mod_eq_of_lt hx64] at hm; exact hmx.1 hm.symm
      have hne2 : taskSlot oracle tid 1 ≠ taskSlot oracle x 2 := fun h =>
        (by decide : (1 : Nat) ≠ 2) (hcol.task_inj tid x 1 2 (by decide) (by decide) h).2
      simp only [taskActiveEscrow, taskState, taskEscrow, htask_cred x 1 (by decide), htask_cred x 2 (by decide),
        wState, modifySlot_other _ _ _ _ hne1, modifySlot_other _ _ _ _ hne2]
    omega
  have hbond_upd : totalActiveBond oracle wCred + taskActiveBond oracle w0 tid =
      totalActiveBond oracle w0 := by
    rw [← hpre.totalActiveBond_eq]
    unfold totalActiveBond
    rw [hnxt_cred]
    have hmem : tid ∈ Finset.range (nextTaskIdVal wPre) := Finset.mem_range.mpr htid_lt
    have h1 := Finset.add_sum_erase (Finset.range (nextTaskIdVal wPre)) (taskActiveBond oracle wPre) hmem
    have h2 := Finset.add_sum_erase (Finset.range (nextTaskIdVal wPre)) (taskActiveBond oracle wCred) hmem
    have htid_cred : taskActiveBond oracle wCred tid = 0 := by
      simp only [taskActiveBond, taskState, htask_cred tid 1 (by decide)]
      change (if (taskState oracle wState tid == 5) = true then _ else 0) = 0
      rw [hst_new, beq_false_of_ne hterm_not.2]; rfl
    have htid_pre : taskActiveBond oracle wPre tid = taskActiveBond oracle w0 tid := by
      simp only [taskActiveBond, hpre.state_eq tid htid64, hpre.bond_eq tid htid64]
    have hrest : ∑ x ∈ (Finset.range (nextTaskIdVal wPre)).erase tid, taskActiveBond oracle wCred x =
        ∑ x ∈ (Finset.range (nextTaskIdVal wPre)).erase tid, taskActiveBond oracle wPre x := by
      apply Finset.sum_congr rfl; intro x hx
      have hmx := Finset.mem_erase.mp hx
      have hx64 : x < 2 ^ 64 := Nat.lt_trans (Finset.mem_range.mp hmx.2) (nextTaskIdVal_lt wPre)
      have hne1 : taskSlot oracle tid 1 ≠ taskSlot oracle x 1 := by
        intro hEq; have hm := (hcol.task_inj tid x 1 1 (by decide) (by decide) hEq).1
        rw [Nat.mod_eq_of_lt htid64, Nat.mod_eq_of_lt hx64] at hm; exact hmx.1 hm.symm
      have hne11 : taskSlot oracle tid 1 ≠ taskSlot oracle x 11 := fun h =>
        (by decide : (1 : Nat) ≠ 11) (hcol.task_inj tid x 1 11 (by decide) (by decide) h).2
      simp only [taskActiveBond, taskState, taskBond, htask_cred x 1 (by decide), htask_cred x 11 (by decide),
        wState, modifySlot_other _ _ _ _ hne1, modifySlot_other _ _ _ _ hne11]
    omega
  have hinvCred : SolvencyInvariant oracle wCred := by
    refine ⟨?_, ?_⟩
    · have hliab0 := hinv0.1
      unfold totalLiabilities at hliab0 ⊢
      have hbal : wCred.selfBalance = w0.selfBalance := by
        rw [applyCredits_selfBalance, show wState.selfBalance = wPre.selfBalance from rfl, ← hpre.selfBalance_eq]
      rw [htotW_cred, hbal]; omega
    · intro id hid hge
      rw [hnxt_cred, ← hpre.nextTaskId_eq] at hge
      have hne0 : taskSlot oracle tid 1 ≠ taskSlot oracle id 0 := fun h =>
        (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid id 1 0 (by decide) (by decide) h).2
      simp only [taskClient, htask_cred id 0 (by decide), wState, modifySlot_other _ _ _ _ hne0]
      change taskClient oracle wPre id = 0
      rw [← hpre.client_eq id hid]
      exact hinv0.2 id hid hge
  refine ⟨hfinal_eq.preserves_solvency hinvCred, ?_, ?_, ?_⟩
  · rw [hfinal_eq.totalWithdrawable_eq, htotW_cred]
  · rw [hfinal_eq.totalActiveEscrow_eq]; exact hesc_upd
  · rw [hfinal_eq.totalActiveBond_eq]; exact hbond_upd

/-- Unified O(1) postcondition derivation for ANY terminal settlement transition:
    `w0 → wState = setTaskStateWorld oracle w0 tid newSt → wCred = applyCredits oracle wState credits → wEmit`. -/
theorem settlement_world_postconditions (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    {before w0 wEmit : Verity.ContractState} {tid newSt : Nat} {credits : List (Nat × Nat)}
    (hinv : SolvencyInvariant oracle before)
    (htid64 : tid < 2 ^ 64) (hc_ne0 : taskClient oracle before tid ≠ 0)
    (hterm : isTerminalTaskState newSt = true) (hnew_lt : newSt < 2 ^ 8)
    (hsol0 : SolvencyStateEq oracle before w0) (hlock0 : reentrancyLockVal w0 = reentrancyLockVal before)
    (hthis0 : w0.thisAddress = before.thisAddress)
    (haddrs : ∀ p ∈ credits, p.1 < 2 ^ 160)
    (hsum : (credits.map Prod.snd).sum = taskActiveEscrow oracle before tid + taskActiveBond oracle before tid)
    (hemit_sto : ∀ sl, wEmit.storage sl = (applyCredits oracle (setTaskStateWorld oracle w0 tid newSt) credits).storage sl)
    (hemit_bal : wEmit.selfBalance = (applyCredits oracle (setTaskStateWorld oracle w0 tid newSt) credits).selfBalance)
    (hemit_this : wEmit.thisAddress = (applyCredits oracle (setTaskStateWorld oracle w0 tid newSt) credits).thisAddress) :
    taskState oracle wEmit tid = newSt ∧
    (∀ a, a < 2 ^ 160 →
      withdrawableVal oracle wEmit a = withdrawableVal oracle before a + creditSum a credits) ∧
    (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle wEmit id = taskState oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskClient oracle wEmit id = taskClient oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskEscrow oracle wEmit id = taskEscrow oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskBond oracle wEmit id = taskBond oracle before id) ∧
    nextTaskIdVal wEmit = nextTaskIdVal before ∧
    wEmit.selfBalance = before.selfBalance ∧
    wEmit.thisAddress = before.thisAddress ∧
    reentrancyLockVal wEmit = reentrancyLockVal before ∧
    totalWithdrawable oracle wEmit = totalWithdrawable oracle before + (credits.map Prod.snd).sum ∧
    totalActiveEscrow oracle wEmit + taskActiveEscrow oracle before tid = totalActiveEscrow oracle before ∧
    totalActiveBond oracle wEmit + taskActiveBond oracle before tid = totalActiveBond oracle before ∧
    SolvencyInvariant oracle wEmit := by
  let wState := setTaskStateWorld oracle w0 tid newSt
  have hsol_post := solvency_preserved_by_settlement oracle hcol
    (w0 := before) (wPre := w0) (wFinal := wEmit) (tid := tid) (newSt := newSt) (credits := credits)
    hinv htid64 hc_ne0 hterm hnew_lt hsol0 haddrs (Nat.le_of_eq hsum)
    (SolvencyStateEq.of_storage_eq hemit_bal.symm (fun sl => (hemit_sto sl).symm))
  have hw_st_eq : ∀ a, a < 2 ^ 160 → withdrawableVal oracle wState a = withdrawableVal oracle before a := by
    intro a ha
    simp only [withdrawableVal, wState,
      setTaskStateWorld_storage_other _ _ _ _ _ (hcol.withdrawable_ne_task a tid 1 (by decide)).symm]
    exact (hsol0.withdrawable_eq a ha).symm
  have hnoovf : ∀ a, a < 2 ^ 160 → withdrawableVal oracle wState a + creditSum a credits < 2 ^ 256 := by
    intro a ha; rw [hw_st_eq a ha]
    have hle := creditSum_le_total a credits
    have h2 := solvency_credit_no_overflow hinv htid64 hc_ne0 ha
    omega
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, hsol_post.2.1, hsol_post.2.2.1, hsol_post.2.2.2, hsol_post.1⟩
  · simp only [taskState, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState credits (taskSlot oracle tid 1)
      (fun p _ => hcol.withdrawable_ne_task p.1 tid 1 (by decide))]
    exact setTaskStateWorld_taskState_same oracle w0 tid newSt hnew_lt
  · intro a ha
    rw [show withdrawableVal oracle wEmit a = withdrawableVal oracle (applyCredits oracle wState credits) a by
      simp only [withdrawableVal, hemit_sto, wState]]
    rw [applyCredits_withdrawable oracle hcol wState credits haddrs hnoovf a ha, hw_st_eq a ha]
  · intro id hid hne_id
    simp only [taskState, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState credits (taskSlot oracle id 1)
      (fun p _ => hcol.withdrawable_ne_task p.1 id 1 (by decide))]
    have hne_s : taskSlot oracle tid 1 ≠ taskSlot oracle id 1 := by
      intro hEq; have hm := (hcol.task_inj tid id 1 1 (by decide) (by decide) hEq).1
      rw [Nat.mod_eq_of_lt htid64, Nat.mod_eq_of_lt hid] at hm; exact hne_id hm.symm
    simp only [wState, setTaskStateWorld_storage_other _ _ _ _ _ hne_s]
    exact (hsol0.state_eq id hid).symm
  · intro id hid
    simp only [taskClient, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState credits (taskSlot oracle id 0)
      (fun p _ => hcol.withdrawable_ne_task p.1 id 0 (by decide))]
    have hne_s : taskSlot oracle tid 1 ≠ taskSlot oracle id 0 := fun h =>
      (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid id 1 0 (by decide) (by decide) h).2
    simp only [wState, setTaskStateWorld_storage_other _ _ _ _ _ hne_s]
    exact (hsol0.client_eq id hid).symm
  · intro id hid
    simp only [taskEscrow, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState credits (taskSlot oracle id 2)
      (fun p _ => hcol.withdrawable_ne_task p.1 id 2 (by decide))]
    have hne_s : taskSlot oracle tid 1 ≠ taskSlot oracle id 2 := fun h =>
      (by decide : (1 : Nat) ≠ 2) (hcol.task_inj tid id 1 2 (by decide) (by decide) h).2
    simp only [wState, setTaskStateWorld_storage_other _ _ _ _ _ hne_s]
    exact (hsol0.escrow_eq id hid).symm
  · intro id hid
    simp only [taskBond, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState credits (taskSlot oracle id 11)
      (fun p _ => hcol.withdrawable_ne_task p.1 id 11 (by decide))]
    have hne_s : taskSlot oracle tid 1 ≠ taskSlot oracle id 11 := fun h =>
      (by decide : (1 : Nat) ≠ 11) (hcol.task_inj tid id 1 11 (by decide) (by decide) h).2
    simp only [wState, setTaskStateWorld_storage_other _ _ _ _ _ hne_s]
    exact (hsol0.bond_eq id hid).symm
  · simp only [nextTaskIdVal, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState credits 5
      (fun p _ => (hcol.scalar_ne_withdrawable 5 p.1 (by simp [isScalarSlot])).symm)]
    simp only [wState, setTaskStateWorld_storage_other _ _ _ _ _
      (hcol.scalar_ne_task 5 tid 1 (by simp [isScalarSlot]) (by decide)).symm]
    exact hsol0.nextTaskId_eq.symm
  · rw [hemit_bal, applyCredits_selfBalance]
    exact hsol0.selfBalance_eq.symm
  · rw [hemit_this, applyCredits_thisAddress]
    exact hthis0
  · simp only [reentrancyLockVal, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState credits rawReentrancyLockSlot
      (fun p _ => (hcol.scalar_ne_withdrawable rawReentrancyLockSlot p.1 (by simp [isScalarSlot])).symm)]
    simp only [wState, setTaskStateWorld_storage_other _ _ _ _ _
      (hcol.scalar_ne_task rawReentrancyLockSlot tid 1 (by simp [isScalarSlot]) (by decide)).symm]
    exact hlock0

private theorem add_ite_lt {base a b lim : Nat} (P : Prop) [Decidable P]
    (h : base + (a + b) < lim) : base + (if P then a else 0) + b < lim := by
  by_cases hP : P <;> simp only [hP, ↓reduceIte] <;> omega

private theorem add_ite2_lt {base a b c lim : Nat} (P Q : Prop) [Decidable P] [Decidable Q]
    (h : base + (a + b + c) < lim) :
    base + ((if P then a else 0) + (if Q then b else 0)) + c < lim := by
  by_cases hP : P <;> by_cases hQ : Q <;> simp only [hP, hQ, ↓reduceIte] <;> omega

private theorem add_ite3_lt {base a b c d lim : Nat} (P Q R : Prop)
    [Decidable P] [Decidable Q] [Decidable R]
    (h : base + (a + b + c + d) < lim) :
    base + ((if P then a else 0) + ((if Q then b else 0) + (if R then c else 0))) + d < lim := by
  by_cases hP : P <;> by_cases hQ : Q <;> by_cases hR : R <;> simp only [hP, hQ, hR, ↓reduceIte] <;> omega

/-! ### `DecodedCall` Constructors for Canonical Liveness Transactions -/

theorem decodedCall_withdraw (w : Verity.ContractState) :
    DecodedCall (escrowFn 46) w [] := rfl

private theorem decodedCall_single_u64 (i : Nat) (hi : i < shillbotEscrowModel.functions.length)
    (hbp : (escrowFn i hi).bindingParams = [{ name := "taskId", ty := .uintN 64 }])
    (w : Verity.ContractState) (tid : Nat) (htid : tid < 2 ^ 64)
    (hcd : w.calldata = [tid]) :
    DecodedCall (escrowFn i hi) w [("taskId", tid)] := by
  have h256 : tid < 2 ^ 256 := Nat.lt_trans htid (Nat.pow_lt_pow_right (by decide) (by decide))
  have hand : tid &&& (2 ^ 64 - 1) = tid := by
    rw [Nat.and_two_pow_sub_one_eq_mod, Nat.mod_eq_of_lt htid]
  unfold DecodedCall
  rw [hbp, hcd]
  simp only [Denote.bindExternalParams, DynamicAbi.bindExternalParams,
    DynamicAbi.bindSupportedParams, DynamicAbi.decodeSupportedParamWord,
    DynamicAbi.validatedWord, DynamicAbi.wordNormalize,
    List.length_cons, List.length_nil, Nat.le_refl, ↓reduceIte,
    Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt h256,
    hand, Pure.pure, Bind.bind, Option.bind]

theorem decodedCall_cancelTask (w : Verity.ContractState) {tid : Nat} (htid : tid < 2 ^ 64) (hcd : w.calldata = [tid]) :
    DecodedCall (escrowFn 23) w [("taskId", tid)] := decodedCall_single_u64 23 (by decide) rfl w tid htid hcd

theorem decodedCall_reclaimExpiredClaim (w : Verity.ContractState) {tid : Nat} (htid : tid < 2 ^ 64) (hcd : w.calldata = [tid]) :
    DecodedCall (escrowFn 25) w [("taskId", tid)] := decodedCall_single_u64 25 (by decide) rfl w tid htid hcd

theorem decodedCall_defaultResolve (w : Verity.ContractState) {tid : Nat} (htid : tid < 2 ^ 64) (hcd : w.calldata = [tid]) :
    DecodedCall (escrowFn 33) w [("taskId", tid)] := decodedCall_single_u64 33 (by decide) rfl w tid htid hcd

theorem decodedCall_finalizeTask (w : Verity.ContractState) {tid : Nat} (htid : tid < 2 ^ 64) (hcd : w.calldata = [tid]) :
    DecodedCall (escrowFn 34) w [("taskId", tid)] := decodedCall_single_u64 34 (by decide) rfl w tid htid hcd

theorem decodedCall_expireTask (w : Verity.ContractState) {tid : Nat} (htid : tid < 2 ^ 64) (hcd : w.calldata = [tid]) :
    DecodedCall (escrowFn 35) w [("taskId", tid)] := decodedCall_single_u64 35 (by decide) rfl w tid htid hcd

theorem decodedCall_withdrawFor (w : Verity.ContractState) {recip : Nat} (hrec : recip < 2 ^ 160) (hcd : w.calldata = [recip]) :
    DecodedCall (escrowFn 47) w [("to", recip)] := by
  have h256 : recip < 2 ^ 256 := Nat.lt_trans hrec (Nat.pow_lt_pow_right (by decide) (by decide))
  have hand : recip &&& Compiler.Constants.addressMask = recip := by
    change recip &&& (2 ^ 160 - 1) = recip
    rw [Nat.and_two_pow_sub_one_eq_mod, Nat.mod_eq_of_lt hrec]
  unfold DecodedCall
  have hbp : (escrowFn 47).bindingParams = [{ name := "to", ty := .address }] := rfl
  rw [hbp, hcd]
  simp only [Denote.bindExternalParams, DynamicAbi.bindExternalParams,
    DynamicAbi.bindSupportedParams, DynamicAbi.decodeSupportedParamWord,
    DynamicAbi.validatedWord, DynamicAbi.wordNormalize,
    List.length_cons, List.length_nil, Nat.le_refl, ↓reduceIte,
    Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt h256,
    hand, Pure.pure, Bind.bind, Option.bind]

theorem decodedCall_resolveChallenge (w : Verity.ContractState) {tid won : Nat}
    (htid : tid < 2 ^ 64) (hwon : won < 2) (hcd : w.calldata = [tid, won]) :
    DecodedCall (escrowFn 32) w [("taskId", tid), ("challengerWon", won)] := by
  have htid256 : tid < 2 ^ 256 := by omega
  have hand1 : tid &&& (2 ^ 64 - 1) = tid := by
    rw [Nat.and_two_pow_sub_one_eq_mod, Nat.mod_eq_of_lt htid]
  have hwon_eq : (won = 0 ∨ won = 1) := by omega
  unfold DecodedCall
  have hbp : (escrowFn 32).bindingParams =
      [{ name := "taskId", ty := .uintN 64 }, { name := "challengerWon", ty := .bool }] := rfl
  rw [hbp, hcd]
  rcases hwon_eq with rfl | rfl <;>
  · simp only [Denote.bindExternalParams, DynamicAbi.bindExternalParams,
      DynamicAbi.bindSupportedParams, DynamicAbi.decodeSupportedParamWord,
      DynamicAbi.validatedWord, DynamicAbi.wordNormalize,
      List.length_cons, List.length_nil, Nat.le_refl, ↓reduceIte,
      Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
      Nat.mod_eq_of_lt htid256, hand1, Pure.pure, Bind.bind, Option.bind]
    try simp

/-! ### Shared Forward-Stepping Blocks for Liveness Proofs -/

theorem fwd_checked_sub_wb {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {vA vB vOut vAlias : String} {va vb : Nat}
    {rest : List Stmt}
    (hA : lookupValue b vA = va) (hB : lookupValue b vB = vb)
    (hva : va < 2 ^ 256) (hba : vb ≤ va)
    (hneOutA : vOut ≠ vA) (hneOutB : vOut ≠ vB) :
    ∃ b',
      lookupValue b' vAlias = va - vb ∧
      (∀ k, k ≠ vOut → k ≠ vAlias → lookupValue b' k = lookupValue b k) ∧
      execStmtList oracle escrowFields (setWB s w b)
        ( .letVar vOut (.literal 0) ::
          .ite (.lt (.localVar vA) (.localVar vB)) [.panic .arithmeticOverflow]
            [.assignVar vOut (.sub (.localVar vA) (.localVar vB))] ::
          .letVar vAlias (.localVar vOut) :: rest ) =
        execStmtList oracle escrowFields (setWB s w b') rest := by
  let b1 := bindValue b vOut 0
  have hA1 : lookupValue b1 vA = va := by rw [lookup_bind_other' b vOut vA 0 hneOutA, hA]
  have hB1 : lookupValue b1 vB = vb := by rw [lookup_bind_other' b vOut vB 0 hneOutB, hB]
  let b2 := bindValue b1 vOut (va - vb)
  let b3 := bindValue b2 vAlias (va - vb)
  refine ⟨b3, lookup_bind_same' _ _ _, fun k hk1 hk2 => by
    simp only [b3, b2, b1, lookup_bind_other' _ _ _ _ (Ne.symm hk2), lookup_bind_other' _ _ _ _ (Ne.symm hk1)], ?_⟩
  rw [step_letVar (evalExpr_literal_lt oracle escrowFields (setWB s w b) (n := 0) (by decide))]
  change execStmtList oracle escrowFields (setWB s w b1) _ = _
  have hlt : evalExpr oracle escrowFields (setWB s w b1) (.lt (.localVar vA) (.localVar vB)) = some 0 := by
    rw [evalExpr_lt (evalExpr_localVar _ _ _ _) (evalExpr_localVar _ _ _ _)]
    simp only [setWB_bindings, hA1, hB1, decide_eq_false (show ¬(va < vb) by omega),
      boolWord, Bool.false_eq_true, ↓reduceIte]
  rw [fwd_ite_false hlt]
  have hsub : evalExpr oracle escrowFields (setWB s w b1) (.sub (.localVar vA) (.localVar vB)) = some (va - vb) := by
    rw [evalExpr_sub (evalExpr_localVar _ _ _ _) (evalExpr_localVar _ _ _ _)]
    simp only [setWB_bindings, hA1, hB1, uint256_sub_val_of_le hva hba]
  rw [step_assignVar hsub]
  change execStmtList oracle escrowFields (setWB s w b2) _ = _
  rw [step_letVar (show evalExpr oracle escrowFields (setWB s w b2) (.localVar vOut) = some (va - vb) by
    simp only [evalExpr_localVar, setWB_bindings, b2, lookup_bind_same'])]
  rfl

theorem fwd_checked_add_wb {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {vA vB vOut vAlias : String} {va vb : Nat}
    {rest : List Stmt}
    (hA : lookupValue b vA = va) (hB : lookupValue b vB = vb)
    (hsum : va + vb < 2 ^ 256)
    (hneOutA : vOut ≠ vA) (hneOutB : vOut ≠ vB) :
    ∃ b',
      lookupValue b' vAlias = va + vb ∧
      (∀ k, k ≠ vOut → k ≠ vAlias → lookupValue b' k = lookupValue b k) ∧
      execStmtList oracle escrowFields (setWB s w b)
        ( .letVar vOut (.literal 0) ::
          .ite (.lt (.add (.localVar vA) (.localVar vB)) (.localVar vA)) [.panic .arithmeticOverflow]
            [.assignVar vOut (.add (.localVar vA) (.localVar vB))] ::
          .letVar vAlias (.localVar vOut) :: rest ) =
        execStmtList oracle escrowFields (setWB s w b') rest := by
  let b1 := bindValue b vOut 0
  have hA1 : lookupValue b1 vA = va := by rw [lookup_bind_other' b vOut vA 0 hneOutA, hA]
  have hB1 : lookupValue b1 vB = vb := by rw [lookup_bind_other' b vOut vB 0 hneOutB, hB]
  let b2 := bindValue b1 vOut (va + vb)
  let b3 := bindValue b2 vAlias (va + vb)
  refine ⟨b3, lookup_bind_same' _ _ _, fun k hk1 hk2 => by
    simp only [b3, b2, b1, lookup_bind_other' _ _ _ _ (Ne.symm hk2), lookup_bind_other' _ _ _ _ (Ne.symm hk1)], ?_⟩
  rw [step_letVar (evalExpr_literal_lt oracle escrowFields (setWB s w b) (n := 0) (by decide))]
  change execStmtList oracle escrowFields (setWB s w b1) _ = _
  have hadd : evalExpr oracle escrowFields (setWB s w b1) (.add (.localVar vA) (.localVar vB)) = some (va + vb) := by
    rw [evalExpr_add (evalExpr_localVar _ _ _ _) (evalExpr_localVar _ _ _ _)]
    simp only [setWB_bindings, hA1, hB1, uint256_add_val_of_lt hsum]
  have hlt : evalExpr oracle escrowFields (setWB s w b1)
      (.lt (.add (.localVar vA) (.localVar vB)) (.localVar vA)) = some 0 := by
    rw [evalExpr_lt hadd (evalExpr_localVar _ _ _ _)]
    simp only [setWB_bindings, hA1, decide_eq_false (show ¬(va + vb < va) by omega),
      boolWord, Bool.false_eq_true, ↓reduceIte]
  rw [fwd_ite_false hlt, step_assignVar hadd]
  change execStmtList oracle escrowFields (setWB s w b2) _ = _
  rw [step_letVar (show evalExpr oracle escrowFields (setWB s w b2) (.localVar vOut) = some (va + vb) by
    simp only [evalExpr_localVar, setWB_bindings, b2, lookup_bind_same'])]
  rfl

/-- Forward-stepping lemma for the canonical 7-statement `_credit(addrExpr, amtVar)` block. -/
theorem fwd_credit_wb {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env}
    {addrExpr : Expr} {vAddrRaw vAmtSrc vAmt vMask vCur vNew : String}
    {addr amt : Nat} {rest : List Stmt}
    (haddr_ev : evalExpr oracle escrowFields (setWB s w b) addrExpr = some addr)
    (haddr_lt : addr < 2 ^ 160)
    (hamt_ev : lookupValue b vAmtSrc = amt)
    (hovf : withdrawableVal oracle w addr + amt < 2 ^ 256)
    (h1 : vAddrRaw ≠ vAmtSrc) (h2 : vAmt ≠ vAddrRaw)
    (h3 : vMask ≠ vAmt) (h4 : vCur ≠ vAmt) (h5 : vNew ≠ vAmt)
    (h6 : vCur ≠ vMask) (h7 : vNew ≠ vMask) (h8 : vNew ≠ vCur) :
    ∃ b',
      (∀ k, k ≠ vAddrRaw → k ≠ vAmt → k ≠ vMask → k ≠ vCur → k ≠ vNew →
        lookupValue b' k = lookupValue b k) ∧
      execStmtList oracle escrowFields (setWB s w b)
        ( .letVar vAddrRaw addrExpr ::
          .letVar vAmt (.localVar vAmtSrc) ::
          .letVar vMask (.bitAnd (.localVar vAddrRaw) (.literal addrMask)) ::
          .letVar vCur (.structMember "withdrawable" (.localVar vMask) "__solidity_value") ::
          .letVar vNew (.literal 0) ::
          .ite (.lt (.add (.localVar vCur) (.localVar vAmt)) (.localVar vCur))
            [.panic .arithmeticOverflow]
            [.assignVar vNew (.add (.localVar vCur) (.localVar vAmt))] ::
          .setStructMember "withdrawable" (.localVar vMask) "__solidity_value" (.localVar vNew) ::
          rest ) =
      execStmtList oracle escrowFields (setWB s (creditOne oracle w addr amt) b') rest := by
  let cur := withdrawableVal oracle w addr
  let b1 := bindValue b vAddrRaw addr
  let b2 := bindValue b1 vAmt amt
  let b3 := bindValue b2 vMask addr
  let b4 := bindValue b3 vCur cur
  let b5 := bindValue b4 vNew 0
  let b6 := bindValue b5 vNew (cur + amt)
  refine ⟨b6, fun k hk1 hk2 hk3 hk4 hk5 => by
    simp only [b6, b5, b4, b3, b2, b1,
      lookup_bind_other' _ _ _ _ (Ne.symm hk5), lookup_bind_other' _ _ _ _ (Ne.symm hk4),
      lookup_bind_other' _ _ _ _ (Ne.symm hk3), lookup_bind_other' _ _ _ _ (Ne.symm hk2),
      lookup_bind_other' _ _ _ _ (Ne.symm hk1)], ?_⟩
  rw [step_letVar haddr_ev]
  change execStmtList oracle escrowFields (setWB s w b1) _ = _
  rw [step_letVar (show evalExpr oracle escrowFields (setWB s w b1) (.localVar vAmtSrc) = some amt by
    simp only [evalExpr_localVar, setWB_bindings, b1, lookup_bind_other' _ _ _ _ h1, hamt_ev])]
  change execStmtList oracle escrowFields (setWB s w b2) _ = _
  have hmask : evalExpr oracle escrowFields (setWB s w b2)
      (.bitAnd (.localVar vAddrRaw) (.literal addrMask)) = some addr := by
    rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
    simp only [setWB_bindings, b2, b1, lookup_bind_other' _ _ _ _ h2, lookup_bind_same',
      bitAnd_addrMask_eq haddr_lt]
  rw [step_letVar hmask]
  change execStmtList oracle escrowFields (setWB s w b3) _ = _
  have hcur : evalExpr oracle escrowFields (setWB s w b3)
      (.structMember "withdrawable" (.localVar vMask) "__solidity_value") = some cur :=
    evalExpr_structMember_withdrawable oracle (setWB s w b3) (.localVar vMask) addr
      (by simp only [evalExpr_localVar, setWB_bindings, b3, lookup_bind_same'])
  rw [step_letVar hcur]
  change execStmtList oracle escrowFields (setWB s w b4) _ = _
  rw [step_letVar (evalExpr_literal_lt oracle escrowFields (setWB s w b4) (n := 0) (by decide))]
  change execStmtList oracle escrowFields (setWB s w b5) _ = _
  have hb5_cur : lookupValue b5 vCur = cur := by
    simp only [b5, lookup_bind_other' _ _ _ _ h8, b4, lookup_bind_same']
  have hb5_amt : lookupValue b5 vAmt = amt := by
    simp only [b5, b4, b3, lookup_bind_other' _ _ _ _ h5,
      lookup_bind_other' _ _ _ _ h4, lookup_bind_other' _ _ _ _ h3, b2, lookup_bind_same']
  have hadd : evalExpr oracle escrowFields (setWB s w b5)
      (.add (.localVar vCur) (.localVar vAmt)) = some (cur + amt) := by
    rw [evalExpr_add (evalExpr_localVar _ _ _ _) (evalExpr_localVar _ _ _ _)]
    simp only [setWB_bindings, hb5_cur, hb5_amt, uint256_add_val_of_lt (show cur + amt < 2 ^ 256 from hovf)]
  have hlt : evalExpr oracle escrowFields (setWB s w b5)
      (.lt (.add (.localVar vCur) (.localVar vAmt)) (.localVar vCur)) = some 0 := by
    rw [evalExpr_lt hadd (evalExpr_localVar _ _ _ _)]
    simp only [setWB_bindings, hb5_cur, decide_eq_false (show ¬(cur + amt < cur) by omega),
      boolWord, Bool.false_eq_true, ↓reduceIte]
  rw [fwd_ite_false hlt, step_assignVar hadd]
  change execStmtList oracle escrowFields (setWB s w b6) _ = _
  have hb6_mask : evalExpr oracle escrowFields (setWB s w b6) (.localVar vMask) = some addr := by
    simp only [evalExpr_localVar, setWB_bindings, b6, b5, b4,
      lookup_bind_other' _ _ _ _ h7, lookup_bind_other' _ _ _ _ h6, b3, lookup_bind_same']
  have hb6_new : evalExpr oracle escrowFields (setWB s w b6) (.localVar vNew) = some (cur + amt) := by
    simp only [evalExpr_localVar, setWB_bindings, b6, lookup_bind_same']
  rw [step_setWithdrawable_wb hb6_mask hb6_new]; rfl

/-- Forward-stepping lemma for the shared 7-statement task-existence + exact-state check
    used by `cancelTask` (0), `reclaimExpiredClaim` (1), `finalizeTask` (3), and `defaultResolve` (5). -/
theorem fwd_task_exists_and_state_wb {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {tid expectedSt : Nat} {rest : List Stmt}
    (htid : lookupValue b "taskId" = tid)
    (hc : taskClient oracle w tid ≠ 0)
    (hst : taskState oracle w tid = expectedSt)
    (hst9 : expectedSt < 9) :
    ∃ b',
      (∀ k, k ≠ "_verity_slice_tmp_0" → k ≠ "_verity_slice_tmp_1" →
            k ≠ "_verity_slice_tmp_2" → k ≠ "_verity_slice_tmp_3" →
        lookupValue b' k = lookupValue b k) ∧
      execStmtList oracle escrowFields (setWB s w b)
        ( .letVar "_verity_slice_tmp_0" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)) ::
          .ite (.localVar "_verity_slice_tmp_0") [.requireError (.literal 0) "InvalidStatus" []] [] ::
          .letVar "_verity_slice_tmp_1" (.structMember "_tasks" (.param "taskId") "state") ::
          .ite (.lt (.localVar "_verity_slice_tmp_1") (.literal 9)) [] [.panicCode (.literal 33)] ::
          .letVar "_verity_slice_tmp_2" (.bitAnd (.localVar "_verity_slice_tmp_1") (.literal 255)) ::
          .letVar "_verity_slice_tmp_3" (.logicalNot (.eq (.localVar "_verity_slice_tmp_2") (.literal expectedSt))) ::
          .ite (.localVar "_verity_slice_tmp_3") [.requireError (.literal 0) "InvalidStatus" []] [] ::
          rest ) =
      execStmtList oracle escrowFields (setWB s w b') rest := by
  let b1 := bindValue b "_verity_slice_tmp_0" 0
  let b2 := bindValue b1 "_verity_slice_tmp_1" expectedSt
  let b3 := bindValue b2 "_verity_slice_tmp_2" expectedSt
  let b4 := bindValue b3 "_verity_slice_tmp_3" 0
  refine ⟨b4, fun k h0 h1 h2 h3 => by
    simp only [b4, b3, b2, b1,
      lookup_bind_other' _ _ _ _ (Ne.symm h3), lookup_bind_other' _ _ _ _ (Ne.symm h2),
      lookup_bind_other' _ _ _ _ (Ne.symm h1), lookup_bind_other' _ _ _ _ (Ne.symm h0)], ?_⟩
  have h0 : evalExpr oracle escrowFields (setWB s w b)
      (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)) = some 0 := by
    rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_structMember_tasks_client oracle _ _ tid (by simp [evalExpr_param, htid]))
      (evalExpr_literal_lt _ _ _ (by decide))) (evalExpr_literal_lt _ _ _ (by decide))]
    simp only [setWB_world, bitAnd_addrMask_eq (taskClient_lt oracle w tid),
      decide_eq_false hc, boolWord, Bool.false_eq_true, ↓reduceIte]
  rw [step_letVar h0]
  change execStmtList oracle escrowFields (setWB s w b1) _ = _
  rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b1, lookup_bind_same'])]
  have h1 : evalExpr oracle escrowFields (setWB s w b1)
      (.structMember "_tasks" (.param "taskId") "state") = some expectedSt := by
    rw [evalExpr_structMember_tasks_state oracle _ _ tid
      (by simp only [evalExpr_param, setWB_bindings, b1]; rw [lookup_bind_other' _ _ _ _ (by decide), htid]),
      setWB_world, hst]
  rw [step_letVar h1]
  change execStmtList oracle escrowFields (setWB s w b2) _ = _
  have hlt9 : evalExpr oracle escrowFields (setWB s w b2)
      (.lt (.localVar "_verity_slice_tmp_1") (.literal 9)) = some 1 := by
    rw [evalExpr_lt (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
    simp only [setWB_bindings, b2, lookup_bind_same', decide_eq_true hst9, boolWord, ↓reduceIte]
  rw [fwd_ite_empty_then_true hlt9 one_ne_zero]
  have h2 : evalExpr oracle escrowFields (setWB s w b2)
      (.bitAnd (.localVar "_verity_slice_tmp_1") (.literal 255)) = some expectedSt := by
    rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
    simp only [setWB_bindings, b2, lookup_bind_same', bitAnd_u8Mask_eq (show expectedSt < 2 ^ 8 by omega)]
  rw [step_letVar h2]
  change execStmtList oracle escrowFields (setWB s w b3) _ = _
  have h3 : evalExpr oracle escrowFields (setWB s w b3)
      (.logicalNot (.eq (.localVar "_verity_slice_tmp_2") (.literal expectedSt))) = some 0 := by
    rw [evalExpr_logicalNot (evalExpr_eq (evalExpr_localVar _ _ _ _)
      (evalExpr_literal_lt _ _ _ (show expectedSt < 2 ^ 256 by omega)))]
    simp only [setWB_bindings, b3, lookup_bind_same', decide_true, boolWord, ↓reduceIte,
      one_ne_zero, decide_false, Bool.false_eq_true]
  rw [step_letVar h3]
  change execStmtList oracle escrowFields (setWB s w b4) _ = _
  rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b4, lookup_bind_same'])]

/-- Forward-stepping lemma for `setStructMember "workerActiveClaims" keyExpr "__solidity_value" valExpr`. -/
theorem fwd_setWorkerActiveClaims_wb {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {keyExpr valExpr : Expr} {k v : Nat} {rest : List Stmt}
    (hk : evalExpr oracle escrowFields (setWB s w b) keyExpr = some k)
    (hv : evalExpr oracle escrowFields (setWB s w b) valExpr = some v) :
    execStmtList oracle escrowFields (setWB s w b)
        (.setStructMember "workerActiveClaims" keyExpr "__solidity_value" valExpr :: rest) =
      execStmtList oracle escrowFields
        (setWB s
          (w.modifyPhysicalSlots [workerActiveClaimsSlot oracle k]
            (fun cur => Uint256.ofNat (packedWordWrite cur.val v { offset := 0, width := 8 })))
          b)
        rest := by
  simp only [execStmtList, execStmt, hk, hv, findFieldWriteSlots_workerActiveClaims,
    findStructMembers_workerActiveClaims, findStructMember, List.find?, beq_self_eq_true,
    writeAddressKeyedMappingPackedWordFieldSlots, fieldIsTransient_workerActiveClaims,
    Bool.false_eq_true, ↓reduceIte]
  rw [if_pos (by decide)]; rfl

/-- Forward-stepping lemma for `setStructMember "taskClaimedAt" keyExpr "__solidity_value" valExpr`. -/
theorem fwd_setTaskClaimedAt_wb {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {keyExpr valExpr : Expr} {k v : Nat} {rest : List Stmt}
    (hk : evalExpr oracle escrowFields (setWB s w b) keyExpr = some k)
    (hv : evalExpr oracle escrowFields (setWB s w b) valExpr = some v) :
    execStmtList oracle escrowFields (setWB s w b)
        (.setStructMember "taskClaimedAt" keyExpr "__solidity_value" valExpr :: rest) =
      execStmtList oracle escrowFields
        (setWB s
          (w.modifyPhysicalSlots [taskClaimedAtSlot oracle k]
            (fun cur => Uint256.ofNat (packedWordWrite cur.val v { offset := 0, width := 64 })))
          b)
        rest := by
  simp only [execStmtList, execStmt, hk, hv, findFieldWriteSlots_taskClaimedAt,
    findStructMembers_taskClaimedAt, findStructMember, List.find?, beq_self_eq_true,
    writeAddressKeyedMappingPackedWordFieldSlots, fieldIsTransient_taskClaimedAt,
    Bool.false_eq_true, ↓reduceIte]
  rw [if_pos (by decide)]; rfl

/-- Forward-stepping lemma for `setStructMember "_tasks" keyExpr "worker" valExpr`. -/
theorem fwd_setTaskWorker_wb {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {keyExpr valExpr : Expr} {k v : Nat} {rest : List Stmt}
    (hk : evalExpr oracle escrowFields (setWB s w b) keyExpr = some k)
    (hv : evalExpr oracle escrowFields (setWB s w b) valExpr = some v) :
    execStmtList oracle escrowFields (setWB s w b)
        (.setStructMember "_tasks" keyExpr "worker" valExpr :: rest) =
      execStmtList oracle escrowFields
        (setWB s
          (w.modifyPhysicalSlots [taskSlot oracle k 1]
            (fun cur => Uint256.ofNat (packedWordWrite cur.val v { offset := 0, width := 160 })))
          b)
        rest := by
  simp only [execStmtList, execStmt, hk, hv, findFieldWriteSlots_tasks, findStructMembers_tasks,
    findTaskMember_worker, writeAddressKeyedMappingPackedWordFieldSlots, fieldIsTransient_tasks,
    Bool.false_eq_true, ↓reduceIte]
  rw [if_pos (by decide)]; rfl

/-- Forward-stepping lemma for `setStructMember2 "reopenCooldownUntil" k1 k2 "__solidity_value" val`. -/
theorem fwd_setReopenCooldown_wb {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {k1Expr k2Expr valExpr : Expr} {k1 k2 v : Nat} {rest : List Stmt}
    (hk1 : evalExpr oracle escrowFields (setWB s w b) k1Expr = some k1)
    (hk2 : evalExpr oracle escrowFields (setWB s w b) k2Expr = some k2)
    (hv : evalExpr oracle escrowFields (setWB s w b) valExpr = some v) :
    execStmtList oracle escrowFields (setWB s w b)
        (.setStructMember2 "reopenCooldownUntil" k1Expr k2Expr "__solidity_value" valExpr :: rest) =
      execStmtList oracle escrowFields
        (setWB s
          (w.modifyPhysicalSlots [reopenCooldownSlot oracle k1 k2]
            (fun cur => Uint256.ofNat (packedWordWrite cur.val v { offset := 0, width := 64 })))
          b)
        rest := by
  simp only [execStmtList, execStmt, hk1, hk2, hv, findFieldWriteSlots_reopenCooldownUntil,
    findStructMembers_reopenCooldownUntil, findStructMember, List.find?, beq_self_eq_true,
    writeAddressKeyedMapping2PackedWordFieldSlots, fieldIsTransient_reopenCooldownUntil,
    Bool.false_eq_true, ↓reduceIte]
  rw [if_pos (by decide)]; rfl

/-- Forward-stepping lemma for the shared 8-statement conservation assertion
    `assert(payment + fee + remainder == escrow)` in `finalizeTask` and `defaultResolve`. -/
theorem fwd_assert_escrow_conservation_wb {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {escrow payment fee remainder : Nat} {rest : List Stmt}
    (he : lookupValue b "escrow" = escrow)
    (hp : lookupValue b "payment" = payment)
    (hf : lookupValue b "fee" = fee)
    (hr : lookupValue b "remainder" = remainder)
    (hesc_lt : escrow < 2 ^ 256)
    (hcons : payment + fee + remainder = escrow) :
    ∃ b',
      (∀ k, k ≠ "_verity_slice_tmp_8" → k ≠ "_verity_slice_tmp_9" →
            k ≠ "_verity_slice_tmp_10" → k ≠ "_verity_slice_tmp_11" →
            k ≠ "_verity_slice_tmp_12" → lookupValue b' k = lookupValue b k) ∧
      execStmtList oracle escrowFields (setWB s w b)
        ( .letVar "_verity_slice_tmp_8" (.literal 0) ::
          .ite (.lt (.add (.localVar "payment") (.localVar "fee")) (.localVar "payment"))
            [.panic .arithmeticOverflow]
            [.assignVar "_verity_slice_tmp_8" (.add (.localVar "payment") (.localVar "fee"))] ::
          .letVar "_verity_slice_tmp_9" (.localVar "_verity_slice_tmp_8") ::
          .letVar "_verity_slice_tmp_10" (.literal 0) ::
          .ite (.lt (.add (.localVar "_verity_slice_tmp_9") (.localVar "remainder")) (.localVar "_verity_slice_tmp_9"))
            [.panic .arithmeticOverflow]
            [.assignVar "_verity_slice_tmp_10" (.add (.localVar "_verity_slice_tmp_9") (.localVar "remainder"))] ::
          .letVar "_verity_slice_tmp_11" (.localVar "_verity_slice_tmp_10") ::
          .letVar "_verity_slice_tmp_12" (.eq (.localVar "_verity_slice_tmp_11") (.localVar "escrow")) ::
          .ite (.localVar "_verity_slice_tmp_12") [] [.panicCode (.literal 1)] ::
          rest ) =
      execStmtList oracle escrowFields (setWB s w b') rest := by
  obtain ⟨b1, hb1_val, hb1_other, hs1⟩ := fwd_checked_add_wb (oracle := oracle) (s := s) (w := w) (b := b)
    (vA := "payment") (vB := "fee") (vOut := "_verity_slice_tmp_8") (vAlias := "_verity_slice_tmp_9")
    hp hf (by omega) (by decide) (by decide)
  have hrem1 : lookupValue b1 "remainder" = remainder := by rw [hb1_other _ (by decide) (by decide), hr]
  obtain ⟨b2, hb2_val, hb2_other, hs2⟩ := fwd_checked_add_wb (oracle := oracle) (s := s) (w := w) (b := b1)
    (vA := "_verity_slice_tmp_9") (vB := "remainder") (vOut := "_verity_slice_tmp_10") (vAlias := "_verity_slice_tmp_11")
    hb1_val hrem1 (by omega) (by decide) (by decide)
  have hesc2 : lookupValue b2 "escrow" = escrow := by
    rw [hb2_other _ (by decide) (by decide), hb1_other _ (by decide) (by decide), he]
  let b3 := bindValue b2 "_verity_slice_tmp_12" 1
  refine ⟨b3, fun k h8 h9 h10 h11 h12 => by
    rw [lookup_bind_other' _ _ _ _ (Ne.symm h12), hb2_other k h10 h11, hb1_other k h8 h9], ?_⟩
  rw [hs1, hs2]
  have heq : evalExpr oracle escrowFields (setWB s w b2)
      (.eq (.localVar "_verity_slice_tmp_11") (.localVar "escrow")) = some 1 := by
    rw [evalExpr_eq (evalExpr_localVar _ _ _ _) (evalExpr_localVar _ _ _ _)]
    simp only [setWB_bindings, hb2_val, hesc2, hcons, decide_true, boolWord, ↓reduceIte]
  rw [step_letVar heq]
  change execStmtList oracle escrowFields (setWB s w b3) _ = _
  rw [fwd_ite_empty_then_true (by simp only [evalExpr_localVar, setWB_bindings, b3, lookup_bind_same']) one_ne_zero]

/-! =========================================================================
    SECTION 3: Single-Transaction Protocol Liveness for EVERY Active Status
               (`Open`, `Claimed`, `Submitted`, `Approved`, `Verified`, `Disputed`)
    ========================================================================= -/

private theorem expireTask_body_eq :
    (escrowFn 35).body =
      [ .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty],
        .letVar "_verity_slice_tmp_0" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_0") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_1" (.structMember "_tasks" (.param "taskId") "state"),
        .ite (.lt (.localVar "_verity_slice_tmp_1") (.literal 9)) [] [.panicCode (.literal 33)],
        .letVar "stateAtExpiry" (.localVar "_verity_slice_tmp_1"),
        .letVar "_verity_slice_tmp_2" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 0)),
        .letVar "_verity_slice_tmp_3" (.localVar "_verity_slice_tmp_2"),
        .ite (.localVar "_verity_slice_tmp_2") [] [.assignVar "_verity_slice_tmp_3" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 1))],
        .letVar "_verity_slice_tmp_4" (.localVar "_verity_slice_tmp_3"),
        .ite (.localVar "_verity_slice_tmp_4")
          [.letVar "_verity_slice_tmp_5" (.le .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "deadline") (.literal u64Mask))),
           .ite (.localVar "_verity_slice_tmp_5") [.requireError (.literal 0) "DeadlineNotReached" []] []]
          [.letVar "_verity_slice_tmp_6" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 2)),
           .letVar "_verity_slice_tmp_7" (.localVar "_verity_slice_tmp_6"),
           .ite (.localVar "_verity_slice_tmp_6") [] [.assignVar "_verity_slice_tmp_7" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 7))],
           .letVar "_verity_slice_tmp_8" (.localVar "_verity_slice_tmp_7"),
           .ite (.localVar "_verity_slice_tmp_8")
             [.letVar "_verity_slice_tmp_9" (.bitAnd (.structMember "_tasks" (.param "taskId") "submittedAt") (.literal u64Mask)),
              .letVar "_verity_slice_tmp_10" (.bitAnd (.structMember "_tasks" (.param "taskId") "verificationTimeoutSecs") (.literal u32Mask)),
              .letVar "_verity_slice_tmp_11" (.literal 0),
              .ite (.lt (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10")) (.localVar "_verity_slice_tmp_9"))
                [.panic .arithmeticOverflow]
                [.assignVar "_verity_slice_tmp_11" (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10"))],
              .letVar "_verity_slice_tmp_12" (.localVar "_verity_slice_tmp_11"),
              .letVar "_verity_slice_tmp_13" (.le .blockTimestamp (.localVar "_verity_slice_tmp_12")),
              .ite (.localVar "_verity_slice_tmp_13") [.requireError (.literal 0) "DeadlineNotReached" []] []]
             [.requireError (.literal 0) "InvalidStatus" []]],
        .letVar "escrow" (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)),
        .letVar "_verity_slice_tmp_14" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "paymentWei") (.literal u128Mask)) (.literal 0)),
        .letVar "_verity_slice_tmp_15" (.localVar "_verity_slice_tmp_14"),
        .ite (.localVar "_verity_slice_tmp_14") [.assignVar "_verity_slice_tmp_15" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "feeWei") (.literal u128Mask)) (.literal 0))] [],
        .letVar "_verity_slice_tmp_16" (.localVar "_verity_slice_tmp_15"),
        .ite (.localVar "_verity_slice_tmp_16") [] [.panicCode (.literal 1)],
        .letVar "_verity_slice_tmp_17" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 1)),
        .ite (.localVar "_verity_slice_tmp_17")
          [.letVar "_verity_slice_tmp_18" (.bitAnd (.structMember "_tasks" (.param "taskId") "worker") (.literal addrMask)),
           .letVar "activeClaims" (.structMember "workerActiveClaims" (.localVar "_verity_slice_tmp_18") "__solidity_value"),
           .letVar "_verity_slice_tmp_19" (.gt (.bitAnd (.localVar "activeClaims") (.literal 255)) (.literal 0)),
           .ite (.localVar "_verity_slice_tmp_19")
             [.letVar "_verity_slice_tmp_21" (.bitAnd (.localVar "activeClaims") (.literal 255)),
              .letVar "_verity_slice_tmp_22" (.literal 0),
              .ite (.lt (.localVar "_verity_slice_tmp_21") (.literal 1)) [.panic .arithmeticOverflow]
                [.assignVar "_verity_slice_tmp_22" (.sub (.localVar "_verity_slice_tmp_21") (.literal 1))],
              .letVar "_verity_slice_tmp_23" (.localVar "_verity_slice_tmp_22"),
              .letVar "_verity_slice_tmp_24" (.localVar "_verity_slice_tmp_23"),
              .letVar "_verity_slice_tmp_20" (.bitAnd (.structMember "_tasks" (.param "taskId") "worker") (.literal addrMask)),
              .setStructMember "workerActiveClaims" (.localVar "_verity_slice_tmp_20") "__solidity_value" (.bitAnd (.localVar "_verity_slice_tmp_24") (.literal 255))] [],
           .letVar "_verity_slice_tmp_25" (.literal 0),
           .setStructMember "taskClaimedAt" (.param "taskId") "__solidity_value" (.bitAnd (.localVar "_verity_slice_tmp_25") (.literal u64Mask))] [],
        .setStructMember "_tasks" (.param "taskId") "state" (.literal 6),
        .letVar "_verity_slice_tmp_26" (.structMember "_tasks" (.param "taskId") "client"),
        .letVar "_verity_slice_tmp_28" (.localVar "escrow"),
        .letVar "_verity_slice_tmp_27" (.bitAnd (.localVar "_verity_slice_tmp_26") (.literal addrMask)),
        .letVar "_verity_slice_tmp_29" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_27") "__solidity_value"),
        .letVar "_verity_slice_tmp_30" (.literal 0),
        .ite (.lt (.add (.localVar "_verity_slice_tmp_29") (.localVar "_verity_slice_tmp_28")) (.localVar "_verity_slice_tmp_29"))
          [.panic .arithmeticOverflow]
          [.assignVar "_verity_slice_tmp_30" (.add (.localVar "_verity_slice_tmp_29") (.localVar "_verity_slice_tmp_28"))],
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_27") "__solidity_value" (.localVar "_verity_slice_tmp_30"),
        .letVar "_verity_slice_tmp_31" (.bitAnd (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 255)),
        .emit "TaskExpired" [.param "taskId", .localVar "_verity_slice_tmp_31"],
        .stop ] := rfl

/-- Unified permissionless `expireTask(taskId)` (`escrowFn 35`) Liveness Theorem covering ALL
    FOUR pre-verification active states `{Open (0), Claimed (1), Submitted (2), Approved (7)}`,
    for ANY caller (`before.sender`) and ANY pause status (`_paused ∈ {0, 1}`):
    - Guaranteed to succeed (`∃ res, executeBody ... = .ok res ∧ res.success = true`)
    - Transitions `tid` to terminal `Resolved (6)` (zero active escrow, zero active bond)
    - Credits 100% of `escrowWei` into `withdrawable[client]` while preserving all other
      addresses, all other tasks, `reentrancyLockVal`, `selfBalance`, and `SolvencyInvariant`! -/
theorem expireTask_live_core (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hlive : EscrowLivenessState oracle before (lookupValue bindings "taskId"))
    (hclean : wordNormalize (before.calldata.getD 0 0) < 2 ^ 64)
    (hstate_and_time :
      ((taskState oracle before (lookupValue bindings "taskId") = 0 ∨
        taskState oracle before (lookupValue bindings "taskId") = 1) ∧
       taskDeadline oracle before (lookupValue bindings "taskId") < before.blockTimestamp.val) ∨
      ((taskState oracle before (lookupValue bindings "taskId") = 2 ∨
        taskState oracle before (lookupValue bindings "taskId") = 7) ∧
       taskSubmittedAt oracle before (lookupValue bindings "taskId") +
         taskVerificationTimeoutSecs oracle before (lookupValue bindings "taskId") <
         before.blockTimestamp.val)) :
    let tid := lookupValue bindings "taskId"
    let client := taskClient oracle before tid
    let escrow := taskEscrow oracle before tid
    ∃ res : FrameResult,
      executeBody oracle escrowFields before bindings (escrowFn 35).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok res ∧
      res.success = true ∧
      taskState oracle res.world tid = 6 ∧
      withdrawableVal oracle res.world client = withdrawableVal oracle before client + escrow ∧
      (∀ a, a < 2 ^ 160 → a ≠ client →
        withdrawableVal oracle res.world a = withdrawableVal oracle before a) ∧
      (∀ id, id < 2 ^ 64 → id ≠ tid →
        taskState oracle res.world id = taskState oracle before id) ∧
      (∀ id, id < 2 ^ 64 → taskClient oracle res.world id = taskClient oracle before id) ∧
      (∀ id, id < 2 ^ 64 → taskEscrow oracle res.world id = taskEscrow oracle before id) ∧
      (∀ id, id < 2 ^ 64 → taskBond oracle res.world id = taskBond oracle before id) ∧
      nextTaskIdVal res.world = nextTaskIdVal before ∧
      res.world.selfBalance = before.selfBalance ∧
      res.world.thisAddress = before.thisAddress ∧
      reentrancyLockVal res.world = reentrancyLockVal before ∧
      totalWithdrawable oracle res.world = totalWithdrawable oracle before + escrow ∧
      totalActiveEscrow oracle res.world + escrow = totalActiveEscrow oracle before ∧
      totalActiveBond oracle res.world = totalActiveBond oracle before ∧
      SolvencyInvariant oracle res.world := by
  intro tid client escrow
  have htid64 : tid < 2 ^ 64 := hlive.task_wf.tid_lt
  have hc_ne0 : client ≠ 0 := hlive.task_wf.client_ne0
  let st := taskState oracle before tid
  have hst_cases : st = 0 ∨ st = 1 ∨ st = 2 ∨ st = 7 := by
    rcases hstate_and_time with ⟨h | h, _⟩ | ⟨h | h, _⟩
    · exact Or.inl h
    · exact Or.inr (Or.inl h)
    · exact Or.inr (Or.inr (Or.inl h))
    · exact Or.inr (Or.inr (Or.inr h))
  have hst9 : st < 9 := by rcases hst_cases with h | h | h | h <;> omega
  have hpf0 : taskPayment oracle before tid = 0 ∧ taskFee oracle before tid = 0 :=
    hlive.task_wf.pre_verify_zero hst_cases
  have hcli_lt : client < 2 ^ 160 := taskClient_lt oracle before tid
  have hesc_lt : escrow < 2 ^ 128 := taskEscrow_lt oracle before tid
  have htae : taskActiveEscrow oracle before tid = escrow := by
    have ha : isActiveEscrowState (taskState oracle before tid) = true := hlive.task_wf.active_state
    simp only [taskActiveEscrow, ha, ↓reduceIte]; rfl
  have htab : taskActiveBond oracle before tid = 0 := by
    have hne5 : taskState oracle before tid ≠ 5 := by rcases hst_cases with h | h | h | h <;> omega
    simp only [taskActiveBond, beq_false_of_ne hne5]; rfl
  have hovf_cli : withdrawableVal oracle before client + escrow < 2 ^ 256 := by
    have h := solvency_credit_no_overflow hlive.solvent htid64 hc_ne0 hcli_lt
    rw [htae, htab] at h; omega
  -- Begin deterministic forward execution
  let w0 := beginTransaction before
  let s0 := initDenoteState w0 bindings byteCalls immutables
  have hsto0 : ∀ sl, w0.storage sl = before.storage sl := fun _ => rfl
  have hbal0 : w0.selfBalance = before.selfBalance := rfl
  have hts0 : w0.blockTimestamp = before.blockTimestamp := rfl
  have hcd0 : w0.calldata = before.calldata := rfl
  have hsol0 : SolvencyStateEq oracle before w0 := SolvencyStateEq.of_storage_eq hbal0 hsto0
  -- Execute prefix up to statement 11 (after deadline/timeout checks)
  have hprefix : ∃ bA,
      lookupValue bA "taskId" = tid ∧
      lookupValue bA "stateAtExpiry" = st ∧
      execStmtList oracle escrowFields (setWB s0 w0 bindings) (escrowFn 35).body =
        execStmtList oracle escrowFields (setWB s0 w0 bA) ((escrowFn 35).body.drop 11) := by
    have hsplit : (escrowFn 35).body = (escrowFn 35).body.take 11 ++ (escrowFn 35).body.drop 11 :=
      (List.take_append_drop 11 _).symm
    have htake : (escrowFn 35).body.take 11 =
      [ .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty],
        .letVar "_verity_slice_tmp_0" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_0") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_1" (.structMember "_tasks" (.param "taskId") "state"),
        .ite (.lt (.localVar "_verity_slice_tmp_1") (.literal 9)) [] [.panicCode (.literal 33)],
        .letVar "stateAtExpiry" (.localVar "_verity_slice_tmp_1"),
        .letVar "_verity_slice_tmp_2" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 0)),
        .letVar "_verity_slice_tmp_3" (.localVar "_verity_slice_tmp_2"),
        .ite (.localVar "_verity_slice_tmp_2") [] [.assignVar "_verity_slice_tmp_3" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 1))],
        .letVar "_verity_slice_tmp_4" (.localVar "_verity_slice_tmp_3"),
        .ite (.localVar "_verity_slice_tmp_4")
          [.letVar "_verity_slice_tmp_5" (.le .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "deadline") (.literal u64Mask))),
           .ite (.localVar "_verity_slice_tmp_5") [.requireError (.literal 0) "DeadlineNotReached" []] []]
          [.letVar "_verity_slice_tmp_6" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 2)),
           .letVar "_verity_slice_tmp_7" (.localVar "_verity_slice_tmp_6"),
           .ite (.localVar "_verity_slice_tmp_6") [] [.assignVar "_verity_slice_tmp_7" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 7))],
           .letVar "_verity_slice_tmp_8" (.localVar "_verity_slice_tmp_7"),
           .ite (.localVar "_verity_slice_tmp_8")
             [.letVar "_verity_slice_tmp_9" (.bitAnd (.structMember "_tasks" (.param "taskId") "submittedAt") (.literal u64Mask)),
              .letVar "_verity_slice_tmp_10" (.bitAnd (.structMember "_tasks" (.param "taskId") "verificationTimeoutSecs") (.literal u32Mask)),
              .letVar "_verity_slice_tmp_11" (.literal 0),
              .ite (.lt (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10")) (.localVar "_verity_slice_tmp_9"))
                [.panic .arithmeticOverflow]
                [.assignVar "_verity_slice_tmp_11" (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10"))],
              .letVar "_verity_slice_tmp_12" (.localVar "_verity_slice_tmp_11"),
              .letVar "_verity_slice_tmp_13" (.le .blockTimestamp (.localVar "_verity_slice_tmp_12")),
              .ite (.localVar "_verity_slice_tmp_13") [.requireError (.literal 0) "DeadlineNotReached" []] []]
             [.requireError (.literal 0) "InvalidStatus" []]] ] := rfl
    -- Step [0..5]
    let b1 := bindValue bindings "_verity_slice_tmp_0" 0
    let b2 := bindValue b1 "_verity_slice_tmp_1" st
    let b3 := bindValue b2 "stateAtExpiry" st
    have htid3 : lookupValue b3 "taskId" = tid := by
      simp only [b3, b2, b1, lookup_bind_ite, String.reduceEq, ↓reduceIte]; rfl
    have hst3 : lookupValue b3 "stateAtExpiry" = st := lookup_bind_same' _ _ _
    have h0to5 :
        execStmtList oracle escrowFields (setWB s0 w0 bindings) (escrowFn 35).body =
        execStmtList oracle escrowFields (setWB s0 w0 b3)
          (.letVar "_verity_slice_tmp_2" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 0)) ::
           .letVar "_verity_slice_tmp_3" (.localVar "_verity_slice_tmp_2") ::
           .ite (.localVar "_verity_slice_tmp_2") [] [.assignVar "_verity_slice_tmp_3" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 1))] ::
           .letVar "_verity_slice_tmp_4" (.localVar "_verity_slice_tmp_3") ::
           .ite (.localVar "_verity_slice_tmp_4")
             [.letVar "_verity_slice_tmp_5" (.le .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "deadline") (.literal u64Mask))),
              .ite (.localVar "_verity_slice_tmp_5") [.requireError (.literal 0) "DeadlineNotReached" []] []]
             [.letVar "_verity_slice_tmp_6" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 2)),
              .letVar "_verity_slice_tmp_7" (.localVar "_verity_slice_tmp_6"),
              .ite (.localVar "_verity_slice_tmp_6") [] [.assignVar "_verity_slice_tmp_7" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 7))],
              .letVar "_verity_slice_tmp_8" (.localVar "_verity_slice_tmp_7"),
              .ite (.localVar "_verity_slice_tmp_8")
                [.letVar "_verity_slice_tmp_9" (.bitAnd (.structMember "_tasks" (.param "taskId") "submittedAt") (.literal u64Mask)),
                 .letVar "_verity_slice_tmp_10" (.bitAnd (.structMember "_tasks" (.param "taskId") "verificationTimeoutSecs") (.literal u32Mask)),
                 .letVar "_verity_slice_tmp_11" (.literal 0),
                 .ite (.lt (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10")) (.localVar "_verity_slice_tmp_9"))
                   [.panic .arithmeticOverflow]
                   [.assignVar "_verity_slice_tmp_11" (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10"))],
                 .letVar "_verity_slice_tmp_12" (.localVar "_verity_slice_tmp_11"),
                 .letVar "_verity_slice_tmp_13" (.le .blockTimestamp (.localVar "_verity_slice_tmp_12")),
                 .ite (.localVar "_verity_slice_tmp_13") [.requireError (.literal 0) "DeadlineNotReached" []] []]
                [.requireError (.literal 0) "InvalidStatus" []]] ::
           (escrowFn 35).body.drop 11) := by
      rw [hsplit, htake]; simp only [List.cons_append, List.nil_append]
      rw [fwd_abi_guard_pass (idx := 0) (bound := 18446744073709551616) (by decide) (by decide)
        (by rw [setWB_world, hcd0]; exact hclean)]
      have hev0 : evalExpr oracle escrowFields (setWB s0 w0 bindings)
          (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)) = some 0 := by
        rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_structMember_tasks_client oracle _ _ tid rfl)
          (evalExpr_literal_lt _ _ _ (by decide))) (evalExpr_literal_lt _ _ _ (by decide))]
        simp only [setWB_world, show taskClient oracle w0 tid = client from rfl,
          bitAnd_addrMask_eq hcli_lt, decide_eq_false hc_ne0,
          boolWord, Bool.false_eq_true, ↓reduceIte]
      rw [step_letVar hev0]
      change execStmtList oracle escrowFields (setWB s0 w0 b1) _ = _
      rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b1, lookup_bind_same'])]
      have hev1 : evalExpr oracle escrowFields (setWB s0 w0 b1)
          (.structMember "_tasks" (.param "taskId") "state") = some st := by
        rw [evalExpr_structMember_tasks_state oracle _ _ tid
          (by simp only [evalExpr_param, setWB_bindings, b1, lookup_bind_ite, String.reduceEq, ↓reduceIte]; rfl)]
        rfl
      rw [step_letVar hev1]
      change execStmtList oracle escrowFields (setWB s0 w0 b2) _ = _
      have hlt9 : evalExpr oracle escrowFields (setWB s0 w0 b2)
          (.lt (.localVar "_verity_slice_tmp_1") (.literal 9)) = some 1 := by
        rw [evalExpr_lt (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
        simp only [setWB_bindings, b2, lookup_bind_same', decide_eq_true hst9, boolWord, ↓reduceIte]
      rw [fwd_ite_empty_then_true hlt9 one_ne_zero]
      rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b2)
        (.localVar "_verity_slice_tmp_1") = some st by simp only [evalExpr_localVar, setWB_bindings, b2, lookup_bind_same'])]
      rfl
    rw [h0to5]
    have hstm : (Uint256.and (Uint256.ofNat st) (Uint256.ofNat 255)).val = st :=
      bitAnd_u8Mask_eq (show st < 2 ^ 8 by omega)
    rcases hstate_and_time with ⟨hst01, hdl_lt⟩ | ⟨hst27, hto_lt⟩
    · -- Case st ∈ {0, 1}: deadline check passes!
      change st = 0 ∨ st = 1 at hst01
      change taskDeadline oracle before tid < before.blockTimestamp.val at hdl_lt
      have hb6 : ∃ b6, lookupValue b6 "taskId" = tid ∧ lookupValue b6 "stateAtExpiry" = st ∧
          lookupValue b6 "_verity_slice_tmp_4" = 1 ∧
          execStmtList oracle escrowFields (setWB s0 w0 b3)
            (.letVar "_verity_slice_tmp_2" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 0)) ::
             .letVar "_verity_slice_tmp_3" (.localVar "_verity_slice_tmp_2") ::
             .ite (.localVar "_verity_slice_tmp_2") [] [.assignVar "_verity_slice_tmp_3" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 1))] ::
             .letVar "_verity_slice_tmp_4" (.localVar "_verity_slice_tmp_3") ::
             .ite (.localVar "_verity_slice_tmp_4")
               [.letVar "_verity_slice_tmp_5" (.le .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "deadline") (.literal u64Mask))),
                .ite (.localVar "_verity_slice_tmp_5") [.requireError (.literal 0) "DeadlineNotReached" []] []]
               [.letVar "_verity_slice_tmp_6" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 2)),
                .letVar "_verity_slice_tmp_7" (.localVar "_verity_slice_tmp_6"),
                .ite (.localVar "_verity_slice_tmp_6") [] [.assignVar "_verity_slice_tmp_7" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 7))],
                .letVar "_verity_slice_tmp_8" (.localVar "_verity_slice_tmp_7"),
                .ite (.localVar "_verity_slice_tmp_8")
                  [.letVar "_verity_slice_tmp_9" (.bitAnd (.structMember "_tasks" (.param "taskId") "submittedAt") (.literal u64Mask)),
                   .letVar "_verity_slice_tmp_10" (.bitAnd (.structMember "_tasks" (.param "taskId") "verificationTimeoutSecs") (.literal u32Mask)),
                   .letVar "_verity_slice_tmp_11" (.literal 0),
                   .ite (.lt (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10")) (.localVar "_verity_slice_tmp_9"))
                     [.panic .arithmeticOverflow]
                     [.assignVar "_verity_slice_tmp_11" (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10"))],
                   .letVar "_verity_slice_tmp_12" (.localVar "_verity_slice_tmp_11"),
                   .letVar "_verity_slice_tmp_13" (.le .blockTimestamp (.localVar "_verity_slice_tmp_12")),
                   .ite (.localVar "_verity_slice_tmp_13") [.requireError (.literal 0) "DeadlineNotReached" []] []]
                  [.requireError (.literal 0) "InvalidStatus" []]] ::
             (escrowFn 35).body.drop 11) =
          execStmtList oracle escrowFields (setWB s0 w0 b6)
            (.ite (.localVar "_verity_slice_tmp_4")
               [.letVar "_verity_slice_tmp_5" (.le .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "deadline") (.literal u64Mask))),
                .ite (.localVar "_verity_slice_tmp_5") [.requireError (.literal 0) "DeadlineNotReached" []] []]
               [.letVar "_verity_slice_tmp_6" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 2)),
                .letVar "_verity_slice_tmp_7" (.localVar "_verity_slice_tmp_6"),
                .ite (.localVar "_verity_slice_tmp_6") [] [.assignVar "_verity_slice_tmp_7" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 7))],
                .letVar "_verity_slice_tmp_8" (.localVar "_verity_slice_tmp_7"),
                .ite (.localVar "_verity_slice_tmp_8")
                  [.letVar "_verity_slice_tmp_9" (.bitAnd (.structMember "_tasks" (.param "taskId") "submittedAt") (.literal u64Mask)),
                   .letVar "_verity_slice_tmp_10" (.bitAnd (.structMember "_tasks" (.param "taskId") "verificationTimeoutSecs") (.literal u32Mask)),
                   .letVar "_verity_slice_tmp_11" (.literal 0),
                   .ite (.lt (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10")) (.localVar "_verity_slice_tmp_9"))
                     [.panic .arithmeticOverflow]
                     [.assignVar "_verity_slice_tmp_11" (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10"))],
                   .letVar "_verity_slice_tmp_12" (.localVar "_verity_slice_tmp_11"),
                   .letVar "_verity_slice_tmp_13" (.le .blockTimestamp (.localVar "_verity_slice_tmp_12")),
                   .ite (.localVar "_verity_slice_tmp_13") [.requireError (.literal 0) "DeadlineNotReached" []] []]
                  [.requireError (.literal 0) "InvalidStatus" []]] ::
             (escrowFn 35).body.drop 11) := by
        rcases hst01 with hst0 | hst1
        · let b4 := bindValue b3 "_verity_slice_tmp_2" 1
          let b5 := bindValue b4 "_verity_slice_tmp_3" 1
          let b6 := bindValue b5 "_verity_slice_tmp_4" 1
          refine ⟨b6, ?_, ?_, lookup_bind_same' _ _ _, ?_⟩
          · simp only [b6, b5, b4, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid3]
          · simp only [b6, b5, b4, lookup_bind_ite, String.reduceEq, ↓reduceIte, hst3]
          · have hev2 : evalExpr oracle escrowFields (setWB s0 w0 b3)
                (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 0)) = some 1 := by
              rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
                (evalExpr_literal_lt _ _ _ (by decide))]
              simp only [setWB_bindings, hst3, hstm]; simp only [hst0, decide_true, boolWord, ↓reduceIte]
            rw [step_letVar hev2]; change execStmtList oracle escrowFields (setWB s0 w0 b4) _ = _
            rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b4) (.localVar "_verity_slice_tmp_2") = some 1 by
              simp only [evalExpr_localVar, setWB_bindings, b4, lookup_bind_same'])]
            change execStmtList oracle escrowFields (setWB s0 w0 b5) _ = _
            rw [fwd_ite_empty_then_true (by simp only [evalExpr_localVar, setWB_bindings, b5,
              lookup_bind_ite, String.reduceEq, ↓reduceIte, b4]) one_ne_zero]
            rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b5) (.localVar "_verity_slice_tmp_3") = some 1 by
              simp only [evalExpr_localVar, setWB_bindings, b5, lookup_bind_same'])]; rfl
        · let b4 := bindValue b3 "_verity_slice_tmp_2" 0
          let b5 := bindValue b4 "_verity_slice_tmp_3" 0
          let b5' := bindValue b5 "_verity_slice_tmp_3" 1
          let b6 := bindValue b5' "_verity_slice_tmp_4" 1
          refine ⟨b6, ?_, ?_, lookup_bind_same' _ _ _, ?_⟩
          · simp only [b6, b5', b5, b4, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid3]
          · simp only [b6, b5', b5, b4, lookup_bind_ite, String.reduceEq, ↓reduceIte, hst3]
          · have hev2 : evalExpr oracle escrowFields (setWB s0 w0 b3)
                (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 0)) = some 0 := by
              rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
                (evalExpr_literal_lt _ _ _ (by decide))]
              simp only [setWB_bindings, hst3, hstm]; simp only [hst1]; decide
            rw [step_letVar hev2]; change execStmtList oracle escrowFields (setWB s0 w0 b4) _ = _
            rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b4) (.localVar "_verity_slice_tmp_2") = some 0 by
              simp only [evalExpr_localVar, setWB_bindings, b4, lookup_bind_same'])]
            change execStmtList oracle escrowFields (setWB s0 w0 b5) _ = _
            have hev3 : evalExpr oracle escrowFields (setWB s0 w0 b5)
                (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 1)) = some 1 := by
              rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
                (evalExpr_literal_lt _ _ _ (by decide))]
              simp only [setWB_bindings, b5, b4, lookup_bind_ite, String.reduceEq, ↓reduceIte, hst3, hstm]
              simp only [hst1, decide_true, boolWord, ↓reduceIte]
            rw [fwd_ite_false_seq (by simp only [evalExpr_localVar, setWB_bindings, b5,
              lookup_bind_ite, String.reduceEq, ↓reduceIte, b4])
              (by rw [step_assignVar hev3]; rfl)]
            change execStmtList oracle escrowFields (setWB s0 w0 b5') _ = _
            rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b5') (.localVar "_verity_slice_tmp_3") = some 1 by
              simp only [evalExpr_localVar, setWB_bindings, b5', lookup_bind_same'])]; rfl
      obtain ⟨b6, htid6, hst6, hv4, hstep6⟩ := hb6
      let b7 := bindValue b6 "_verity_slice_tmp_5" 0
      refine ⟨b7, by simp only [b7, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid6],
        by simp only [b7, lookup_bind_ite, String.reduceEq, ↓reduceIte, hst6], ?_⟩
      have hev5 : evalExpr oracle escrowFields (setWB s0 w0 b6)
          (.le .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "deadline") (.literal u64Mask))) = some 0 := by
        rw [evalExpr_le (evalExpr_blockTimestamp _ _ _)
          (evalExpr_bitAnd (evalExpr_structMember_tasks_deadline oracle _ _ tid (by simp [evalExpr_param, htid6]))
            (evalExpr_literal_lt _ _ _ (by decide)))]
        simp only [setWB_world, hts0, show taskDeadline oracle w0 tid = taskDeadline oracle before tid from rfl,
          bitAnd_u64Mask_eq (taskDeadline_lt oracle before tid),
          decide_eq_false (show ¬(before.blockTimestamp.val ≤ taskDeadline oracle before tid) by omega),
          boolWord, Bool.false_eq_true, ↓reduceIte]
      have hinner5 : execStmtList oracle escrowFields (setWB s0 w0 b6)
          [.letVar "_verity_slice_tmp_5" (.le .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "deadline") (.literal u64Mask))),
           .ite (.localVar "_verity_slice_tmp_5") [.requireError (.literal 0) "DeadlineNotReached" []] []] =
          .continue (setWB s0 w0 b7) := by
        rw [step_letVar hev5]
        change execStmtList oracle escrowFields (setWB s0 w0 b7) _ = _
        rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b7, lookup_bind_same'])]
        rfl
      rw [hstep6, fwd_ite_true_seq (by simp only [evalExpr_localVar, setWB_bindings, hv4]) one_ne_zero hinner5]
    · -- Case st ∈ {2, 7}: verification timeout check passes!
      change st = 2 ∨ st = 7 at hst27
      change taskSubmittedAt oracle before tid + taskVerificationTimeoutSecs oracle before tid < before.blockTimestamp.val at hto_lt
      have hne0 : st ≠ 0 := by rcases hst27 with h | h <;> omega
      have hne1 : st ≠ 1 := by rcases hst27 with h | h <;> omega
      let b4 := bindValue b3 "_verity_slice_tmp_2" 0
      let b5 := bindValue b4 "_verity_slice_tmp_3" 0
      let b5' := bindValue b5 "_verity_slice_tmp_3" 0
      let b6 := bindValue b5' "_verity_slice_tmp_4" 0
      have htid6 : lookupValue b6 "taskId" = tid := by
        simp only [b6, b5', b5, b4, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid3]
      have hst6 : lookupValue b6 "stateAtExpiry" = st := by
        simp only [b6, b5', b5, b4, lookup_bind_ite, String.reduceEq, ↓reduceIte, hst3]
      have hstep_b3_b6 :
          execStmtList oracle escrowFields (setWB s0 w0 b3)
            (.letVar "_verity_slice_tmp_2" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 0)) ::
             .letVar "_verity_slice_tmp_3" (.localVar "_verity_slice_tmp_2") ::
             .ite (.localVar "_verity_slice_tmp_2") [] [.assignVar "_verity_slice_tmp_3" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 1))] ::
             .letVar "_verity_slice_tmp_4" (.localVar "_verity_slice_tmp_3") ::
             .ite (.localVar "_verity_slice_tmp_4")
               [.letVar "_verity_slice_tmp_5" (.le .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "deadline") (.literal u64Mask))),
                .ite (.localVar "_verity_slice_tmp_5") [.requireError (.literal 0) "DeadlineNotReached" []] []]
               [.letVar "_verity_slice_tmp_6" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 2)),
                .letVar "_verity_slice_tmp_7" (.localVar "_verity_slice_tmp_6"),
                .ite (.localVar "_verity_slice_tmp_6") [] [.assignVar "_verity_slice_tmp_7" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 7))],
                .letVar "_verity_slice_tmp_8" (.localVar "_verity_slice_tmp_7"),
                .ite (.localVar "_verity_slice_tmp_8")
                  [.letVar "_verity_slice_tmp_9" (.bitAnd (.structMember "_tasks" (.param "taskId") "submittedAt") (.literal u64Mask)),
                   .letVar "_verity_slice_tmp_10" (.bitAnd (.structMember "_tasks" (.param "taskId") "verificationTimeoutSecs") (.literal u32Mask)),
                   .letVar "_verity_slice_tmp_11" (.literal 0),
                   .ite (.lt (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10")) (.localVar "_verity_slice_tmp_9"))
                     [.panic .arithmeticOverflow]
                     [.assignVar "_verity_slice_tmp_11" (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10"))],
                   .letVar "_verity_slice_tmp_12" (.localVar "_verity_slice_tmp_11"),
                   .letVar "_verity_slice_tmp_13" (.le .blockTimestamp (.localVar "_verity_slice_tmp_12")),
                   .ite (.localVar "_verity_slice_tmp_13") [.requireError (.literal 0) "DeadlineNotReached" []] []]
                  [.requireError (.literal 0) "InvalidStatus" []]] ::
             (escrowFn 35).body.drop 11) =
          execStmtList oracle escrowFields (setWB s0 w0 b6)
            (.ite (.localVar "_verity_slice_tmp_4")
               [.letVar "_verity_slice_tmp_5" (.le .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "deadline") (.literal u64Mask))),
                .ite (.localVar "_verity_slice_tmp_5") [.requireError (.literal 0) "DeadlineNotReached" []] []]
               [.letVar "_verity_slice_tmp_6" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 2)),
                .letVar "_verity_slice_tmp_7" (.localVar "_verity_slice_tmp_6"),
                .ite (.localVar "_verity_slice_tmp_6") [] [.assignVar "_verity_slice_tmp_7" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 7))],
                .letVar "_verity_slice_tmp_8" (.localVar "_verity_slice_tmp_7"),
                .ite (.localVar "_verity_slice_tmp_8")
                  [.letVar "_verity_slice_tmp_9" (.bitAnd (.structMember "_tasks" (.param "taskId") "submittedAt") (.literal u64Mask)),
                   .letVar "_verity_slice_tmp_10" (.bitAnd (.structMember "_tasks" (.param "taskId") "verificationTimeoutSecs") (.literal u32Mask)),
                   .letVar "_verity_slice_tmp_11" (.literal 0),
                   .ite (.lt (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10")) (.localVar "_verity_slice_tmp_9"))
                     [.panic .arithmeticOverflow]
                     [.assignVar "_verity_slice_tmp_11" (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10"))],
                   .letVar "_verity_slice_tmp_12" (.localVar "_verity_slice_tmp_11"),
                   .letVar "_verity_slice_tmp_13" (.le .blockTimestamp (.localVar "_verity_slice_tmp_12")),
                   .ite (.localVar "_verity_slice_tmp_13") [.requireError (.literal 0) "DeadlineNotReached" []] []]
                  [.requireError (.literal 0) "InvalidStatus" []]] ::
             (escrowFn 35).body.drop 11) := by
        have hev2 : evalExpr oracle escrowFields (setWB s0 w0 b3)
            (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 0)) = some 0 := by
          rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
            (evalExpr_literal_lt _ _ _ (by decide))]
          simp only [setWB_bindings, hst3, hstm, decide_eq_false hne0, boolWord, Bool.false_eq_true, ↓reduceIte]
        rw [step_letVar hev2]; change execStmtList oracle escrowFields (setWB s0 w0 b4) _ = _
        rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b4) (.localVar "_verity_slice_tmp_2") = some 0 by
          simp only [evalExpr_localVar, setWB_bindings, b4, lookup_bind_same'])]
        change execStmtList oracle escrowFields (setWB s0 w0 b5) _ = _
        have hev3 : evalExpr oracle escrowFields (setWB s0 w0 b5)
            (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 1)) = some 0 := by
          rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
            (evalExpr_literal_lt _ _ _ (by decide))]
          simp only [setWB_bindings, b5, b4, lookup_bind_ite, String.reduceEq, ↓reduceIte, hst3, hstm,
            decide_eq_false hne1, boolWord, Bool.false_eq_true, ↓reduceIte]
        rw [fwd_ite_false_seq (by simp only [evalExpr_localVar, setWB_bindings, b5,
          lookup_bind_ite, String.reduceEq, ↓reduceIte, b4])
          (by rw [step_assignVar hev3]; rfl)]
        change execStmtList oracle escrowFields (setWB s0 w0 b5') _ = _
        rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b5') (.localVar "_verity_slice_tmp_3") = some 0 by
          simp only [evalExpr_localVar, setWB_bindings, b5', lookup_bind_same'])]; rfl
      -- Now inside else-branch: check st == 2 || st == 7
      have hb9 : ∃ b9, lookupValue b9 "taskId" = tid ∧ lookupValue b9 "stateAtExpiry" = st ∧
          lookupValue b9 "_verity_slice_tmp_8" = 1 ∧
          execStmtList oracle escrowFields (setWB s0 w0 b6)
            [.letVar "_verity_slice_tmp_6" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 2)),
             .letVar "_verity_slice_tmp_7" (.localVar "_verity_slice_tmp_6"),
             .ite (.localVar "_verity_slice_tmp_6") [] [.assignVar "_verity_slice_tmp_7" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 7))],
             .letVar "_verity_slice_tmp_8" (.localVar "_verity_slice_tmp_7"),
             .ite (.localVar "_verity_slice_tmp_8")
               [.letVar "_verity_slice_tmp_9" (.bitAnd (.structMember "_tasks" (.param "taskId") "submittedAt") (.literal u64Mask)),
                .letVar "_verity_slice_tmp_10" (.bitAnd (.structMember "_tasks" (.param "taskId") "verificationTimeoutSecs") (.literal u32Mask)),
                .letVar "_verity_slice_tmp_11" (.literal 0),
                .ite (.lt (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10")) (.localVar "_verity_slice_tmp_9"))
                  [.panic .arithmeticOverflow]
                  [.assignVar "_verity_slice_tmp_11" (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10"))],
                .letVar "_verity_slice_tmp_12" (.localVar "_verity_slice_tmp_11"),
                .letVar "_verity_slice_tmp_13" (.le .blockTimestamp (.localVar "_verity_slice_tmp_12")),
                .ite (.localVar "_verity_slice_tmp_13") [.requireError (.literal 0) "DeadlineNotReached" []] []]
               [.requireError (.literal 0) "InvalidStatus" []]] =
          execStmtList oracle escrowFields (setWB s0 w0 b9)
            [.ite (.localVar "_verity_slice_tmp_8")
               [.letVar "_verity_slice_tmp_9" (.bitAnd (.structMember "_tasks" (.param "taskId") "submittedAt") (.literal u64Mask)),
                .letVar "_verity_slice_tmp_10" (.bitAnd (.structMember "_tasks" (.param "taskId") "verificationTimeoutSecs") (.literal u32Mask)),
                .letVar "_verity_slice_tmp_11" (.literal 0),
                .ite (.lt (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10")) (.localVar "_verity_slice_tmp_9"))
                  [.panic .arithmeticOverflow]
                  [.assignVar "_verity_slice_tmp_11" (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10"))],
                .letVar "_verity_slice_tmp_12" (.localVar "_verity_slice_tmp_11"),
                .letVar "_verity_slice_tmp_13" (.le .blockTimestamp (.localVar "_verity_slice_tmp_12")),
                .ite (.localVar "_verity_slice_tmp_13") [.requireError (.literal 0) "DeadlineNotReached" []] []]
               [.requireError (.literal 0) "InvalidStatus" []]] := by
        rcases hst27 with hst2 | hst7
        · let b7 := bindValue b6 "_verity_slice_tmp_6" 1
          let b8 := bindValue b7 "_verity_slice_tmp_7" 1
          let b9 := bindValue b8 "_verity_slice_tmp_8" 1
          refine ⟨b9, by simp only [b9, b8, b7, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid6],
            by simp only [b9, b8, b7, lookup_bind_ite, String.reduceEq, ↓reduceIte, hst6],
            lookup_bind_same' _ _ _, ?_⟩
          have hev6 : evalExpr oracle escrowFields (setWB s0 w0 b6)
              (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 2)) = some 1 := by
            rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
              (evalExpr_literal_lt _ _ _ (by decide))]
            simp only [setWB_bindings, hst6, hstm]; simp only [hst2, decide_true, boolWord, ↓reduceIte]
          rw [step_letVar hev6]; change execStmtList oracle escrowFields (setWB s0 w0 b7) _ = _
          rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b7) (.localVar "_verity_slice_tmp_6") = some 1 by
            simp only [evalExpr_localVar, setWB_bindings, b7, lookup_bind_same'])]
          change execStmtList oracle escrowFields (setWB s0 w0 b8) _ = _
          rw [fwd_ite_empty_then_true (by simp only [evalExpr_localVar, setWB_bindings, b8,
            lookup_bind_ite, String.reduceEq, ↓reduceIte, b7]) one_ne_zero]
          rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b8) (.localVar "_verity_slice_tmp_7") = some 1 by
            simp only [evalExpr_localVar, setWB_bindings, b8, lookup_bind_same'])]; rfl
        · let b7 := bindValue b6 "_verity_slice_tmp_6" 0
          let b8 := bindValue b7 "_verity_slice_tmp_7" 0
          let b8' := bindValue b8 "_verity_slice_tmp_7" 1
          let b9 := bindValue b8' "_verity_slice_tmp_8" 1
          refine ⟨b9, by simp only [b9, b8', b8, b7, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid6],
            by simp only [b9, b8', b8, b7, lookup_bind_ite, String.reduceEq, ↓reduceIte, hst6],
            lookup_bind_same' _ _ _, ?_⟩
          have hev6 : evalExpr oracle escrowFields (setWB s0 w0 b6)
              (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 2)) = some 0 := by
            rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
              (evalExpr_literal_lt _ _ _ (by decide))]
            simp only [setWB_bindings, hst6, hstm]; simp only [hst7]; decide
          rw [step_letVar hev6]; change execStmtList oracle escrowFields (setWB s0 w0 b7) _ = _
          rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b7) (.localVar "_verity_slice_tmp_6") = some 0 by
            simp only [evalExpr_localVar, setWB_bindings, b7, lookup_bind_same'])]
          change execStmtList oracle escrowFields (setWB s0 w0 b8) _ = _
          have hev7 : evalExpr oracle escrowFields (setWB s0 w0 b8)
              (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 7)) = some 1 := by
            rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
              (evalExpr_literal_lt _ _ _ (by decide))]
            simp only [setWB_bindings, b8, b7, lookup_bind_ite, String.reduceEq, ↓reduceIte, hst6, hstm]
            simp only [hst7, decide_true, boolWord, ↓reduceIte]
          rw [fwd_ite_false_seq (by simp only [evalExpr_localVar, setWB_bindings, b8,
            lookup_bind_ite, String.reduceEq, ↓reduceIte, b7])
            (by rw [step_assignVar hev7]; rfl)]
          change execStmtList oracle escrowFields (setWB s0 w0 b8') _ = _
          rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b8') (.localVar "_verity_slice_tmp_7") = some 1 by
            simp only [evalExpr_localVar, setWB_bindings, b8', lookup_bind_same'])]; rfl
      obtain ⟨b9, htid9, hst9_val, hv8, hstep9⟩ := hb9
      let subAt := taskSubmittedAt oracle before tid
      let vto := taskVerificationTimeoutSecs oracle before tid
      have hsub_lt : subAt < 2 ^ 64 := taskSubmittedAt_lt oracle before tid
      have hvto_lt : vto < 2 ^ 32 := taskVerificationTimeoutSecs_lt oracle before tid
      have hsum_to : subAt + vto < 2 ^ 256 := by omega
      let b10 := bindValue b9 "_verity_slice_tmp_9" subAt
      let b11 := bindValue b10 "_verity_slice_tmp_10" vto
      have h9_11 : lookupValue b11 "_verity_slice_tmp_9" = subAt := by
        simp only [b11, lookup_bind_ite, String.reduceEq, ↓reduceIte, b10]
      have h10_11 : lookupValue b11 "_verity_slice_tmp_10" = vto := lookup_bind_same' _ _ _
      obtain ⟨b12, hb12_val, hb12_other, hadd_step⟩ := fwd_checked_add_wb (oracle := oracle)
        (s := s0) (w := w0) (b := b11)
        (vA := "_verity_slice_tmp_9") (vB := "_verity_slice_tmp_10")
        (vOut := "_verity_slice_tmp_11") (vAlias := "_verity_slice_tmp_12")
        h9_11 h10_11 hsum_to (by decide) (by decide)
      let b13 := bindValue b12 "_verity_slice_tmp_13" 0
      refine ⟨b13,
        by simp only [b13, lookup_bind_ite, String.reduceEq, ↓reduceIte,
            hb12_other "taskId" (by decide) (by decide), b11, b10, htid9],
        by simp only [b13, lookup_bind_ite, String.reduceEq, ↓reduceIte,
            hb12_other "stateAtExpiry" (by decide) (by decide), b11, b10, hst9_val], ?_⟩
      have hev9 : evalExpr oracle escrowFields (setWB s0 w0 b9)
          (.bitAnd (.structMember "_tasks" (.param "taskId") "submittedAt") (.literal u64Mask)) = some subAt := by
        rw [evalExpr_bitAnd (evalExpr_structMember_tasks_submittedAt oracle _ _ tid (by simp [evalExpr_param, htid9]))
          (evalExpr_literal_lt _ _ _ (by decide))]
        simp only [setWB_world, show taskSubmittedAt oracle w0 tid = subAt from rfl, bitAnd_u64Mask_eq hsub_lt]
      have hev10 : evalExpr oracle escrowFields (setWB s0 w0 b10)
          (.bitAnd (.structMember "_tasks" (.param "taskId") "verificationTimeoutSecs") (.literal u32Mask)) = some vto := by
        rw [evalExpr_bitAnd (evalExpr_structMember_tasks_verificationTimeoutSecs oracle _ _ tid
          (by simp only [evalExpr_param, setWB_bindings, b10, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid9]))
          (evalExpr_literal_lt _ _ _ (by decide))]
        simp only [setWB_world, show taskVerificationTimeoutSecs oracle w0 tid = vto from rfl,
          bitAnd_u32Mask_eq hvto_lt]
      have hinner : execStmtList oracle escrowFields (setWB s0 w0 b9)
          [.letVar "_verity_slice_tmp_9" (.bitAnd (.structMember "_tasks" (.param "taskId") "submittedAt") (.literal u64Mask)),
           .letVar "_verity_slice_tmp_10" (.bitAnd (.structMember "_tasks" (.param "taskId") "verificationTimeoutSecs") (.literal u32Mask)),
           .letVar "_verity_slice_tmp_11" (.literal 0),
           .ite (.lt (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10")) (.localVar "_verity_slice_tmp_9"))
             [.panic .arithmeticOverflow]
             [.assignVar "_verity_slice_tmp_11" (.add (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_10"))],
           .letVar "_verity_slice_tmp_12" (.localVar "_verity_slice_tmp_11"),
           .letVar "_verity_slice_tmp_13" (.le .blockTimestamp (.localVar "_verity_slice_tmp_12")),
           .ite (.localVar "_verity_slice_tmp_13") [.requireError (.literal 0) "DeadlineNotReached" []] []] =
          .continue (setWB s0 w0 b13) := by
        rw [step_letVar hev9]; change execStmtList oracle escrowFields (setWB s0 w0 b10) _ = _
        rw [step_letVar hev10]; change execStmtList oracle escrowFields (setWB s0 w0 b11) _ = _
        rw [hadd_step]
        have hev13 : evalExpr oracle escrowFields (setWB s0 w0 b12)
            (.le .blockTimestamp (.localVar "_verity_slice_tmp_12")) = some 0 := by
          rw [evalExpr_le (evalExpr_blockTimestamp _ _ _) (evalExpr_localVar _ _ _ _)]
          simp only [setWB_world, setWB_bindings, hts0, hb12_val,
            decide_eq_false (show ¬(before.blockTimestamp.val ≤ subAt + vto) by omega),
            boolWord, Bool.false_eq_true, ↓reduceIte]
        rw [step_letVar hev13]; change execStmtList oracle escrowFields (setWB s0 w0 b13) _ = _
        rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b13, lookup_bind_same'])]
        rfl
      rw [hstep_b3_b6, fwd_ite_false_seq (by simp only [evalExpr_localVar, setWB_bindings, b6, lookup_bind_same'])
        (by rw [hstep9, fwd_ite_true_seq (by simp only [evalExpr_localVar, setWB_bindings, hv8]) one_ne_zero hinner]; rfl)]
  -- Now execute [11..29]: read escrow, assert pay==0 && fee==0, optional Claimed cleanup, set state:=6, credit client+=escrow, emit, stop!
  obtain ⟨bA, htidA, hstA, hpre_eq⟩ := hprefix
  have hdrop11 : (escrowFn 35).body.drop 11 =
      [ .letVar "escrow" (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)),
        .letVar "_verity_slice_tmp_14" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "paymentWei") (.literal u128Mask)) (.literal 0)),
        .letVar "_verity_slice_tmp_15" (.localVar "_verity_slice_tmp_14"),
        .ite (.localVar "_verity_slice_tmp_14") [.assignVar "_verity_slice_tmp_15" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "feeWei") (.literal u128Mask)) (.literal 0))] [],
        .letVar "_verity_slice_tmp_16" (.localVar "_verity_slice_tmp_15"),
        .ite (.localVar "_verity_slice_tmp_16") [] [.panicCode (.literal 1)],
        .letVar "_verity_slice_tmp_17" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 1)),
        .ite (.localVar "_verity_slice_tmp_17")
          [.letVar "_verity_slice_tmp_18" (.bitAnd (.structMember "_tasks" (.param "taskId") "worker") (.literal addrMask)),
           .letVar "activeClaims" (.structMember "workerActiveClaims" (.localVar "_verity_slice_tmp_18") "__solidity_value"),
           .letVar "_verity_slice_tmp_19" (.gt (.bitAnd (.localVar "activeClaims") (.literal 255)) (.literal 0)),
           .ite (.localVar "_verity_slice_tmp_19")
             [.letVar "_verity_slice_tmp_21" (.bitAnd (.localVar "activeClaims") (.literal 255)),
              .letVar "_verity_slice_tmp_22" (.literal 0),
              .ite (.lt (.localVar "_verity_slice_tmp_21") (.literal 1)) [.panic .arithmeticOverflow]
                [.assignVar "_verity_slice_tmp_22" (.sub (.localVar "_verity_slice_tmp_21") (.literal 1))],
              .letVar "_verity_slice_tmp_23" (.localVar "_verity_slice_tmp_22"),
              .letVar "_verity_slice_tmp_24" (.localVar "_verity_slice_tmp_23"),
              .letVar "_verity_slice_tmp_20" (.bitAnd (.structMember "_tasks" (.param "taskId") "worker") (.literal addrMask)),
              .setStructMember "workerActiveClaims" (.localVar "_verity_slice_tmp_20") "__solidity_value" (.bitAnd (.localVar "_verity_slice_tmp_24") (.literal 255))] [],
           .letVar "_verity_slice_tmp_25" (.literal 0),
           .setStructMember "taskClaimedAt" (.param "taskId") "__solidity_value" (.bitAnd (.localVar "_verity_slice_tmp_25") (.literal u64Mask))] [],
        .setStructMember "_tasks" (.param "taskId") "state" (.literal 6),
        .letVar "_verity_slice_tmp_26" (.structMember "_tasks" (.param "taskId") "client"),
        .letVar "_verity_slice_tmp_28" (.localVar "escrow"),
        .letVar "_verity_slice_tmp_27" (.bitAnd (.localVar "_verity_slice_tmp_26") (.literal addrMask)),
        .letVar "_verity_slice_tmp_29" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_27") "__solidity_value"),
        .letVar "_verity_slice_tmp_30" (.literal 0),
        .ite (.lt (.add (.localVar "_verity_slice_tmp_29") (.localVar "_verity_slice_tmp_28")) (.localVar "_verity_slice_tmp_29"))
          [.panic .arithmeticOverflow]
          [.assignVar "_verity_slice_tmp_30" (.add (.localVar "_verity_slice_tmp_29") (.localVar "_verity_slice_tmp_28"))],
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_27") "__solidity_value" (.localVar "_verity_slice_tmp_30"),
        .letVar "_verity_slice_tmp_31" (.bitAnd (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 255)),
        .emit "TaskExpired" [.param "taskId", .localVar "_verity_slice_tmp_31"],
        .stop ] := rfl
  -- Step [11..18] -> reaches (wPre, bPre) before `setStructMember "_tasks" ... "state" 6`
  have hmid : ∃ wPre bPre,
      SolvencyStateEq oracle w0 wPre ∧
      reentrancyLockVal wPre = reentrancyLockVal before ∧
      wPre.thisAddress = before.thisAddress ∧
      lookupValue bPre "taskId" = tid ∧
      lookupValue bPre "escrow" = escrow ∧
      lookupValue bPre "stateAtExpiry" = st ∧
      execStmtList oracle escrowFields (setWB s0 w0 bA) ((escrowFn 35).body.drop 11) =
        execStmtList oracle escrowFields (setWB s0 wPre bPre)
          [ .setStructMember "_tasks" (.param "taskId") "state" (.literal 6),
            .letVar "_verity_slice_tmp_26" (.structMember "_tasks" (.param "taskId") "client"),
            .letVar "_verity_slice_tmp_28" (.localVar "escrow"),
            .letVar "_verity_slice_tmp_27" (.bitAnd (.localVar "_verity_slice_tmp_26") (.literal addrMask)),
            .letVar "_verity_slice_tmp_29" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_27") "__solidity_value"),
            .letVar "_verity_slice_tmp_30" (.literal 0),
            .ite (.lt (.add (.localVar "_verity_slice_tmp_29") (.localVar "_verity_slice_tmp_28")) (.localVar "_verity_slice_tmp_29"))
              [.panic .arithmeticOverflow]
              [.assignVar "_verity_slice_tmp_30" (.add (.localVar "_verity_slice_tmp_29") (.localVar "_verity_slice_tmp_28"))],
            .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_27") "__solidity_value" (.localVar "_verity_slice_tmp_30"),
            .letVar "_verity_slice_tmp_31" (.bitAnd (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 255)),
            .emit "TaskExpired" [.param "taskId", .localVar "_verity_slice_tmp_31"],
            .stop ] := by
    let b1 := bindValue bA "escrow" escrow
    let b2 := bindValue b1 "_verity_slice_tmp_14" 1
    let b3 := bindValue b2 "_verity_slice_tmp_15" 1
    let b3' := bindValue b3 "_verity_slice_tmp_15" 1
    let b4 := bindValue b3' "_verity_slice_tmp_16" 1
    have htid4 : lookupValue b4 "taskId" = tid := by
      simp only [b4, b3', b3, b2, b1, lookup_bind_ite, String.reduceEq, ↓reduceIte, htidA]
    have hesc4 : lookupValue b4 "escrow" = escrow := by
      simp only [b4, b3', b3, b2, b1, lookup_bind_ite, String.reduceEq, ↓reduceIte]
    have hst4 : lookupValue b4 "stateAtExpiry" = st := by
      simp only [b4, b3', b3, b2, b1, lookup_bind_ite, String.reduceEq, ↓reduceIte, hstA]
    have hstep11_16 : ∀ tail,
        execStmtList oracle escrowFields (setWB s0 w0 bA)
          (.letVar "escrow" (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)) ::
           .letVar "_verity_slice_tmp_14" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "paymentWei") (.literal u128Mask)) (.literal 0)) ::
           .letVar "_verity_slice_tmp_15" (.localVar "_verity_slice_tmp_14") ::
           .ite (.localVar "_verity_slice_tmp_14") [.assignVar "_verity_slice_tmp_15" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "feeWei") (.literal u128Mask)) (.literal 0))] [] ::
           .letVar "_verity_slice_tmp_16" (.localVar "_verity_slice_tmp_15") ::
           .ite (.localVar "_verity_slice_tmp_16") [] [.panicCode (.literal 1)] :: tail) =
        execStmtList oracle escrowFields (setWB s0 w0 b4) tail := by
      intro tail
      have heve : evalExpr oracle escrowFields (setWB s0 w0 bA)
          (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)) = some escrow := by
        rw [evalExpr_bitAnd (evalExpr_structMember_tasks_escrowWei oracle _ _ tid (by simp [evalExpr_param, htidA]))
          (evalExpr_literal_lt _ _ _ (by decide))]
        simp only [setWB_world, show taskEscrow oracle w0 tid = escrow from rfl, bitAnd_u128Mask_eq hesc_lt]
      rw [step_letVar heve]; change execStmtList oracle escrowFields (setWB s0 w0 b1) _ = _
      have hevp : evalExpr oracle escrowFields (setWB s0 w0 b1)
          (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "paymentWei") (.literal u128Mask)) (.literal 0)) = some 1 := by
        rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_structMember_tasks_paymentWei oracle _ _ tid
          (by simp only [evalExpr_param, setWB_bindings, b1, lookup_bind_ite, String.reduceEq, ↓reduceIte, htidA]))
          (evalExpr_literal_lt _ _ _ (by decide))) (evalExpr_literal_lt _ _ _ (by decide))]
        simp only [setWB_world, show taskPayment oracle w0 tid = taskPayment oracle before tid from rfl, hpf0.1]
        decide
      rw [step_letVar hevp]; change execStmtList oracle escrowFields (setWB s0 w0 b2) _ = _
      rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b2) (.localVar "_verity_slice_tmp_14") = some 1 by
        simp only [evalExpr_localVar, setWB_bindings, b2, lookup_bind_same'])]
      change execStmtList oracle escrowFields (setWB s0 w0 b3) _ = _
      have hevf : evalExpr oracle escrowFields (setWB s0 w0 b3)
          (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "feeWei") (.literal u128Mask)) (.literal 0)) = some 1 := by
        rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_structMember_tasks_feeWei oracle _ _ tid
          (by simp only [evalExpr_param, setWB_bindings, b3, b2, b1, lookup_bind_ite, String.reduceEq, ↓reduceIte, htidA]))
          (evalExpr_literal_lt _ _ _ (by decide))) (evalExpr_literal_lt _ _ _ (by decide))]
        simp only [setWB_world, show taskFee oracle w0 tid = taskFee oracle before tid from rfl, hpf0.2]
        decide
      rw [fwd_ite_true_seq (by simp only [evalExpr_localVar, setWB_bindings, b3,
        lookup_bind_ite, String.reduceEq, ↓reduceIte, b2]) one_ne_zero
        (by rw [step_assignVar hevf]; rfl)]
      change execStmtList oracle escrowFields (setWB s0 w0 b3') _ = _
      rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b3') (.localVar "_verity_slice_tmp_15") = some 1 by
        simp only [evalExpr_localVar, setWB_bindings, b3', lookup_bind_same'])]
      change execStmtList oracle escrowFields (setWB s0 w0 b4) _ = _
      rw [fwd_ite_empty_then_true (by simp only [evalExpr_localVar, setWB_bindings, b4, lookup_bind_same']) one_ne_zero]
    have hstm : (Uint256.and (Uint256.ofNat st) (Uint256.ofNat 255)).val = st :=
      bitAnd_u8Mask_eq (show st < 2 ^ 8 by omega)
    by_cases hst1 : st = 1
    · -- State = Claimed (1): step auxiliary cleanup (workerActiveClaims + taskClaimedAt)
      let b5 := bindValue b4 "_verity_slice_tmp_17" 1
      let wkr := taskWorker oracle before tid
      have hwkr_lt : wkr < 2 ^ 160 := taskWorker_lt oracle before tid
      let ac := workerActiveClaimsVal oracle before wkr
      have hac_lt : ac < 2 ^ 8 := workerActiveClaimsVal_lt oracle before wkr
      let b6 := bindValue b5 "_verity_slice_tmp_18" wkr
      let b7 := bindValue b6 "activeClaims" ac
      let wAfterClaims :=
        if ac > 0 then
          w0.modifyPhysicalSlots [workerActiveClaimsSlot oracle wkr]
            (fun cur => Uint256.ofNat (packedWordWrite cur.val (ac - 1) { offset := 0, width := 8 }))
        else w0
      let wPre := wAfterClaims.modifyPhysicalSlots [taskClaimedAtSlot oracle tid]
        (fun cur => Uint256.ofNat (packedWordWrite cur.val 0 { offset := 0, width := 64 }))
      have haux_pres : ∀ s, (s = 5 ∨ s = rawReentrancyLockSlot ∨ (∃ a, s = withdrawableSlot oracle a) ∨
          (∃ id off, off < 12 ∧ s = taskSlot oracle id off)) → wPre.storage s = w0.storage s := by
        intro s hs
        have hne13 : taskClaimedAtSlot oracle tid ≠ s := by
          rcases hs with rfl | rfl | ⟨a, rfl⟩ | ⟨id, off, hoff, rfl⟩
          · exact hcol.aux1_ne_scalar 13 tid 5 (by simp [isAuxMap1Base]) (by simp [isScalarSlot])
          · exact hcol.aux1_ne_scalar 13 tid rawReentrancyLockSlot (by simp [isAuxMap1Base]) (by simp [isScalarSlot])
          · exact hcol.aux1_ne_withdrawable 13 tid a (by simp [isAuxMap1Base])
          · exact hcol.aux1_ne_task 13 tid id off (by simp [isAuxMap1Base]) hoff
        have hne12 : workerActiveClaimsSlot oracle wkr ≠ s := by
          rcases hs with rfl | rfl | ⟨a, rfl⟩ | ⟨id, off, hoff, rfl⟩
          · exact hcol.aux1_ne_scalar 12 wkr 5 (by simp [isAuxMap1Base]) (by simp [isScalarSlot])
          · exact hcol.aux1_ne_scalar 12 wkr rawReentrancyLockSlot (by simp [isAuxMap1Base]) (by simp [isScalarSlot])
          · exact hcol.aux1_ne_withdrawable 12 wkr a (by simp [isAuxMap1Base])
          · exact hcol.aux1_ne_task 12 wkr id off (by simp [isAuxMap1Base]) hoff
        simp only [wPre, modifySlot_other _ _ _ _ hne13]
        dsimp only [wAfterClaims]
        split
        · exact modifySlot_other _ _ _ _ hne12
        · rfl
      have hsol_pre : SolvencyStateEq oracle w0 wPre :=
        ⟨by simp only [wPre, wAfterClaims]; split <;> rfl,
         by simp only [nextTaskIdVal, haux_pres 5 (Or.inl rfl)],
         fun a _ => by simp only [withdrawableVal, haux_pres _ (Or.inr (Or.inr (Or.inl ⟨a, rfl⟩)))],
         fun id _ => by simp only [taskClient, haux_pres _ (Or.inr (Or.inr (Or.inr ⟨id, 0, by decide, rfl⟩)))],
         fun id _ => by simp only [taskState, haux_pres _ (Or.inr (Or.inr (Or.inr ⟨id, 1, by decide, rfl⟩)))],
         fun id _ => by simp only [taskEscrow, haux_pres _ (Or.inr (Or.inr (Or.inr ⟨id, 2, by decide, rfl⟩)))],
         fun id _ => by simp only [taskBond, haux_pres _ (Or.inr (Or.inr (Or.inr ⟨id, 11, by decide, rfl⟩)))]⟩
      have hlock_pre : reentrancyLockVal wPre = reentrancyLockVal before := by
        simp only [reentrancyLockVal, haux_pres rawReentrancyLockSlot (Or.inr (Or.inl rfl))]; rfl
      -- Construct exact post-cleanup bindings bPre
      have hcleanup : ∃ bPre,
          lookupValue bPre "taskId" = tid ∧
          lookupValue bPre "escrow" = escrow ∧
          lookupValue bPre "stateAtExpiry" = st ∧
          execStmtList oracle escrowFields (setWB s0 w0 b5)
            [.letVar "_verity_slice_tmp_18" (.bitAnd (.structMember "_tasks" (.param "taskId") "worker") (.literal addrMask)),
             .letVar "activeClaims" (.structMember "workerActiveClaims" (.localVar "_verity_slice_tmp_18") "__solidity_value"),
             .letVar "_verity_slice_tmp_19" (.gt (.bitAnd (.localVar "activeClaims") (.literal 255)) (.literal 0)),
             .ite (.localVar "_verity_slice_tmp_19")
               [.letVar "_verity_slice_tmp_21" (.bitAnd (.localVar "activeClaims") (.literal 255)),
                .letVar "_verity_slice_tmp_22" (.literal 0),
                .ite (.lt (.localVar "_verity_slice_tmp_21") (.literal 1)) [.panic .arithmeticOverflow]
                  [.assignVar "_verity_slice_tmp_22" (.sub (.localVar "_verity_slice_tmp_21") (.literal 1))],
                .letVar "_verity_slice_tmp_23" (.localVar "_verity_slice_tmp_22"),
                .letVar "_verity_slice_tmp_24" (.localVar "_verity_slice_tmp_23"),
                .letVar "_verity_slice_tmp_20" (.bitAnd (.structMember "_tasks" (.param "taskId") "worker") (.literal addrMask)),
                .setStructMember "workerActiveClaims" (.localVar "_verity_slice_tmp_20") "__solidity_value" (.bitAnd (.localVar "_verity_slice_tmp_24") (.literal 255))] [],
             .letVar "_verity_slice_tmp_25" (.literal 0),
             .setStructMember "taskClaimedAt" (.param "taskId") "__solidity_value" (.bitAnd (.localVar "_verity_slice_tmp_25") (.literal u64Mask))] =
          .continue (setWB s0 wPre bPre) := by
        have htid5 : lookupValue b5 "taskId" = tid := by rw [lookup_bind_other' _ _ _ _ (by decide), htid4]
        have hev18 : evalExpr oracle escrowFields (setWB s0 w0 b5)
            (.bitAnd (.structMember "_tasks" (.param "taskId") "worker") (.literal addrMask)) = some wkr := by
          rw [evalExpr_bitAnd (evalExpr_structMember_tasks_worker oracle _ _ tid (by simp [evalExpr_param, htid5]))
            (evalExpr_literal_lt _ _ _ (by decide))]
          simp only [setWB_world, show taskWorker oracle w0 tid = wkr from rfl, bitAnd_addrMask_eq hwkr_lt]
        have hevac : evalExpr oracle escrowFields (setWB s0 w0 b6)
            (.structMember "workerActiveClaims" (.localVar "_verity_slice_tmp_18") "__solidity_value") = some ac :=
          evalExpr_structMember_workerActiveClaims oracle (setWB s0 w0 b6) (.localVar "_verity_slice_tmp_18") wkr
            (by simp only [evalExpr_localVar, setWB_bindings, b6, lookup_bind_same'])
        by_cases hac : ac > 0
        · let b8 := bindValue b7 "_verity_slice_tmp_19" 1
          let b9 := bindValue b8 "_verity_slice_tmp_21" ac
          let b10 := bindValue b9 "_verity_slice_tmp_22" 0
          let b11 := bindValue b10 "_verity_slice_tmp_22" (ac - 1)
          let b12 := bindValue b11 "_verity_slice_tmp_23" (ac - 1)
          let b13 := bindValue b12 "_verity_slice_tmp_24" (ac - 1)
          let b14 := bindValue b13 "_verity_slice_tmp_20" wkr
          let b15 := bindValue b14 "_verity_slice_tmp_25" 0
          refine ⟨b15,
            by simp only [b15, b14, b13, b12, b11, b10, b9, b8, b7, b6, b5, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4],
            by simp only [b15, b14, b13, b12, b11, b10, b9, b8, b7, b6, b5, lookup_bind_ite, String.reduceEq, ↓reduceIte, hesc4],
            by simp only [b15, b14, b13, b12, b11, b10, b9, b8, b7, b6, b5, lookup_bind_ite, String.reduceEq, ↓reduceIte, hst4], ?_⟩
          rw [step_letVar hev18]; change execStmtList oracle escrowFields (setWB s0 w0 b6) _ = _
          rw [step_letVar hevac]; change execStmtList oracle escrowFields (setWB s0 w0 b7) _ = _
          have hev19 : evalExpr oracle escrowFields (setWB s0 w0 b7)
              (.gt (.bitAnd (.localVar "activeClaims") (.literal 255)) (.literal 0)) = some 1 := by
            rw [evalExpr_gt (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
              (evalExpr_literal_lt _ _ _ (by decide))]
            simp only [setWB_bindings, b7, lookup_bind_same', bitAnd_u8Mask_eq hac_lt,
              decide_eq_true hac, boolWord, ↓reduceIte]
          rw [step_letVar hev19]; change execStmtList oracle escrowFields (setWB s0 w0 b8) _ = _
          rw [fwd_ite_true (by simp only [evalExpr_localVar, setWB_bindings, b8, lookup_bind_same']) one_ne_zero]
          have hsub_block : execStmtList oracle escrowFields (setWB s0 w0 b8)
              [.letVar "_verity_slice_tmp_21" (.bitAnd (.localVar "activeClaims") (.literal 255)),
               .letVar "_verity_slice_tmp_22" (.literal 0),
               .ite (.lt (.localVar "_verity_slice_tmp_21") (.literal 1)) [.panic .arithmeticOverflow]
                 [.assignVar "_verity_slice_tmp_22" (.sub (.localVar "_verity_slice_tmp_21") (.literal 1))],
               .letVar "_verity_slice_tmp_23" (.localVar "_verity_slice_tmp_22"),
               .letVar "_verity_slice_tmp_24" (.localVar "_verity_slice_tmp_23"),
               .letVar "_verity_slice_tmp_20" (.bitAnd (.structMember "_tasks" (.param "taskId") "worker") (.literal addrMask)),
               .setStructMember "workerActiveClaims" (.localVar "_verity_slice_tmp_20") "__solidity_value" (.bitAnd (.localVar "_verity_slice_tmp_24") (.literal 255))] =
              .continue (setWB s0 wAfterClaims b14) := by
            have hev21 : evalExpr oracle escrowFields (setWB s0 w0 b8)
                (.bitAnd (.localVar "activeClaims") (.literal 255)) = some ac := by
              rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
              simp only [setWB_bindings, b8, b7, lookup_bind_ite, String.reduceEq, ↓reduceIte,
                bitAnd_u8Mask_eq hac_lt]
            rw [step_letVar hev21]; change execStmtList oracle escrowFields (setWB s0 w0 b9) _ = _
            rw [step_letVar (evalExpr_literal_lt _ _ _ (by decide))]; change execStmtList oracle escrowFields (setWB s0 w0 b10) _ = _
            have hlt1 : evalExpr oracle escrowFields (setWB s0 w0 b10)
                (.lt (.localVar "_verity_slice_tmp_21") (.literal 1)) = some 0 := by
              rw [evalExpr_lt (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
              simp only [setWB_bindings, b10, b9, lookup_bind_ite, String.reduceEq, ↓reduceIte,
                decide_eq_false (show ¬(ac < 1) by omega), boolWord, Bool.false_eq_true, ↓reduceIte]
            rw [fwd_ite_false hlt1]
            have hsub1 : evalExpr oracle escrowFields (setWB s0 w0 b10)
                (.sub (.localVar "_verity_slice_tmp_21") (.literal 1)) = some (ac - 1) := by
              rw [evalExpr_sub (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
              simp only [setWB_bindings, b10, b9, lookup_bind_ite, String.reduceEq, ↓reduceIte,
                uint256_sub_val_of_le (show ac < 2 ^ 256 by omega) (show 1 ≤ ac by omega)]
            rw [step_assignVar hsub1]; change execStmtList oracle escrowFields (setWB s0 w0 b11) _ = _
            rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b11) (.localVar "_verity_slice_tmp_22") = some (ac - 1) by
              simp only [evalExpr_localVar, setWB_bindings, b11, lookup_bind_same'])]
            change execStmtList oracle escrowFields (setWB s0 w0 b12) _ = _
            rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b12) (.localVar "_verity_slice_tmp_23") = some (ac - 1) by
              simp only [evalExpr_localVar, setWB_bindings, b12, lookup_bind_same'])]
            change execStmtList oracle escrowFields (setWB s0 w0 b13) _ = _
            have hev20 : evalExpr oracle escrowFields (setWB s0 w0 b13)
                (.bitAnd (.structMember "_tasks" (.param "taskId") "worker") (.literal addrMask)) = some wkr := by
              rw [evalExpr_bitAnd (evalExpr_structMember_tasks_worker oracle _ _ tid
                (by simp only [evalExpr_param, setWB_bindings, b13, b12, b11, b10, b9, b8, b7, b6, b5,
                  lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4]))
                (evalExpr_literal_lt _ _ _ (by decide))]
              simp only [setWB_world, show taskWorker oracle w0 tid = wkr from rfl, bitAnd_addrMask_eq hwkr_lt]
            rw [step_letVar hev20]; change execStmtList oracle escrowFields (setWB s0 w0 b14) _ = _
            rw [fwd_setWorkerActiveClaims_wb (k := wkr) (v := ac - 1)
              (by simp only [evalExpr_localVar, setWB_bindings, b14, lookup_bind_same'])
              (by rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
                  simp only [setWB_bindings, b14, b13, lookup_bind_ite, String.reduceEq, ↓reduceIte,
                    bitAnd_u8Mask_eq (show ac - 1 < 2 ^ 8 by omega)])]
            simp only [wAfterClaims, hac, ↓reduceIte]; rfl
          rw [hsub_block]; dsimp only
          rw [step_letVar (evalExpr_literal_lt _ _ _ (n := 0) (by decide))]
          change execStmtList oracle escrowFields (setWB s0 wAfterClaims b15) _ = _
          rw [fwd_setTaskClaimedAt_wb (k := tid) (v := 0)
            (by simp only [evalExpr_param, setWB_bindings, b15, b14, b13, b12, b11, b10, b9, b8, b7, b6, b5,
              lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4])
            (by rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
                simp only [setWB_bindings, b15, lookup_bind_same']; decide)]
          rfl
        · let b8 := bindValue b7 "_verity_slice_tmp_19" 0
          let b9 := bindValue b8 "_verity_slice_tmp_25" 0
          refine ⟨b9,
            by simp only [b9, b8, b7, b6, b5, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4],
            by simp only [b9, b8, b7, b6, b5, lookup_bind_ite, String.reduceEq, ↓reduceIte, hesc4],
            by simp only [b9, b8, b7, b6, b5, lookup_bind_ite, String.reduceEq, ↓reduceIte, hst4], ?_⟩
          rw [step_letVar hev18]; change execStmtList oracle escrowFields (setWB s0 w0 b6) _ = _
          rw [step_letVar hevac]; change execStmtList oracle escrowFields (setWB s0 w0 b7) _ = _
          have hev19 : evalExpr oracle escrowFields (setWB s0 w0 b7)
              (.gt (.bitAnd (.localVar "activeClaims") (.literal 255)) (.literal 0)) = some 0 := by
            rw [evalExpr_gt (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
              (evalExpr_literal_lt _ _ _ (by decide))]
            simp only [setWB_bindings, b7, lookup_bind_same', bitAnd_u8Mask_eq hac_lt,
              decide_eq_false hac, boolWord, Bool.false_eq_true, ↓reduceIte]
          rw [step_letVar hev19]; change execStmtList oracle escrowFields (setWB s0 w0 b8) _ = _
          rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b8, lookup_bind_same'])]
          rw [step_letVar (evalExpr_literal_lt _ _ _ (n := 0) (by decide))]
          change execStmtList oracle escrowFields (setWB s0 w0 b9) _ = _
          rw [fwd_setTaskClaimedAt_wb (k := tid) (v := 0)
            (by simp only [evalExpr_param, setWB_bindings, b9, b8, b7, b6, b5,
              lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4])
            (by rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
                simp only [setWB_bindings, b9, lookup_bind_same']; decide)]
          simp only [wPre, wAfterClaims, hac, ↓reduceIte]; rfl
      obtain ⟨bPre, htidP, hescP, hstP, hclean_eq⟩ := hcleanup
      have hthis_pre : wPre.thisAddress = before.thisAddress := by
        simp only [wPre, wAfterClaims]; split <;> rfl
      refine ⟨wPre, bPre, hsol_pre, hlock_pre, hthis_pre, htidP, hescP, hstP, ?_⟩
      rw [hdrop11, hstep11_16]
      have hev17 : evalExpr oracle escrowFields (setWB s0 w0 b4)
          (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 1)) = some 1 := by
        rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
          (evalExpr_literal_lt _ _ _ (by decide))]
        simp only [setWB_bindings, hst4, hstm]
        simp only [hst1, decide_true, boolWord, ↓reduceIte]
      rw [step_letVar hev17]; change execStmtList oracle escrowFields (setWB s0 w0 b5) _ = _
      rw [fwd_ite_true_seq (by simp only [evalExpr_localVar, setWB_bindings, b5, lookup_bind_same']) one_ne_zero hclean_eq]
    · -- State ∈ {0, 2, 7}: skip Claimed cleanup
      let b5 := bindValue b4 "_verity_slice_tmp_17" 0
      refine ⟨w0, b5, SolvencyStateEq.refl oracle w0, rfl, rfl,
        by rw [lookup_bind_other' _ _ _ _ (by decide), htid4],
        by rw [lookup_bind_other' _ _ _ _ (by decide), hesc4],
        by rw [lookup_bind_other' _ _ _ _ (by decide), hst4], ?_⟩
      rw [hdrop11, hstep11_16]
      have hev17 : evalExpr oracle escrowFields (setWB s0 w0 b4)
          (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 1)) = some 0 := by
        rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
          (evalExpr_literal_lt _ _ _ (by decide))]
        simp only [setWB_bindings, hst4, hstm, decide_eq_false hst1, boolWord, Bool.false_eq_true, ↓reduceIte]
      rw [step_letVar hev17]; change execStmtList oracle escrowFields (setWB s0 w0 b5) _ = _
      rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b5, lookup_bind_same'])]
  -- Step [19..29]: set state := 6, credit client += escrow, emit TaskExpired, stop!
  obtain ⟨wPre, bPre, hsol_pre, hlock_pre, hthis_pre, htidP, hescP, hstP, hmid_eq⟩ := hmid
  have hsol_before_pre : SolvencyStateEq oracle before wPre := hsol0.trans hsol_pre
  let wState := wPre.modifyPhysicalSlots [taskSlot oracle tid 1]
    (fun cur => Uint256.ofNat (packedWordWrite cur.val 6 { offset := 160, width := 8 }))
  let wCred := applyCredits oracle wState [(client, escrow)]
  have hcli_state : taskClient oracle wState tid = client := by
    have hne : taskSlot oracle tid 1 ≠ taskSlot oracle tid 0 := fun h =>
      (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid tid 1 0 (by decide) (by decide) h).2
    simp only [wState, taskClient, modifySlot_other _ _ _ _ hne]
    exact (hsol_before_pre.client_eq tid htid64).symm
  have hw_state_cli : withdrawableVal oracle wState client = withdrawableVal oracle before client := by
    simp only [wState, withdrawableVal,
      modifySlot_other _ _ _ _ (hcol.withdrawable_ne_task client tid 1 (by decide)).symm]
    exact (hsol_before_pre.withdrawable_eq client hcli_lt).symm
  obtain ⟨bCred, hbCred_other, hcred_step⟩ := fwd_credit_wb (oracle := oracle) (s := s0) (w := wState) (b := bPre)
    (addrExpr := .structMember "_tasks" (.param "taskId") "client")
    (vAddrRaw := "_verity_slice_tmp_26") (vAmtSrc := "escrow") (vAmt := "_verity_slice_tmp_28")
    (vMask := "_verity_slice_tmp_27") (vCur := "_verity_slice_tmp_29") (vNew := "_verity_slice_tmp_30")
    (show evalExpr oracle escrowFields (setWB s0 wState bPre) (.structMember "_tasks" (.param "taskId") "client") = some client by
      rw [evalExpr_structMember_tasks_client oracle _ _ tid (by simp [evalExpr_param, htidP]), setWB_world, hcli_state])
    hcli_lt hescP (by rw [hw_state_cli]; exact hovf_cli)
    (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide)
  have hstC : lookupValue bCred "stateAtExpiry" = st := by
    rw [hbCred_other _ (by decide) (by decide) (by decide) (by decide) (by decide), hstP]
  have htidC : lookupValue bCred "taskId" = tid := by
    rw [hbCred_other _ (by decide) (by decide) (by decide) (by decide) (by decide), htidP]
  have hstm : (Uint256.and (Uint256.ofNat st) (Uint256.ofNat 255)).val = st :=
    bitAnd_u8Mask_eq (show st < 2 ^ 8 by omega)
  let wEmit : Verity.ContractState := { wCred with
    events := wCred.events ++ [{ name := "TaskExpired", args := valuesAsEventArgs [tid, st], indexedArgs := [] }] }
  let bEmit := bindValue bCred "_verity_slice_tmp_31" st
  have hfull_exec :
      executeBody oracle escrowFields before bindings (escrowFn 35).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) =
        .ok ⟨true, [], wEmit⟩ := by
    rw [executeBody_eq_finishFrame]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 bindings) (escrowFn 35).body) = _
    rw [hpre_eq, hmid_eq]
    rw [step_setTaskState_wb (k := tid) (v := 6)
      (by simp only [evalExpr_param, setWB_bindings, htidP])
      (evalExpr_literal_lt _ _ _ (by decide))]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wState bPre) _) = _
    rw [hcred_step]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wCred bCred) _) = _
    have hev31 : evalExpr oracle escrowFields (setWB s0 wCred bCred)
        (.bitAnd (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 255)) = some st := by
      rw [evalExpr_bitAnd (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
        (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, hstC, hstm]
    rw [step_letVar hev31]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wCred bEmit) _) = _
    have hemit : execStmtList oracle escrowFields (setWB s0 wCred bEmit)
        [.emit "TaskExpired" [.param "taskId", .localVar "_verity_slice_tmp_31"], .stop] =
        execStmtList oracle escrowFields (setWB s0 wEmit bEmit) [.stop] := by
      simp only [execStmtList, execStmt, evalExprList, evalExpr_param, evalExpr_localVar,
        Bind.bind, Option.bind, Pure.pure, setWB_bindings, bEmit,
        lookup_bind_ite, String.reduceEq, ↓reduceIte, htidC]; rfl
    rw [hemit, fwd_stop, finishFrame_stop_observed]; rfl
  -- Derive all postconditions cleanly from `wEmit` / `wCred` / `solvency_preserved_by_settlement`
  have hemit_sto : ∀ sl, wEmit.storage sl = wCred.storage sl := fun _ => rfl
  have hemit_sol : SolvencyStateEq oracle wCred wEmit :=
    SolvencyStateEq.of_storage_eq rfl hemit_sto
  have hsol_post := solvency_preserved_by_settlement oracle hcol
    (w0 := before) (wPre := wPre) (wFinal := wEmit) (tid := tid) (newSt := 6)
    (credits := [(client, escrow)])
    hlive.solvent htid64 hc_ne0 (by decide) (by decide) hsol_before_pre
    (fun p hp => by simp at hp; subst hp; exact hcli_lt)
    (by simp [htae, htab])
    hemit_sol
  have hnoovf_st : ∀ a, a < 2 ^ 160 →
      withdrawableVal oracle wState a + creditSum a [(client, escrow)] < 2 ^ 256 := by
    intro a ha
    have hw_a : withdrawableVal oracle wState a = withdrawableVal oracle before a := by
      simp only [wState, withdrawableVal,
        modifySlot_other _ _ _ _ (hcol.withdrawable_ne_task a tid 1 (by decide)).symm]
      exact (hsol_before_pre.withdrawable_eq a ha).symm
    rw [hw_a]
    have hle := creditSum_le_total a [(client, escrow)]
    have h2 := solvency_credit_no_overflow hlive.solvent htid64 hc_ne0 ha
    rw [htae, htab] at h2; simp at hle; omega
  have hw_emit_all : ∀ a, a < 2 ^ 160 →
      withdrawableVal oracle wEmit a =
        withdrawableVal oracle before a + (if client = a then escrow else 0) := by
    intro a ha
    rw [show withdrawableVal oracle wEmit a = withdrawableVal oracle wCred a by simp [withdrawableVal, hemit_sto]]
    rw [applyCredits_withdrawable oracle hcol wState [(client, escrow)]
      (fun p hp => by simp at hp; subst hp; exact hcli_lt) hnoovf_st a ha]
    rw [creditSum_cons, creditSum_nil, Nat.add_zero]
    have hwa : withdrawableVal oracle wState a = withdrawableVal oracle before a := by
      simp only [wState, withdrawableVal,
        modifySlot_other _ _ _ _ (hcol.withdrawable_ne_task a tid 1 (by decide)).symm]
      exact (hsol_before_pre.withdrawable_eq a ha).symm
    rw [hwa]
  refine ⟨⟨true, [], wEmit⟩, hfull_exec, rfl, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, hsol_post.1⟩
  · -- taskState = 6
    simp only [taskState, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState [(client, escrow)] (taskSlot oracle tid 1)
      (fun p _ => hcol.withdrawable_ne_task p.1 tid 1 (by decide))]
    have hlt6 : ∀ x, packedWordWrite x 6 { offset := 160, width := 8 } < 2 ^ 256 := fun _ => (Uint256.or _ _).isLt
    simp only [wState, modifySlot_same,
      Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt (hlt6 _),
      readPacked_packedWordWrite_same _ 6 { offset := 160, width := 8 } (by decide)]
    decide
  · -- withdrawable[client] = old + escrow
    rw [hw_emit_all client hcli_lt, if_pos rfl]
  · -- other addresses unchanged
    intro a ha hne
    rw [hw_emit_all a ha, if_neg (Ne.symm hne), Nat.add_zero]
  · -- other tasks' state unchanged
    intro id hid hne_id
    simp only [taskState, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState [(client, escrow)] (taskSlot oracle id 1)
      (fun p _ => hcol.withdrawable_ne_task p.1 id 1 (by decide))]
    have hne_s : taskSlot oracle tid 1 ≠ taskSlot oracle id 1 := by
      intro hEq; have hm := (hcol.task_inj tid id 1 1 (by decide) (by decide) hEq).1
      rw [Nat.mod_eq_of_lt htid64, Nat.mod_eq_of_lt hid] at hm; exact hne_id hm.symm
    simp only [wState, modifySlot_other _ _ _ _ hne_s]
    exact (hsol_before_pre.state_eq id hid).symm
  · -- all taskClient unchanged
    intro id hid
    simp only [taskClient, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState [(client, escrow)] (taskSlot oracle id 0)
      (fun p _ => hcol.withdrawable_ne_task p.1 id 0 (by decide))]
    have hne_s : taskSlot oracle tid 1 ≠ taskSlot oracle id 0 := fun h =>
      (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid id 1 0 (by decide) (by decide) h).2
    simp only [wState, modifySlot_other _ _ _ _ hne_s]
    exact (hsol_before_pre.client_eq id hid).symm
  · -- all taskEscrow unchanged
    intro id hid
    simp only [taskEscrow, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState [(client, escrow)] (taskSlot oracle id 2)
      (fun p _ => hcol.withdrawable_ne_task p.1 id 2 (by decide))]
    have hne_s : taskSlot oracle tid 1 ≠ taskSlot oracle id 2 := fun h =>
      (by decide : (1 : Nat) ≠ 2) (hcol.task_inj tid id 1 2 (by decide) (by decide) h).2
    simp only [wState, modifySlot_other _ _ _ _ hne_s]
    exact (hsol_before_pre.escrow_eq id hid).symm
  · -- all taskBond unchanged
    intro id hid
    simp only [taskBond, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState [(client, escrow)] (taskSlot oracle id 11)
      (fun p _ => hcol.withdrawable_ne_task p.1 id 11 (by decide))]
    have hne_s : taskSlot oracle tid 1 ≠ taskSlot oracle id 11 := fun h =>
      (by decide : (1 : Nat) ≠ 11) (hcol.task_inj tid id 1 11 (by decide) (by decide) h).2
    simp only [wState, modifySlot_other _ _ _ _ hne_s]
    exact (hsol_before_pre.bond_eq id hid).symm
  · -- nextTaskId unchanged
    simp only [nextTaskIdVal, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState [(client, escrow)] 5
      (fun p _ => (hcol.scalar_ne_withdrawable 5 p.1 (by simp [isScalarSlot])).symm)]
    simp only [wState, modifySlot_other _ _ _ _
      (hcol.scalar_ne_task 5 tid 1 (by simp [isScalarSlot]) (by decide)).symm]
    exact hsol_before_pre.nextTaskId_eq.symm
  · -- selfBalance unchanged
    change wCred.selfBalance = before.selfBalance
    rw [applyCredits_selfBalance, show wState.selfBalance = wPre.selfBalance from rfl, ← hsol_before_pre.selfBalance_eq]
  · -- thisAddress unchanged
    change wCred.thisAddress = before.thisAddress
    rw [applyCredits_thisAddress]; exact hthis_pre
  · -- reentrancyLockVal unchanged
    simp only [reentrancyLockVal, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState [(client, escrow)] rawReentrancyLockSlot
      (fun p _ => (hcol.scalar_ne_withdrawable rawReentrancyLockSlot p.1 (by simp [isScalarSlot])).symm)]
    simp only [wState, modifySlot_other _ _ _ _
      (hcol.scalar_ne_task rawReentrancyLockSlot tid 1 (by simp [isScalarSlot]) (by decide)).symm]
    exact hlock_pre
  · simpa using hsol_post.2.1
  · simpa [htae] using hsol_post.2.2.1
  · simpa [htab] using hsol_post.2.2.2

/-- Clean postcondition predicate for full-escrow refund to `client` with `state := 6` (`Resolved`). -/
def RefundSettlementPost (oracle : DenoteOracle) (before after : Verity.ContractState)
    (tid : Nat) : Prop :=
  let client := taskClient oracle before tid
  let escrow := taskEscrow oracle before tid
  taskState oracle after tid = 6 ∧
  withdrawableVal oracle after client = withdrawableVal oracle before client + escrow ∧
  (∀ a, a < 2 ^ 160 → a ≠ client →
    withdrawableVal oracle after a = withdrawableVal oracle before a) ∧
  (∀ id, id < 2 ^ 64 → id ≠ tid →
    taskState oracle after id = taskState oracle before id) ∧
  (∀ id, id < 2 ^ 64 → taskClient oracle after id = taskClient oracle before id) ∧
  (∀ id, id < 2 ^ 64 → taskEscrow oracle after id = taskEscrow oracle before id) ∧
  (∀ id, id < 2 ^ 64 → taskBond oracle after id = taskBond oracle before id) ∧
  nextTaskIdVal after = nextTaskIdVal before ∧
  after.selfBalance = before.selfBalance ∧
  after.thisAddress = before.thisAddress ∧
  reentrancyLockVal after = reentrancyLockVal before ∧
  totalWithdrawable oracle after = totalWithdrawable oracle before + escrow ∧
  totalActiveEscrow oracle after + escrow = totalActiveEscrow oracle before ∧
  totalActiveBond oracle after = totalActiveBond oracle before ∧
  SolvencyInvariant oracle after

/-- Status `Open (0)` Liveness: once `block.timestamp > deadline`, permissionless `expireTask(tid)`
    always succeeds (even while paused!), transitions to `Resolved (6)`, and credits 100% of
    `escrowWei` to `withdrawable[client]`. -/
theorem expireTask_live_open (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hlive : EscrowLivenessState oracle before (lookupValue bindings "taskId"))
    (hclean : wordNormalize (before.calldata.getD 0 0) < 2 ^ 64)
    (hst : taskState oracle before (lookupValue bindings "taskId") = 0)
    (htime : taskDeadline oracle before (lookupValue bindings "taskId") < before.blockTimestamp.val) :
    ∃ res : FrameResult,
      executeBody oracle escrowFields before bindings (escrowFn 35).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok res ∧
      res.success = true ∧
      RefundSettlementPost oracle before res.world (lookupValue bindings "taskId") :=
  expireTask_live_core oracle hcol before bindings hlive hclean (Or.inl ⟨Or.inl hst, htime⟩)
    (byteCalls := byteCalls) (immutables := immutables)

/-- Status `Claimed (1)` Liveness: once `block.timestamp > deadline`, permissionless `expireTask(tid)`
    always succeeds (even while paused!), decrements `workerActiveClaims` if `> 0`, clears
    `taskClaimedAt`, transitions to `Resolved (6)`, and credits 100% of `escrowWei` to `withdrawable[client]`. -/
theorem expireTask_live_claimed (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hlive : EscrowLivenessState oracle before (lookupValue bindings "taskId"))
    (hclean : wordNormalize (before.calldata.getD 0 0) < 2 ^ 64)
    (hst : taskState oracle before (lookupValue bindings "taskId") = 1)
    (htime : taskDeadline oracle before (lookupValue bindings "taskId") < before.blockTimestamp.val) :
    ∃ res : FrameResult,
      executeBody oracle escrowFields before bindings (escrowFn 35).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok res ∧
      res.success = true ∧
      RefundSettlementPost oracle before res.world (lookupValue bindings "taskId") :=
  expireTask_live_core oracle hcol before bindings hlive hclean (Or.inl ⟨Or.inr hst, htime⟩)
    (byteCalls := byteCalls) (immutables := immutables)

/-- Status `Submitted (2)` Liveness: once `block.timestamp > submittedAt + verificationTimeoutSecs`,
    permissionless `expireTask(tid)` always succeeds (even while paused!), transitions to
    `Resolved (6)`, and credits 100% of `escrowWei` to `withdrawable[client]`. -/
theorem expireTask_live_submitted (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hlive : EscrowLivenessState oracle before (lookupValue bindings "taskId"))
    (hclean : wordNormalize (before.calldata.getD 0 0) < 2 ^ 64)
    (hst : taskState oracle before (lookupValue bindings "taskId") = 2)
    (htime : taskSubmittedAt oracle before (lookupValue bindings "taskId") +
             taskVerificationTimeoutSecs oracle before (lookupValue bindings "taskId") <
             before.blockTimestamp.val) :
    ∃ res : FrameResult,
      executeBody oracle escrowFields before bindings (escrowFn 35).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok res ∧
      res.success = true ∧
      RefundSettlementPost oracle before res.world (lookupValue bindings "taskId") :=
  expireTask_live_core oracle hcol before bindings hlive hclean (Or.inr ⟨Or.inl hst, htime⟩)
    (byteCalls := byteCalls) (immutables := immutables)

/-- Status `Approved (7)` Liveness: once `block.timestamp > submittedAt + verificationTimeoutSecs`,
    permissionless `expireTask(tid)` always succeeds (even while paused!), transitions to
    `Resolved (6)`, and credits 100% of `escrowWei` to `withdrawable[client]`. -/
theorem expireTask_live_approved (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hlive : EscrowLivenessState oracle before (lookupValue bindings "taskId"))
    (hclean : wordNormalize (before.calldata.getD 0 0) < 2 ^ 64)
    (hst : taskState oracle before (lookupValue bindings "taskId") = 7)
    (htime : taskSubmittedAt oracle before (lookupValue bindings "taskId") +
             taskVerificationTimeoutSecs oracle before (lookupValue bindings "taskId") <
             before.blockTimestamp.val) :
    ∃ res : FrameResult,
      executeBody oracle escrowFields before bindings (escrowFn 35).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok res ∧
      res.success = true ∧
      RefundSettlementPost oracle before res.world (lookupValue bindings "taskId") :=
  expireTask_live_core oracle hcol before bindings hlive hclean (Or.inr ⟨Or.inr hst, htime⟩)
    (byteCalls := byteCalls) (immutables := immutables)

/-! ### `cancelTask` (`escrowFn 23`) — Immediate Client Refund Liveness in `Open (0)` -/

private theorem cancelTask_body_eq :
    (escrowFn 23).body =
      [ .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty],
        .letVar "_verity_slice_tmp_0" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_0") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_1" (.structMember "_tasks" (.param "taskId") "state"),
        .ite (.lt (.localVar "_verity_slice_tmp_1") (.literal 9)) [] [.panicCode (.literal 33)],
        .letVar "_verity_slice_tmp_2" (.bitAnd (.localVar "_verity_slice_tmp_1") (.literal 255)),
        .letVar "_verity_slice_tmp_3" (.logicalNot (.eq (.localVar "_verity_slice_tmp_2") (.literal 0))),
        .ite (.localVar "_verity_slice_tmp_3") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_4" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "verificationKind") (.literal 255)) (.literal 1)),
        .letVar "_verity_slice_tmp_5" (.localVar "_verity_slice_tmp_4"),
        .ite (.localVar "_verity_slice_tmp_4") [.assignVar "_verity_slice_tmp_5" (.logicalNot (.logicalNot (.logicalNot (.structMember "_tasks" (.param "taskId") "requiresApproval"))))] [],
        .letVar "_verity_slice_tmp_6" (.localVar "_verity_slice_tmp_5"),
        .ite (.localVar "_verity_slice_tmp_6") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_7" (.logicalNot (.eq (.bitAnd .caller (.literal addrMask)) (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)))),
        .ite (.localVar "_verity_slice_tmp_7") [.requireError (.literal 0) "NotParticipant" []] [],
        .letVar "escrow" (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)),
        .letVar "_verity_slice_tmp_8" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "paymentWei") (.literal u128Mask)) (.literal 0)),
        .letVar "_verity_slice_tmp_9" (.localVar "_verity_slice_tmp_8"),
        .ite (.localVar "_verity_slice_tmp_8") [.assignVar "_verity_slice_tmp_9" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "feeWei") (.literal u128Mask)) (.literal 0))] [],
        .letVar "_verity_slice_tmp_10" (.localVar "_verity_slice_tmp_9"),
        .ite (.localVar "_verity_slice_tmp_10") [] [.panicCode (.literal 1)],
        .setStructMember "_tasks" (.param "taskId") "state" (.literal 6),
        .letVar "_verity_slice_tmp_11" (.structMember "_tasks" (.param "taskId") "client"),
        .letVar "_verity_slice_tmp_13" (.localVar "escrow"),
        .letVar "_verity_slice_tmp_12" (.bitAnd (.localVar "_verity_slice_tmp_11") (.literal addrMask)),
        .letVar "_verity_slice_tmp_14" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_12") "__solidity_value"),
        .letVar "_verity_slice_tmp_15" (.literal 0),
        .ite (.lt (.add (.localVar "_verity_slice_tmp_14") (.localVar "_verity_slice_tmp_13")) (.localVar "_verity_slice_tmp_14"))
          [.panic .arithmeticOverflow]
          [.assignVar "_verity_slice_tmp_15" (.add (.localVar "_verity_slice_tmp_14") (.localVar "_verity_slice_tmp_13"))],
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_12") "__solidity_value" (.localVar "_verity_slice_tmp_15"),
        .letVar "_verity_slice_tmp_16" (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)),
        .letVar "_verity_slice_tmp_17" (.bitAnd (.localVar "escrow") (.literal u128Mask)),
        .letVar "_verity_slice_tmp_18" (.bitAnd (.localVar "_verity_slice_tmp_17") (.literal u128Mask)),
        .emit "TaskCancelled" [.param "taskId", .localVar "_verity_slice_tmp_16", .localVar "_verity_slice_tmp_18"],
        .stop ] := rfl

/-- Status `Open (0)` Immediate Client Cancellation Liveness: before any claim, the client can
    call `cancelTask(tid)` at ANY timestamp (even before `deadline` and even while paused!)
    unless the task is an unapproved Proof task (`kind == 1 ∧ requiresApproval == 0`),
    guaranteed to succeed, transition to `Resolved (6)`, and refund 100% of `escrowWei`. -/
theorem cancelTask_live_open (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hlive : EscrowLivenessState oracle before (lookupValue bindings "taskId"))
    (hclean : wordNormalize (before.calldata.getD 0 0) < 2 ^ 64)
    (hst : taskState oracle before (lookupValue bindings "taskId") = 0)
    (hcaller : before.sender.val = taskClient oracle before (lookupValue bindings "taskId"))
    (hnot_proof_no_appr :
      ¬(taskVerificationKind oracle before (lookupValue bindings "taskId") = 1 ∧
        taskRequiresApproval oracle before (lookupValue bindings "taskId") = 0)) :
    ∃ res : FrameResult,
      executeBody oracle escrowFields before bindings (escrowFn 23).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok res ∧
      res.success = true ∧
      RefundSettlementPost oracle before res.world (lookupValue bindings "taskId") := by
  let tid := lookupValue bindings "taskId"
  let client := taskClient oracle before tid
  let escrow := taskEscrow oracle before tid
  have htid64 : tid < 2 ^ 64 := hlive.task_wf.tid_lt
  have hc_ne0 : client ≠ 0 := hlive.task_wf.client_ne0
  have hcli_lt : client < 2 ^ 160 := taskClient_lt oracle before tid
  have hesc_lt : escrow < 2 ^ 128 := taskEscrow_lt oracle before tid
  have hpf0 : taskPayment oracle before tid = 0 ∧ taskFee oracle before tid = 0 :=
    hlive.task_wf.pre_verify_zero (Or.inl hst)
  have htae : taskActiveEscrow oracle before tid = escrow := by
    have ha : isActiveEscrowState (taskState oracle before tid) = true := hlive.task_wf.active_state
    simp only [taskActiveEscrow, ha, ↓reduceIte]; rfl
  have htab : taskActiveBond oracle before tid = 0 := by
    have hne5 : taskState oracle before tid ≠ 5 := by change taskState oracle before tid = 0 at hst; omega
    simp only [taskActiveBond, beq_false_of_ne hne5]; rfl
  have hovf_cli : withdrawableVal oracle before client + escrow < 2 ^ 256 := by
    have h := solvency_credit_no_overflow hlive.solvent htid64 hc_ne0 hcli_lt
    rw [htae, htab] at h; omega
  let w0 := beginTransaction before
  let s0 := initDenoteState w0 bindings byteCalls immutables
  have hsol0 : SolvencyStateEq oracle before w0 := SolvencyStateEq.of_storage_eq rfl (fun _ => rfl)
  -- Step 1..7 via shared helper
  obtain ⟨b4, hb4_other, hstep_st⟩ := fwd_task_exists_and_state_wb (oracle := oracle) (s := s0) (w := w0)
    (b := bindings) (tid := tid) (expectedSt := 0) rfl hc_ne0 hst (by decide)
  have htid4 : lookupValue b4 "taskId" = tid := hb4_other "taskId" (by decide) (by decide) (by decide) (by decide)
  -- Step 8..12: !(kind == 1 && !requiresApproval) => _verity_slice_tmp_6 = 0
  have hproof_pass : ∃ b7,
      lookupValue b7 "taskId" = tid ∧
      execStmtList oracle escrowFields (setWB s0 w0 b4)
        (.letVar "_verity_slice_tmp_4" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "verificationKind") (.literal 255)) (.literal 1)) ::
         .letVar "_verity_slice_tmp_5" (.localVar "_verity_slice_tmp_4") ::
         .ite (.localVar "_verity_slice_tmp_4") [.assignVar "_verity_slice_tmp_5" (.logicalNot (.logicalNot (.logicalNot (.structMember "_tasks" (.param "taskId") "requiresApproval"))))] [] ::
         .letVar "_verity_slice_tmp_6" (.localVar "_verity_slice_tmp_5") ::
         .ite (.localVar "_verity_slice_tmp_6") [.requireError (.literal 0) "InvalidStatus" []] [] ::
         (escrowFn 23).body.drop 13) =
      execStmtList oracle escrowFields (setWB s0 w0 b7) ((escrowFn 23).body.drop 13) := by
    let vk := taskVerificationKind oracle before tid
    let ra := taskRequiresApproval oracle before tid
    have hvk_lt : vk < 2 ^ 8 := taskVerificationKind_lt oracle before tid
    by_cases hvk1 : vk = 1
    · have hra_ne0 : ra ≠ 0 := fun h => hnot_proof_no_appr ⟨hvk1, h⟩
      let b5 := bindValue b4 "_verity_slice_tmp_4" 1
      let b6 := bindValue b5 "_verity_slice_tmp_5" 1
      let b6' := bindValue b6 "_verity_slice_tmp_5" 0
      let b7 := bindValue b6' "_verity_slice_tmp_6" 0
      refine ⟨b7, by simp only [b7, b6', b6, b5, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4], ?_⟩
      have hev4 : evalExpr oracle escrowFields (setWB s0 w0 b4)
          (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "verificationKind") (.literal 255)) (.literal 1)) = some 1 := by
        rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_structMember_tasks_verificationKind oracle _ _ tid
          (by simp [evalExpr_param, htid4])) (evalExpr_literal_lt _ _ _ (by decide)))
          (evalExpr_literal_lt _ _ _ (by decide))]
        simp only [setWB_world, show taskVerificationKind oracle w0 tid = vk from rfl, hvk1]; decide
      rw [step_letVar hev4]; change execStmtList oracle escrowFields (setWB s0 w0 b5) _ = _
      rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b5) (.localVar "_verity_slice_tmp_4") = some 1 by
        simp only [evalExpr_localVar, setWB_bindings, b5, lookup_bind_same'])]
      change execStmtList oracle escrowFields (setWB s0 w0 b6) _ = _
      have hev5 : evalExpr oracle escrowFields (setWB s0 w0 b6)
          (.logicalNot (.logicalNot (.logicalNot (.structMember "_tasks" (.param "taskId") "requiresApproval")))) = some 0 := by
        rw [evalExpr_logicalNot (evalExpr_logicalNot (evalExpr_logicalNot
          (evalExpr_structMember_tasks_requiresApproval oracle _ _ tid
            (by simp only [evalExpr_param, setWB_bindings, b6, b5, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4]))))]
        simp only [setWB_world, show taskRequiresApproval oracle w0 tid = ra from rfl,
          decide_eq_false hra_ne0, boolWord, Bool.false_eq_true, ↓reduceIte]; decide
      rw [fwd_ite_true_seq (by simp only [evalExpr_localVar, setWB_bindings, b6,
        lookup_bind_ite, String.reduceEq, ↓reduceIte, b5]) one_ne_zero
        (by rw [step_assignVar hev5]; rfl)]
      change execStmtList oracle escrowFields (setWB s0 w0 b6') _ = _
      rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b6') (.localVar "_verity_slice_tmp_5") = some 0 by
        simp only [evalExpr_localVar, setWB_bindings, b6', lookup_bind_same'])]
      change execStmtList oracle escrowFields (setWB s0 w0 b7) _ = _
      rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b7, lookup_bind_same'])]
    · let b5 := bindValue b4 "_verity_slice_tmp_4" 0
      let b6 := bindValue b5 "_verity_slice_tmp_5" 0
      let b7 := bindValue b6 "_verity_slice_tmp_6" 0
      refine ⟨b7, by simp only [b7, b6, b5, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4], ?_⟩
      have hev4 : evalExpr oracle escrowFields (setWB s0 w0 b4)
          (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "verificationKind") (.literal 255)) (.literal 1)) = some 0 := by
        rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_structMember_tasks_verificationKind oracle _ _ tid
          (by simp [evalExpr_param, htid4])) (evalExpr_literal_lt _ _ _ (by decide)))
          (evalExpr_literal_lt _ _ _ (by decide))]
        simp only [setWB_world, show taskVerificationKind oracle w0 tid = vk from rfl,
          bitAnd_u8Mask_eq hvk_lt, decide_eq_false hvk1, boolWord, Bool.false_eq_true, ↓reduceIte]
      rw [step_letVar hev4]; change execStmtList oracle escrowFields (setWB s0 w0 b5) _ = _
      rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b5) (.localVar "_verity_slice_tmp_4") = some 0 by
        simp only [evalExpr_localVar, setWB_bindings, b5, lookup_bind_same'])]
      change execStmtList oracle escrowFields (setWB s0 w0 b6) _ = _
      rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b6,
        lookup_bind_ite, String.reduceEq, ↓reduceIte, b5])]
      rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b6) (.localVar "_verity_slice_tmp_5") = some 0 by
        simp only [evalExpr_localVar, setWB_bindings, b6, lookup_bind_same'])]
      change execStmtList oracle escrowFields (setWB s0 w0 b7) _ = _
      rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b7, lookup_bind_same'])]
  obtain ⟨b7, htid7, hstep_proof⟩ := hproof_pass
  let b8 := bindValue b7 "_verity_slice_tmp_7" 0
  let b9 := bindValue b8 "escrow" escrow
  let b10 := bindValue b9 "_verity_slice_tmp_8" 1
  let b11 := bindValue b10 "_verity_slice_tmp_9" 1
  let b11' := bindValue b11 "_verity_slice_tmp_9" 1
  let b12 := bindValue b11' "_verity_slice_tmp_10" 1
  have htid12 : lookupValue b12 "taskId" = tid := by
    simp only [b12, b11', b11, b10, b9, b8, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid7]
  have hesc12 : lookupValue b12 "escrow" = escrow := by
    simp only [b12, b11', b11, b10, lookup_bind_ite, String.reduceEq, ↓reduceIte, b9]
  let wState := w0.modifyPhysicalSlots [taskSlot oracle tid 1]
    (fun cur => Uint256.ofNat (packedWordWrite cur.val 6 { offset := 160, width := 8 }))
  let wCred := applyCredits oracle wState [(client, escrow)]
  have hcli_state : taskClient oracle wState tid = client := by
    have hne : taskSlot oracle tid 1 ≠ taskSlot oracle tid 0 := fun h =>
      (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid tid 1 0 (by decide) (by decide) h).2
    simp only [wState, taskClient, modifySlot_other _ _ _ _ hne]; rfl
  have hw_state_cli : withdrawableVal oracle wState client = withdrawableVal oracle before client := by
    simp only [wState, withdrawableVal,
      modifySlot_other _ _ _ _ (hcol.withdrawable_ne_task client tid 1 (by decide)).symm]; rfl
  obtain ⟨bCred, hbCred_other, hcred_step⟩ := fwd_credit_wb (oracle := oracle) (s := s0) (w := wState) (b := b12)
    (addrExpr := .structMember "_tasks" (.param "taskId") "client")
    (vAddrRaw := "_verity_slice_tmp_11") (vAmtSrc := "escrow") (vAmt := "_verity_slice_tmp_13")
    (vMask := "_verity_slice_tmp_12") (vCur := "_verity_slice_tmp_14") (vNew := "_verity_slice_tmp_15")
    (show evalExpr oracle escrowFields (setWB s0 wState b12) (.structMember "_tasks" (.param "taskId") "client") = some client by
      rw [evalExpr_structMember_tasks_client oracle _ _ tid (by simp [evalExpr_param, htid12]), setWB_world, hcli_state])
    hcli_lt hesc12 (by rw [hw_state_cli]; exact hovf_cli)
    (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide)
  have htidC : lookupValue bCred "taskId" = tid :=
    (hbCred_other "taskId" (by decide) (by decide) (by decide) (by decide) (by decide)).trans htid12
  have hescC : lookupValue bCred "escrow" = escrow :=
    (hbCred_other "escrow" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hesc12
  have hcli_cred : taskClient oracle wCred tid = client := by
    simp only [wCred, taskClient]
    rw [applyCredits_preserves_other_slot oracle wState [(client, escrow)] (taskSlot oracle tid 0)
      (fun p _ => hcol.withdrawable_ne_task p.1 tid 0 (by decide))]
    exact hcli_state
  let b16 := bindValue bCred "_verity_slice_tmp_16" client
  let b17 := bindValue b16 "_verity_slice_tmp_17" escrow
  let b18 := bindValue b17 "_verity_slice_tmp_18" escrow
  let wEmit : Verity.ContractState := { wCred with
    events := wCred.events ++ [{ name := "TaskCancelled", args := valuesAsEventArgs [tid, client, escrow], indexedArgs := [] }] }
  have hfull :
      executeBody oracle escrowFields before bindings (escrowFn 23).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) =
        .ok ⟨true, [], wEmit⟩ := by
    rw [executeBody_eq_finishFrame]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 bindings) (escrowFn 23).body) = _
    rw [cancelTask_body_eq]
    rw [fwd_abi_guard_pass (idx := 0) (bound := 18446744073709551616) (by decide) (by decide)
      (by exact hclean)]
    rw [hstep_st]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b4)
      (_ :: _ :: _ :: _ :: _ :: (escrowFn 23).body.drop 13)) = _
    rw [hstep_proof]
    have hdrop13 : (escrowFn 23).body.drop 13 =
        [ .letVar "_verity_slice_tmp_7" (.logicalNot (.eq (.bitAnd .caller (.literal addrMask)) (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)))),
          .ite (.localVar "_verity_slice_tmp_7") [.requireError (.literal 0) "NotParticipant" []] [],
          .letVar "escrow" (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)),
          .letVar "_verity_slice_tmp_8" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "paymentWei") (.literal u128Mask)) (.literal 0)),
          .letVar "_verity_slice_tmp_9" (.localVar "_verity_slice_tmp_8"),
          .ite (.localVar "_verity_slice_tmp_8") [.assignVar "_verity_slice_tmp_9" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "feeWei") (.literal u128Mask)) (.literal 0))] [],
          .letVar "_verity_slice_tmp_10" (.localVar "_verity_slice_tmp_9"),
          .ite (.localVar "_verity_slice_tmp_10") [] [.panicCode (.literal 1)],
          .setStructMember "_tasks" (.param "taskId") "state" (.literal 6),
          .letVar "_verity_slice_tmp_11" (.structMember "_tasks" (.param "taskId") "client"),
          .letVar "_verity_slice_tmp_13" (.localVar "escrow"),
          .letVar "_verity_slice_tmp_12" (.bitAnd (.localVar "_verity_slice_tmp_11") (.literal addrMask)),
          .letVar "_verity_slice_tmp_14" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_12") "__solidity_value"),
          .letVar "_verity_slice_tmp_15" (.literal 0),
          .ite (.lt (.add (.localVar "_verity_slice_tmp_14") (.localVar "_verity_slice_tmp_13")) (.localVar "_verity_slice_tmp_14"))
            [.panic .arithmeticOverflow]
            [.assignVar "_verity_slice_tmp_15" (.add (.localVar "_verity_slice_tmp_14") (.localVar "_verity_slice_tmp_13"))],
          .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_12") "__solidity_value" (.localVar "_verity_slice_tmp_15"),
          .letVar "_verity_slice_tmp_16" (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)),
          .letVar "_verity_slice_tmp_17" (.bitAnd (.localVar "escrow") (.literal u128Mask)),
          .letVar "_verity_slice_tmp_18" (.bitAnd (.localVar "_verity_slice_tmp_17") (.literal u128Mask)),
          .emit "TaskCancelled" [.param "taskId", .localVar "_verity_slice_tmp_16", .localVar "_verity_slice_tmp_18"],
          .stop ] := rfl
    rw [hdrop13]
    have hev7 : evalExpr oracle escrowFields (setWB s0 w0 b7)
        (.logicalNot (.eq (.bitAnd .caller (.literal addrMask)) (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)))) = some 0 := by
      rw [evalExpr_logicalNot (evalExpr_eq
        (evalExpr_bitAnd (evalExpr_caller _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
        (evalExpr_bitAnd (evalExpr_structMember_tasks_client oracle _ _ tid (by simp [evalExpr_param, htid7]))
          (evalExpr_literal_lt _ _ _ (by decide))))]
      simp only [setWB_world, show w0.sender.val = client from hcaller,
        show taskClient oracle w0 tid = client from rfl, bitAnd_addrMask_eq hcli_lt]; decide
    rw [step_letVar hev7]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b8) _) = _
    rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b8, lookup_bind_same'])]
    have heve : evalExpr oracle escrowFields (setWB s0 w0 b8)
        (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)) = some escrow := by
      rw [evalExpr_bitAnd (evalExpr_structMember_tasks_escrowWei oracle _ _ tid
        (by simp only [evalExpr_param, setWB_bindings, b8, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid7]))
        (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_world, show taskEscrow oracle w0 tid = escrow from rfl, bitAnd_u128Mask_eq hesc_lt]
    rw [step_letVar heve]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b9) _) = _
    have hevp : evalExpr oracle escrowFields (setWB s0 w0 b9)
        (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "paymentWei") (.literal u128Mask)) (.literal 0)) = some 1 := by
      rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_structMember_tasks_paymentWei oracle _ _ tid
        (by simp only [evalExpr_param, setWB_bindings, b9, b8, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid7]))
        (evalExpr_literal_lt _ _ _ (by decide))) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_world, show taskPayment oracle w0 tid = taskPayment oracle before tid from rfl, hpf0.1]; decide
    rw [step_letVar hevp]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b10) _) = _
    rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b10) (.localVar "_verity_slice_tmp_8") = some 1 by
      simp only [evalExpr_localVar, setWB_bindings, b10, lookup_bind_same'])]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b11) _) = _
    have hevf : evalExpr oracle escrowFields (setWB s0 w0 b11)
        (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "feeWei") (.literal u128Mask)) (.literal 0)) = some 1 := by
      rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_structMember_tasks_feeWei oracle _ _ tid
        (by simp only [evalExpr_param, setWB_bindings, b11, b10, b9, b8, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid7]))
        (evalExpr_literal_lt _ _ _ (by decide))) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_world, show taskFee oracle w0 tid = taskFee oracle before tid from rfl, hpf0.2]; decide
    rw [fwd_ite_true_seq (by simp only [evalExpr_localVar, setWB_bindings, b11,
      lookup_bind_ite, String.reduceEq, ↓reduceIte, b10]) one_ne_zero (by rw [step_assignVar hevf]; rfl)]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b11') _) = _
    rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b11') (.localVar "_verity_slice_tmp_9") = some 1 by
      simp only [evalExpr_localVar, setWB_bindings, b11', lookup_bind_same'])]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b12) _) = _
    rw [fwd_ite_empty_then_true (by simp only [evalExpr_localVar, setWB_bindings, b12, lookup_bind_same']) one_ne_zero]
    rw [step_setTaskState_wb (k := tid) (v := 6) (by simp [evalExpr_param, htid12]) (evalExpr_literal_lt _ _ _ (by decide))]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wState b12) _) = _
    rw [hcred_step]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wCred bCred) _) = _
    have hev16 : evalExpr oracle escrowFields (setWB s0 wCred bCred)
        (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) = some client := by
      rw [evalExpr_bitAnd (evalExpr_structMember_tasks_client oracle _ _ tid (by simp [evalExpr_param, htidC]))
        (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_world, hcli_cred, bitAnd_addrMask_eq hcli_lt]
    rw [step_letVar hev16]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wCred b16) _) = _
    have hev17 : evalExpr oracle escrowFields (setWB s0 wCred b16)
        (.bitAnd (.localVar "escrow") (.literal u128Mask)) = some escrow := by
      rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, b16, lookup_bind_ite, String.reduceEq, ↓reduceIte, hescC, bitAnd_u128Mask_eq hesc_lt]
    rw [step_letVar hev17]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wCred b17) _) = _
    have hev18 : evalExpr oracle escrowFields (setWB s0 wCred b17)
        (.bitAnd (.localVar "_verity_slice_tmp_17") (.literal u128Mask)) = some escrow := by
      rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, b17, lookup_bind_same', bitAnd_u128Mask_eq hesc_lt]
    rw [step_letVar hev18]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wCred b18) _) = _
    have hemit : execStmtList oracle escrowFields (setWB s0 wCred b18)
        [.emit "TaskCancelled" [.param "taskId", .localVar "_verity_slice_tmp_16", .localVar "_verity_slice_tmp_18"], .stop] =
        execStmtList oracle escrowFields (setWB s0 wEmit b18) [.stop] := by
      simp only [execStmtList, execStmt, evalExprList, evalExpr_param, evalExpr_localVar,
        Bind.bind, Option.bind, Pure.pure, setWB_bindings, b18, b17, b16,
        lookup_bind_ite, String.reduceEq, ↓reduceIte, htidC]; rfl
    rw [hemit, fwd_stop, finishFrame_stop_observed]; rfl
  have hemit_sto : ∀ sl, wEmit.storage sl = wCred.storage sl := fun _ => rfl
  have hsol_post := solvency_preserved_by_settlement oracle hcol
    (w0 := before) (wPre := w0) (wFinal := wEmit) (tid := tid) (newSt := 6)
    (credits := [(client, escrow)])
    hlive.solvent htid64 hc_ne0 (by decide) (by decide) hsol0
    (fun p hp => by simp at hp; subst hp; exact hcli_lt)
    (by simp [htae, htab])
    (SolvencyStateEq.of_storage_eq rfl hemit_sto)
  have hnoovf_st : ∀ a, a < 2 ^ 160 → withdrawableVal oracle wState a + creditSum a [(client, escrow)] < 2 ^ 256 := by
    intro a ha
    have hwa : withdrawableVal oracle wState a = withdrawableVal oracle before a := by
      simp only [wState, withdrawableVal,
        modifySlot_other _ _ _ _ (hcol.withdrawable_ne_task a tid 1 (by decide)).symm]; rfl
    rw [hwa]
    have hle := creditSum_le_total a [(client, escrow)]
    have h2 := solvency_credit_no_overflow hlive.solvent htid64 hc_ne0 ha
    rw [htae, htab] at h2; simp at hle; omega
  have hw_emit_all : ∀ a, a < 2 ^ 160 →
      withdrawableVal oracle wEmit a = withdrawableVal oracle before a + (if client = a then escrow else 0) := by
    intro a ha
    rw [show withdrawableVal oracle wEmit a = withdrawableVal oracle wCred a by simp [withdrawableVal, hemit_sto]]
    rw [applyCredits_withdrawable oracle hcol wState [(client, escrow)]
      (fun p hp => by simp at hp; subst hp; exact hcli_lt) hnoovf_st a ha,
      creditSum_cons, creditSum_nil, Nat.add_zero]
    have hwa : withdrawableVal oracle wState a = withdrawableVal oracle before a := by
      simp only [wState, withdrawableVal,
        modifySlot_other _ _ _ _ (hcol.withdrawable_ne_task a tid 1 (by decide)).symm]; rfl
    rw [hwa]
  refine ⟨⟨true, [], wEmit⟩, hfull, rfl, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, hsol_post.1⟩
  · simp only [taskState, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState [(client, escrow)] (taskSlot oracle tid 1)
      (fun p _ => hcol.withdrawable_ne_task p.1 tid 1 (by decide))]
    have hlt6 : ∀ x, packedWordWrite x 6 { offset := 160, width := 8 } < 2 ^ 256 := fun _ => (Uint256.or _ _).isLt
    simp only [wState, modifySlot_same, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
      Nat.mod_eq_of_lt (hlt6 _), readPacked_packedWordWrite_same _ 6 { offset := 160, width := 8 } (by decide)]
    decide
  · rw [hw_emit_all client hcli_lt, if_pos rfl]
  · intro a ha hne; rw [hw_emit_all a ha, if_neg (Ne.symm hne), Nat.add_zero]
  · intro id hid hne_id
    simp only [taskState, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState [(client, escrow)] (taskSlot oracle id 1)
      (fun p _ => hcol.withdrawable_ne_task p.1 id 1 (by decide))]
    have hne_s : taskSlot oracle tid 1 ≠ taskSlot oracle id 1 := by
      intro hEq; have hm := (hcol.task_inj tid id 1 1 (by decide) (by decide) hEq).1
      rw [Nat.mod_eq_of_lt htid64, Nat.mod_eq_of_lt hid] at hm; exact hne_id hm.symm
    simp only [wState, modifySlot_other _ _ _ _ hne_s]; rfl
  · intro id _
    simp only [taskClient, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState [(client, escrow)] (taskSlot oracle id 0)
      (fun p _ => hcol.withdrawable_ne_task p.1 id 0 (by decide))]
    have hne_s : taskSlot oracle tid 1 ≠ taskSlot oracle id 0 := fun h =>
      (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid id 1 0 (by decide) (by decide) h).2
    simp only [wState, modifySlot_other _ _ _ _ hne_s]; rfl
  · intro id _
    simp only [taskEscrow, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState [(client, escrow)] (taskSlot oracle id 2)
      (fun p _ => hcol.withdrawable_ne_task p.1 id 2 (by decide))]
    have hne_s : taskSlot oracle tid 1 ≠ taskSlot oracle id 2 := fun h =>
      (by decide : (1 : Nat) ≠ 2) (hcol.task_inj tid id 1 2 (by decide) (by decide) h).2
    simp only [wState, modifySlot_other _ _ _ _ hne_s]; rfl
  · intro id _
    simp only [taskBond, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState [(client, escrow)] (taskSlot oracle id 11)
      (fun p _ => hcol.withdrawable_ne_task p.1 id 11 (by decide))]
    have hne_s : taskSlot oracle tid 1 ≠ taskSlot oracle id 11 := fun h =>
      (by decide : (1 : Nat) ≠ 11) (hcol.task_inj tid id 1 11 (by decide) (by decide) h).2
    simp only [wState, modifySlot_other _ _ _ _ hne_s]; rfl
  · simp only [nextTaskIdVal, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState [(client, escrow)] 5
      (fun p _ => (hcol.scalar_ne_withdrawable 5 p.1 (by simp [isScalarSlot])).symm)]
    simp only [wState, modifySlot_other _ _ _ _
      (hcol.scalar_ne_task 5 tid 1 (by simp [isScalarSlot]) (by decide)).symm]; rfl
  · change wCred.selfBalance = before.selfBalance
    rw [applyCredits_selfBalance]; rfl
  · change wCred.thisAddress = before.thisAddress
    rw [applyCredits_thisAddress]; rfl
  · simp only [reentrancyLockVal, hemit_sto]
    rw [applyCredits_preserves_other_slot oracle wState [(client, escrow)] rawReentrancyLockSlot
      (fun p _ => (hcol.scalar_ne_withdrawable rawReentrancyLockSlot p.1 (by simp [isScalarSlot])).symm)]
    simp only [wState, modifySlot_other _ _ _ _
      (hcol.scalar_ne_task rawReentrancyLockSlot tid 1 (by simp [isScalarSlot]) (by decide)).symm]; rfl
  · simpa using hsol_post.2.1
  · simpa [htae] using hsol_post.2.2.1
  · simpa [htab] using hsol_post.2.2.2

/-! ### `finalizeTask` (`escrowFn 34`) — Permissionless Settlement Liveness in `Verified (3)` -/

/-- Exact postcondition for `finalizeTask(tid)` (`Verified (3)` -> `Finalized (4)`),
    handling arbitrary recipient aliasing among `{worker, treasury, client}` with zero dust. -/
def VerifiedSettlementPost (oracle : DenoteOracle) (before after : Verity.ContractState)
    (tid : Nat) : Prop :=
  let worker := taskWorker oracle before tid
  let treasury := treasuryAddr before
  let client := taskClient oracle before tid
  let escrow := taskEscrow oracle before tid
  let payment := taskPayment oracle before tid
  let fee := taskFee oracle before tid
  let remainder := escrow - payment - fee
  let credits : List (Nat × Nat) := [(worker, payment), (treasury, fee), (client, remainder)]
  taskState oracle after tid = 4 ∧
  (∀ a, a < 2 ^ 160 →
    withdrawableVal oracle after a = withdrawableVal oracle before a + creditSum a credits) ∧
  (∀ id, id < 2 ^ 64 → id ≠ tid →
    taskState oracle after id = taskState oracle before id) ∧
  (∀ id, id < 2 ^ 64 → taskClient oracle after id = taskClient oracle before id) ∧
  (∀ id, id < 2 ^ 64 → taskEscrow oracle after id = taskEscrow oracle before id) ∧
  (∀ id, id < 2 ^ 64 → taskBond oracle after id = taskBond oracle before id) ∧
  nextTaskIdVal after = nextTaskIdVal before ∧
  after.selfBalance = before.selfBalance ∧
  after.thisAddress = before.thisAddress ∧
  reentrancyLockVal after = reentrancyLockVal before ∧
  totalWithdrawable oracle after = totalWithdrawable oracle before + escrow ∧
  totalActiveEscrow oracle after + escrow = totalActiveEscrow oracle before ∧
  totalActiveBond oracle after = totalActiveBond oracle before ∧
  SolvencyInvariant oracle after

private theorem finalizeTask_body_eq :
    (escrowFn 34).body =
      [ .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty],
        .letVar "_verity_slice_tmp_0" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_0") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_1" (.structMember "_tasks" (.param "taskId") "state"),
        .ite (.lt (.localVar "_verity_slice_tmp_1") (.literal 9)) [] [.panicCode (.literal 33)],
        .letVar "_verity_slice_tmp_2" (.bitAnd (.localVar "_verity_slice_tmp_1") (.literal 255)),
        .letVar "_verity_slice_tmp_3" (.logicalNot (.eq (.localVar "_verity_slice_tmp_2") (.literal 3))),
        .ite (.localVar "_verity_slice_tmp_3") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_4" (.le .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "challengeDeadline") (.literal u64Mask))),
        .ite (.localVar "_verity_slice_tmp_4") [.requireError (.literal 0) "DeadlineNotReached" []] [],
        .letVar "escrow" (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)),
        .letVar "payment" (.bitAnd (.structMember "_tasks" (.param "taskId") "paymentWei") (.literal u128Mask)),
        .letVar "fee" (.bitAnd (.structMember "_tasks" (.param "taskId") "feeWei") (.literal u128Mask)),
        .letVar "_verity_slice_tmp_5" (.literal 0),
        .ite (.lt (.localVar "escrow") (.localVar "payment")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_5" (.sub (.localVar "escrow") (.localVar "payment"))],
        .letVar "_verity_slice_tmp_6" (.localVar "_verity_slice_tmp_5"),
        .letVar "_verity_slice_tmp_7" (.literal 0),
        .ite (.lt (.localVar "_verity_slice_tmp_6") (.localVar "fee")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_7" (.sub (.localVar "_verity_slice_tmp_6") (.localVar "fee"))],
        .letVar "remainder" (.localVar "_verity_slice_tmp_7"),
        .letVar "_verity_slice_tmp_8" (.literal 0),
        .ite (.lt (.add (.localVar "payment") (.localVar "fee")) (.localVar "payment")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_8" (.add (.localVar "payment") (.localVar "fee"))],
        .letVar "_verity_slice_tmp_9" (.localVar "_verity_slice_tmp_8"),
        .letVar "_verity_slice_tmp_10" (.literal 0),
        .ite (.lt (.add (.localVar "_verity_slice_tmp_9") (.localVar "remainder")) (.localVar "_verity_slice_tmp_9")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_10" (.add (.localVar "_verity_slice_tmp_9") (.localVar "remainder"))],
        .letVar "_verity_slice_tmp_11" (.localVar "_verity_slice_tmp_10"),
        .letVar "_verity_slice_tmp_12" (.eq (.localVar "_verity_slice_tmp_11") (.localVar "escrow")),
        .ite (.localVar "_verity_slice_tmp_12") [] [.panicCode (.literal 1)],
        .setStructMember "_tasks" (.param "taskId") "state" (.literal 4),
        .letVar "_verity_slice_tmp_13" (.structMember "_tasks" (.param "taskId") "worker"),
        .letVar "_verity_slice_tmp_15" (.localVar "payment"),
        .letVar "_verity_slice_tmp_14" (.bitAnd (.localVar "_verity_slice_tmp_13") (.literal addrMask)),
        .letVar "_verity_slice_tmp_16" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_14") "__solidity_value"),
        .letVar "_verity_slice_tmp_17" (.literal 0),
        .ite (.lt (.add (.localVar "_verity_slice_tmp_16") (.localVar "_verity_slice_tmp_15")) (.localVar "_verity_slice_tmp_16")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_17" (.add (.localVar "_verity_slice_tmp_16") (.localVar "_verity_slice_tmp_15"))],
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_14") "__solidity_value" (.localVar "_verity_slice_tmp_17"),
        .letVar "_verity_slice_tmp_18" (.storage "treasury"),
        .letVar "_verity_slice_tmp_20" (.localVar "fee"),
        .letVar "_verity_slice_tmp_19" (.bitAnd (.localVar "_verity_slice_tmp_18") (.literal addrMask)),
        .letVar "_verity_slice_tmp_21" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_19") "__solidity_value"),
        .letVar "_verity_slice_tmp_22" (.literal 0),
        .ite (.lt (.add (.localVar "_verity_slice_tmp_21") (.localVar "_verity_slice_tmp_20")) (.localVar "_verity_slice_tmp_21")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_22" (.add (.localVar "_verity_slice_tmp_21") (.localVar "_verity_slice_tmp_20"))],
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_19") "__solidity_value" (.localVar "_verity_slice_tmp_22"),
        .letVar "_verity_slice_tmp_23" (.structMember "_tasks" (.param "taskId") "client"),
        .letVar "_verity_slice_tmp_25" (.localVar "remainder"),
        .letVar "_verity_slice_tmp_24" (.bitAnd (.localVar "_verity_slice_tmp_23") (.literal addrMask)),
        .letVar "_verity_slice_tmp_26" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_24") "__solidity_value"),
        .letVar "_verity_slice_tmp_27" (.literal 0),
        .ite (.lt (.add (.localVar "_verity_slice_tmp_26") (.localVar "_verity_slice_tmp_25")) (.localVar "_verity_slice_tmp_26")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_27" (.add (.localVar "_verity_slice_tmp_26") (.localVar "_verity_slice_tmp_25"))],
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_24") "__solidity_value" (.localVar "_verity_slice_tmp_27"),
        .letVar "_verity_slice_tmp_28" (.bitAnd (.structMember "_tasks" (.param "taskId") "worker") (.literal addrMask)),
        .letVar "_verity_slice_tmp_29" (.bitAnd (.localVar "payment") (.literal u128Mask)),
        .letVar "_verity_slice_tmp_30" (.bitAnd (.localVar "_verity_slice_tmp_29") (.literal u128Mask)),
        .letVar "_verity_slice_tmp_31" (.bitAnd (.localVar "fee") (.literal u128Mask)),
        .letVar "_verity_slice_tmp_32" (.bitAnd (.localVar "_verity_slice_tmp_31") (.literal u128Mask)),
        .emit "TaskFinalized" [.param "taskId", .localVar "_verity_slice_tmp_28", .localVar "_verity_slice_tmp_30", .localVar "_verity_slice_tmp_32"],
        .stop ] := rfl

/-- Status `Verified (3)` Liveness: once `block.timestamp > challengeDeadline`, permissionless
    `finalizeTask(tid)` ALWAYS succeeds (for ANY caller, ANY pause status, and ARBITRARY
    aliasing among `worker`, `treasury`, and `client`), transitions to `Finalized (4)`, and
    settles 100% of `escrowWei` (`payment + fee + remainder == escrow`, zero dust lost). -/
theorem finalizeTask_live_verified (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hlive : EscrowLivenessState oracle before (lookupValue bindings "taskId"))
    (hclean : wordNormalize (before.calldata.getD 0 0) < 2 ^ 64)
    (hst : taskState oracle before (lookupValue bindings "taskId") = 3)
    (htime : taskChallengeDeadline oracle before (lookupValue bindings "taskId") < before.blockTimestamp.val) :
    ∃ res : FrameResult,
      executeBody oracle escrowFields before bindings (escrowFn 34).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok res ∧
      res.success = true ∧
      VerifiedSettlementPost oracle before res.world (lookupValue bindings "taskId") := by
  let tid := lookupValue bindings "taskId"
  let worker := taskWorker oracle before tid
  let treasury := treasuryAddr before
  let client := taskClient oracle before tid
  let escrow := taskEscrow oracle before tid
  let payment := taskPayment oracle before tid
  let fee := taskFee oracle before tid
  let remainder := escrow - payment - fee
  let credits : List (Nat × Nat) := [(worker, payment), (treasury, fee), (client, remainder)]
  have htid64 : tid < 2 ^ 64 := hlive.task_wf.tid_lt
  have hc_ne0 : client ≠ 0 := hlive.task_wf.client_ne0
  have hwkr_lt : worker < 2 ^ 160 := taskWorker_lt oracle before tid
  have htr_lt : treasury < 2 ^ 160 := treasuryAddr_lt before
  have hcli_lt : client < 2 ^ 160 := taskClient_lt oracle before tid
  have hesc_lt : escrow < 2 ^ 128 := taskEscrow_lt oracle before tid
  have hpay_lt : payment < 2 ^ 128 := taskPayment_lt oracle before tid
  have hfee_lt : fee < 2 ^ 128 := taskFee_lt oracle before tid
  have hpf_le : payment + fee ≤ escrow := hlive.task_wf.post_verify_le (Or.inl hst)
  have hcons : payment + fee + remainder = escrow := by omega
  have htae : taskActiveEscrow oracle before tid = escrow := by
    have ha : isActiveEscrowState (taskState oracle before tid) = true := hlive.task_wf.active_state
    simp only [taskActiveEscrow, ha, ↓reduceIte]; rfl
  have htab : taskActiveBond oracle before tid = 0 := by
    have hne5 : taskState oracle before tid ≠ 5 := by change taskState oracle before tid = 3 at hst; omega
    simp only [taskActiveBond, beq_false_of_ne hne5]; rfl
  have hcred_lt : ∀ p ∈ credits, p.1 < 2 ^ 160 := by
    intro p hp; simp only [credits, List.mem_cons, List.not_mem_nil, or_false] at hp
    rcases hp with rfl | rfl | rfl <;> assumption
  have hcred_sum_eq : (credits.map Prod.snd).sum = escrow := by
    simp only [credits, List.map_cons, List.map_nil, List.sum_cons, List.sum_nil, Nat.add_zero]; omega
  let w0 := beginTransaction before
  let s0 := initDenoteState w0 bindings byteCalls immutables
  have hsol0 : SolvencyStateEq oracle before w0 := SolvencyStateEq.of_storage_eq rfl (fun _ => rfl)
  -- Step 1..7: task exists & state == 3
  obtain ⟨b4, hb4_other, hstep_st⟩ := fwd_task_exists_and_state_wb (oracle := oracle) (s := s0) (w := w0)
    (b := bindings) (tid := tid) (expectedSt := 3) rfl hc_ne0 hst (by decide)
  have htid4 : lookupValue b4 "taskId" = tid := hb4_other "taskId" (by decide) (by decide) (by decide) (by decide)
  -- Step 8..12: deadline check + read escrow, payment, fee
  let b5 := bindValue b4 "_verity_slice_tmp_4" 0
  let b6 := bindValue b5 "escrow" escrow
  let b7 := bindValue b6 "payment" payment
  let b8 := bindValue b7 "fee" fee
  have htid8 : lookupValue b8 "taskId" = tid := by
    simp only [b8, b7, b6, b5, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4]
  have hesc8 : lookupValue b8 "escrow" = escrow := by
    simp only [b8, b7, lookup_bind_ite, String.reduceEq, ↓reduceIte, b6]
  have hpay8 : lookupValue b8 "payment" = payment := by
    simp only [b8, lookup_bind_ite, String.reduceEq, ↓reduceIte, b7]
  have hfee8 : lookupValue b8 "fee" = fee := lookup_bind_same' _ _ _
  -- Step 13..18: checked subtractions -> remainder
  obtain ⟨b9, hb9_val, hb9_other, hsub1⟩ := fwd_checked_sub_wb (oracle := oracle) (s := s0) (w := w0) (b := b8)
    (vA := "escrow") (vB := "payment") (vOut := "_verity_slice_tmp_5") (vAlias := "_verity_slice_tmp_6")
    hesc8 hpay8 (by omega) (by omega) (by decide) (by decide)
  have hfee9 : lookupValue b9 "fee" = fee := (hb9_other "fee" (by decide) (by decide)).trans hfee8
  obtain ⟨b10, hb10_val, hb10_other, hsub2⟩ := fwd_checked_sub_wb (oracle := oracle) (s := s0) (w := w0) (b := b9)
    (vA := "_verity_slice_tmp_6") (vB := "fee") (vOut := "_verity_slice_tmp_7") (vAlias := "remainder")
    hb9_val hfee9 (by omega) (by omega) (by decide) (by decide)
  have htid10 : lookupValue b10 "taskId" = tid :=
    (hb10_other "taskId" (by decide) (by decide)).trans ((hb9_other "taskId" (by decide) (by decide)).trans htid8)
  have hesc10 : lookupValue b10 "escrow" = escrow :=
    (hb10_other "escrow" (by decide) (by decide)).trans ((hb9_other "escrow" (by decide) (by decide)).trans hesc8)
  have hpay10 : lookupValue b10 "payment" = payment :=
    (hb10_other "payment" (by decide) (by decide)).trans ((hb9_other "payment" (by decide) (by decide)).trans hpay8)
  have hfee10 : lookupValue b10 "fee" = fee :=
    (hb10_other "fee" (by decide) (by decide)).trans hfee9
  -- Step 19..26: assert payment + fee + remainder == escrow
  obtain ⟨b11, hb11_other, hcons_step⟩ := fwd_assert_escrow_conservation_wb (oracle := oracle) (s := s0)
    (w := w0) (b := b10) hesc10 hpay10 hfee10 hb10_val (by omega) hcons
  have htid11 : lookupValue b11 "taskId" = tid :=
    (hb11_other "taskId" (by decide) (by decide) (by decide) (by decide) (by decide)).trans htid10
  have hpay11 : lookupValue b11 "payment" = payment :=
    (hb11_other "payment" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hpay10
  have hfee11 : lookupValue b11 "fee" = fee :=
    (hb11_other "fee" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hfee10
  have hrem11 : lookupValue b11 "remainder" = remainder :=
    (hb11_other "remainder" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hb10_val
  -- Step 27..48: set state := 4 + 3-way aliasing-safe credits!
  let wState := setTaskStateWorld oracle w0 tid 4
  let w1 := creditOne oracle wState worker payment
  let w2 := creditOne oracle w1 treasury fee
  let w3 := creditOne oracle w2 client remainder
  have hw3_eq_cred : w3 = applyCredits oracle wState credits := rfl
  -- Overflow-freedom for every intermediate credit (even under full aliasing!)
  have hw_st_eq : ∀ a, withdrawableVal oracle wState a = withdrawableVal oracle before a := by
    intro a; simp only [wState, withdrawableVal,
      setTaskStateWorld_storage_other _ _ _ _ _ (hcol.withdrawable_ne_task a tid 1 (by decide)).symm]; rfl
  have hovf_all : ∀ a, a < 2 ^ 160 → withdrawableVal oracle wState a + escrow < 2 ^ 256 := by
    intro a ha; rw [hw_st_eq a]
    have h := solvency_credit_no_overflow hlive.solvent htid64 hc_ne0 ha
    rw [htae, htab] at h; omega
  have hovf1 : withdrawableVal oracle wState worker + payment < 2 ^ 256 :=
    Nat.lt_of_le_of_lt (Nat.add_le_add_left (by omega : payment ≤ escrow) _) (hovf_all worker hwkr_lt)
  have hw1_val : ∀ a, a < 2 ^ 160 →
      withdrawableVal oracle w1 a = withdrawableVal oracle wState a + (if worker = a then payment else 0) :=
    fun a ha => withdrawableVal_creditOne oracle hcol wState hwkr_lt ha hovf1
  have hovf2 : withdrawableVal oracle w1 treasury + fee < 2 ^ 256 := by
    rw [hw1_val treasury htr_lt]
    exact add_ite_lt (worker = treasury)
      (Nat.lt_of_le_of_lt (Nat.add_le_add_left hpf_le _) (hovf_all treasury htr_lt))
  have hw2_val : ∀ a, a < 2 ^ 160 →
      withdrawableVal oracle w2 a =
        withdrawableVal oracle wState a + ((if worker = a then payment else 0) + (if treasury = a then fee else 0)) := by
    intro a ha
    rw [withdrawableVal_creditOne oracle hcol w1 htr_lt ha hovf2, hw1_val a ha, Nat.add_assoc]
  have hovf3 : withdrawableVal oracle w2 client + remainder < 2 ^ 256 := by
    rw [hw2_val client hcli_lt]
    exact add_ite2_lt (worker = client) (treasury = client)
      (by rw [hcons]; exact hovf_all client hcli_lt)
  -- Helper reads of taskWorker, treasuryAddr, taskClient across wState/w1/w2/w3
  have hwkr_st : taskWorker oracle wState tid = worker :=
    setTaskStateWorld_taskWorker_same oracle w0 tid 4
  have htr_w1 : treasuryAddr w1 = treasury := by
    simp only [w1, treasuryAddr, creditOne_storage_other _ _ _ _ _ (hcol.scalar_ne_withdrawable 8 worker (by simp [isScalarSlot])).symm,
      wState, setTaskStateWorld_storage_other _ _ _ _ _ (hcol.scalar_ne_task 8 tid 1 (by simp [isScalarSlot]) (by decide)).symm]; rfl
  have hcli_w2 : taskClient oracle w2 tid = client := by
    have hne0 : taskSlot oracle tid 1 ≠ taskSlot oracle tid 0 := fun h =>
      (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid tid 1 0 (by decide) (by decide) h).2
    simp only [w2, w1, taskClient,
      creditOne_storage_other _ _ _ _ _ (hcol.withdrawable_ne_task treasury tid 0 (by decide)),
      creditOne_storage_other _ _ _ _ _ (hcol.withdrawable_ne_task worker tid 0 (by decide)),
      wState, setTaskStateWorld_storage_other _ _ _ _ _ hne0]; rfl
  have hwkr_w3 : taskWorker oracle w3 tid = worker := by
    simp only [w3, hw3_eq_cred, taskWorker]
    rw [applyCredits_preserves_other_slot oracle wState credits (taskSlot oracle tid 1)
      (fun p _ => hcol.withdrawable_ne_task p.1 tid 1 (by decide))]
    exact hwkr_st
  -- Forward-step the 3 credits!
  obtain ⟨bC1, hbC1_other, hcred1⟩ := fwd_credit_wb (oracle := oracle) (s := s0) (w := wState) (b := b11)
    (addrExpr := .structMember "_tasks" (.param "taskId") "worker")
    (vAddrRaw := "_verity_slice_tmp_13") (vAmtSrc := "payment") (vAmt := "_verity_slice_tmp_15")
    (vMask := "_verity_slice_tmp_14") (vCur := "_verity_slice_tmp_16") (vNew := "_verity_slice_tmp_17")
    (by rw [evalExpr_structMember_tasks_worker oracle _ _ tid (by simp [evalExpr_param, htid11]), setWB_world, hwkr_st])
    hwkr_lt hpay11 hovf1
    (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide)
  have htidC1 : lookupValue bC1 "taskId" = tid :=
    (hbC1_other "taskId" (by decide) (by decide) (by decide) (by decide) (by decide)).trans htid11
  have hpayC1 : lookupValue bC1 "payment" = payment :=
    (hbC1_other "payment" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hpay11
  have hfeeC1 : lookupValue bC1 "fee" = fee :=
    (hbC1_other "fee" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hfee11
  have hremC1 : lookupValue bC1 "remainder" = remainder :=
    (hbC1_other "remainder" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hrem11
  obtain ⟨bC2, hbC2_other, hcred2⟩ := fwd_credit_wb (oracle := oracle) (s := s0) (w := w1) (b := bC1)
    (addrExpr := .storage "treasury")
    (vAddrRaw := "_verity_slice_tmp_18") (vAmtSrc := "fee") (vAmt := "_verity_slice_tmp_20")
    (vMask := "_verity_slice_tmp_19") (vCur := "_verity_slice_tmp_21") (vNew := "_verity_slice_tmp_22")
    (by rw [evalExpr_storage_treasury, setWB_world, htr_w1])
    htr_lt hfeeC1 hovf2
    (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide)
  have htidC2 : lookupValue bC2 "taskId" = tid :=
    (hbC2_other "taskId" (by decide) (by decide) (by decide) (by decide) (by decide)).trans htidC1
  have hpayC2 : lookupValue bC2 "payment" = payment :=
    (hbC2_other "payment" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hpayC1
  have hfeeC2 : lookupValue bC2 "fee" = fee :=
    (hbC2_other "fee" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hfeeC1
  have hremC2 : lookupValue bC2 "remainder" = remainder :=
    (hbC2_other "remainder" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hremC1
  obtain ⟨bC3, hbC3_other, hcred3⟩ := fwd_credit_wb (oracle := oracle) (s := s0) (w := w2) (b := bC2)
    (addrExpr := .structMember "_tasks" (.param "taskId") "client")
    (vAddrRaw := "_verity_slice_tmp_23") (vAmtSrc := "remainder") (vAmt := "_verity_slice_tmp_25")
    (vMask := "_verity_slice_tmp_24") (vCur := "_verity_slice_tmp_26") (vNew := "_verity_slice_tmp_27")
    (by rw [evalExpr_structMember_tasks_client oracle _ _ tid (by simp [evalExpr_param, htidC2]), setWB_world, hcli_w2])
    hcli_lt hremC2 hovf3
    (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide)
  have htidC3 : lookupValue bC3 "taskId" = tid :=
    (hbC3_other "taskId" (by decide) (by decide) (by decide) (by decide) (by decide)).trans htidC2
  have hpayC3 : lookupValue bC3 "payment" = payment :=
    (hbC3_other "payment" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hpayC2
  have hfeeC3 : lookupValue bC3 "fee" = fee :=
    (hbC3_other "fee" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hfeeC2
  let b28 := bindValue bC3 "_verity_slice_tmp_28" worker
  let b29 := bindValue b28 "_verity_slice_tmp_29" payment
  let b30 := bindValue b29 "_verity_slice_tmp_30" payment
  let b31 := bindValue b30 "_verity_slice_tmp_31" fee
  let b32 := bindValue b31 "_verity_slice_tmp_32" fee
  let wEmit : Verity.ContractState := { w3 with
    events := w3.events ++ [{ name := "TaskFinalized", args := valuesAsEventArgs [tid, worker, payment, fee], indexedArgs := [] }] }
  have hfull :
      executeBody oracle escrowFields before bindings (escrowFn 34).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) =
        .ok ⟨true, [], wEmit⟩ := by
    rw [executeBody_eq_finishFrame]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 bindings) (escrowFn 34).body) = _
    rw [finalizeTask_body_eq]
    rw [fwd_abi_guard_pass (idx := 0) (bound := 18446744073709551616) (by decide) (by decide)
      (by exact hclean)]
    rw [hstep_st]
    have hev4 : evalExpr oracle escrowFields (setWB s0 w0 b4)
        (.le .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "challengeDeadline") (.literal u64Mask))) = some 0 := by
      rw [evalExpr_le (evalExpr_blockTimestamp _ _ _)
        (evalExpr_bitAnd (evalExpr_structMember_tasks_challengeDeadline oracle _ _ tid (by simp [evalExpr_param, htid4]))
          (evalExpr_literal_lt _ _ _ (by decide)))]
      have hnle : ¬(before.blockTimestamp.val ≤ taskChallengeDeadline oracle before tid) := by
        change taskChallengeDeadline oracle before tid < before.blockTimestamp.val at htime; omega
      simp only [setWB_world, show w0.blockTimestamp = before.blockTimestamp from rfl,
        show taskChallengeDeadline oracle w0 tid = taskChallengeDeadline oracle before tid from rfl,
        bitAnd_u64Mask_eq (taskChallengeDeadline_lt oracle before tid)]
      rw [decide_eq_false hnle]; rfl
    rw [step_letVar hev4]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b5) _) = _
    rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b5, lookup_bind_same'])]
    have heve : evalExpr oracle escrowFields (setWB s0 w0 b5)
        (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)) = some escrow := by
      rw [evalExpr_bitAnd (evalExpr_structMember_tasks_escrowWei oracle _ _ tid
        (by simp only [evalExpr_param, setWB_bindings, b5, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4]))
        (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_world, show taskEscrow oracle w0 tid = escrow from rfl, bitAnd_u128Mask_eq hesc_lt]
    rw [step_letVar heve]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b6) _) = _
    have hevp : evalExpr oracle escrowFields (setWB s0 w0 b6)
        (.bitAnd (.structMember "_tasks" (.param "taskId") "paymentWei") (.literal u128Mask)) = some payment := by
      rw [evalExpr_bitAnd (evalExpr_structMember_tasks_paymentWei oracle _ _ tid
        (by simp only [evalExpr_param, setWB_bindings, b6, b5, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4]))
        (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_world, show taskPayment oracle w0 tid = payment from rfl, bitAnd_u128Mask_eq hpay_lt]
    rw [step_letVar hevp]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b7) _) = _
    have hevf : evalExpr oracle escrowFields (setWB s0 w0 b7)
        (.bitAnd (.structMember "_tasks" (.param "taskId") "feeWei") (.literal u128Mask)) = some fee := by
      rw [evalExpr_bitAnd (evalExpr_structMember_tasks_feeWei oracle _ _ tid
        (by simp only [evalExpr_param, setWB_bindings, b7, b6, b5, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4]))
        (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_world, show taskFee oracle w0 tid = fee from rfl, bitAnd_u128Mask_eq hfee_lt]
    rw [step_letVar hevf]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b8) _) = _
    rw [hsub1, hsub2, hcons_step]
    rw [step_setTaskState_wb (k := tid) (v := 4) (by simp [evalExpr_param, htid11]) (evalExpr_literal_lt _ _ _ (by decide))]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wState b11) _) = _
    rw [hcred1, hcred2, hcred3]
    have hev28 : evalExpr oracle escrowFields (setWB s0 w3 bC3)
        (.bitAnd (.structMember "_tasks" (.param "taskId") "worker") (.literal addrMask)) = some worker := by
      rw [evalExpr_bitAnd (evalExpr_structMember_tasks_worker oracle _ _ tid (by simp [evalExpr_param, htidC3]))
        (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_world, hwkr_w3, bitAnd_addrMask_eq hwkr_lt]
    rw [step_letVar hev28]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w3 b28) _) = _
    have hev29 : evalExpr oracle escrowFields (setWB s0 w3 b28) (.bitAnd (.localVar "payment") (.literal u128Mask)) = some payment := by
      rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, b28, lookup_bind_ite, String.reduceEq, ↓reduceIte, hpayC3, bitAnd_u128Mask_eq hpay_lt]
    rw [step_letVar hev29]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w3 b29) _) = _
    have hev30 : evalExpr oracle escrowFields (setWB s0 w3 b29) (.bitAnd (.localVar "_verity_slice_tmp_29") (.literal u128Mask)) = some payment := by
      rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, b29, lookup_bind_same', bitAnd_u128Mask_eq hpay_lt]
    rw [step_letVar hev30]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w3 b30) _) = _
    have hev31 : evalExpr oracle escrowFields (setWB s0 w3 b30) (.bitAnd (.localVar "fee") (.literal u128Mask)) = some fee := by
      rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, b30, b29, b28, lookup_bind_ite, String.reduceEq, ↓reduceIte, hfeeC3, bitAnd_u128Mask_eq hfee_lt]
    rw [step_letVar hev31]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w3 b31) _) = _
    have hev32 : evalExpr oracle escrowFields (setWB s0 w3 b31) (.bitAnd (.localVar "_verity_slice_tmp_31") (.literal u128Mask)) = some fee := by
      rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, b31, lookup_bind_same', bitAnd_u128Mask_eq hfee_lt]
    rw [step_letVar hev32]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w3 b32) _) = _
    have hemit : execStmtList oracle escrowFields (setWB s0 w3 b32)
        [.emit "TaskFinalized" [.param "taskId", .localVar "_verity_slice_tmp_28", .localVar "_verity_slice_tmp_30", .localVar "_verity_slice_tmp_32"], .stop] =
        execStmtList oracle escrowFields (setWB s0 wEmit b32) [.stop] := by
      simp only [execStmtList, execStmt, evalExprList, evalExpr_param, evalExpr_localVar,
        Bind.bind, Option.bind, Pure.pure, setWB_bindings, b32, b31, b30, b29, b28,
        lookup_bind_ite, String.reduceEq, ↓reduceIte, htidC3]; rfl
    rw [hemit, fwd_stop, finishFrame_stop_observed]; rfl
  have hpost := settlement_world_postconditions oracle hcol hlive.solvent htid64 hc_ne0
    (newSt := 4) (by decide) (by decide) hsol0 rfl rfl hcred_lt
    (by rw [hcred_sum_eq, htae, htab, Nat.add_zero])
    (fun _ => rfl) rfl rfl
  rcases hpost with ⟨hp1, hp2, hp3, hp4, hp5, hp6, hp7, hp8, hp8t, hp9, hp10, hp11, hp12, hp13⟩
  rw [hcred_sum_eq] at hp10; rw [htae] at hp11; rw [htab, Nat.add_zero] at hp12
  exact ⟨⟨true, [], wEmit⟩, hfull, rfl, hp1, hp2, hp3, hp4, hp5, hp6, hp7, hp8, hp8t, hp9, hp10, hp11, hp12, hp13⟩

/-! ### `defaultResolve` (`escrowFn 33`) — Permissionless Timeout Settlement Liveness in `Disputed (5)` -/

/-- Exact postcondition for `defaultResolve(tid)` (`Disputed (5)` -> `DefaultResolved (8)`),
    handling arbitrary 4-way recipient aliasing among `{worker, treasury, client, challenger}`
    with exact conservation of `escrowWei + bondWei`. -/
def DisputedSettlementPost (oracle : DenoteOracle) (before after : Verity.ContractState)
    (tid : Nat) : Prop :=
  let worker := taskWorker oracle before tid
  let treasury := treasuryAddr before
  let client := taskClient oracle before tid
  let challenger := taskChallenger oracle before tid
  let escrow := taskEscrow oracle before tid
  let payment := taskPayment oracle before tid
  let fee := taskFee oracle before tid
  let bond := taskBond oracle before tid
  let remainder := escrow - payment - fee
  let credits : List (Nat × Nat) :=
    [(worker, payment), (treasury, fee), (client, remainder), (challenger, bond)]
  taskState oracle after tid = 8 ∧
  (∀ a, a < 2 ^ 160 →
    withdrawableVal oracle after a = withdrawableVal oracle before a + creditSum a credits) ∧
  (∀ id, id < 2 ^ 64 → id ≠ tid →
    taskState oracle after id = taskState oracle before id) ∧
  (∀ id, id < 2 ^ 64 → taskClient oracle after id = taskClient oracle before id) ∧
  (∀ id, id < 2 ^ 64 → taskEscrow oracle after id = taskEscrow oracle before id) ∧
  (∀ id, id < 2 ^ 64 → taskBond oracle after id = taskBond oracle before id) ∧
  nextTaskIdVal after = nextTaskIdVal before ∧
  after.selfBalance = before.selfBalance ∧
  after.thisAddress = before.thisAddress ∧
  reentrancyLockVal after = reentrancyLockVal before ∧
  totalWithdrawable oracle after = totalWithdrawable oracle before + (escrow + bond) ∧
  totalActiveEscrow oracle after + escrow = totalActiveEscrow oracle before ∧
  totalActiveBond oracle after + bond = totalActiveBond oracle before ∧
  SolvencyInvariant oracle after

private theorem defaultResolve_body_eq :
    (escrowFn 33).body =
      [ .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty],
        .letVar "_verity_slice_tmp_0" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_0") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_1" (.structMember "_tasks" (.param "taskId") "state"),
        .ite (.lt (.localVar "_verity_slice_tmp_1") (.literal 9)) [] [.panicCode (.literal 33)],
        .letVar "_verity_slice_tmp_2" (.bitAnd (.localVar "_verity_slice_tmp_1") (.literal 255)),
        .letVar "_verity_slice_tmp_3" (.logicalNot (.eq (.localVar "_verity_slice_tmp_2") (.literal 5))),
        .ite (.localVar "_verity_slice_tmp_3") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_4" (.le .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "resolutionDeadline") (.literal u64Mask))),
        .ite (.localVar "_verity_slice_tmp_4") [.requireError (.literal 0) "DeadlineNotReached" []] [],
        .letVar "escrow" (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)),
        .letVar "payment" (.bitAnd (.structMember "_tasks" (.param "taskId") "paymentWei") (.literal u128Mask)),
        .letVar "fee" (.bitAnd (.structMember "_tasks" (.param "taskId") "feeWei") (.literal u128Mask)),
        .letVar "bond" (.bitAnd (.structMember "_tasks" (.param "taskId") "bondWei") (.literal u128Mask)),
        .letVar "_verity_slice_tmp_5" (.literal 0),
        .ite (.lt (.localVar "escrow") (.localVar "payment")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_5" (.sub (.localVar "escrow") (.localVar "payment"))],
        .letVar "_verity_slice_tmp_6" (.localVar "_verity_slice_tmp_5"),
        .letVar "_verity_slice_tmp_7" (.literal 0),
        .ite (.lt (.localVar "_verity_slice_tmp_6") (.localVar "fee")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_7" (.sub (.localVar "_verity_slice_tmp_6") (.localVar "fee"))],
        .letVar "remainder" (.localVar "_verity_slice_tmp_7"),
        .letVar "_verity_slice_tmp_8" (.literal 0),
        .ite (.lt (.add (.localVar "payment") (.localVar "fee")) (.localVar "payment")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_8" (.add (.localVar "payment") (.localVar "fee"))],
        .letVar "_verity_slice_tmp_9" (.localVar "_verity_slice_tmp_8"),
        .letVar "_verity_slice_tmp_10" (.literal 0),
        .ite (.lt (.add (.localVar "_verity_slice_tmp_9") (.localVar "remainder")) (.localVar "_verity_slice_tmp_9")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_10" (.add (.localVar "_verity_slice_tmp_9") (.localVar "remainder"))],
        .letVar "_verity_slice_tmp_11" (.localVar "_verity_slice_tmp_10"),
        .letVar "_verity_slice_tmp_12" (.eq (.localVar "_verity_slice_tmp_11") (.localVar "escrow")),
        .ite (.localVar "_verity_slice_tmp_12") [] [.panicCode (.literal 1)],
        .setStructMember "_tasks" (.param "taskId") "state" (.literal 8),
        .letVar "_verity_slice_tmp_13" (.structMember "_tasks" (.param "taskId") "worker"),
        .letVar "_verity_slice_tmp_15" (.localVar "payment"),
        .letVar "_verity_slice_tmp_14" (.bitAnd (.localVar "_verity_slice_tmp_13") (.literal addrMask)),
        .letVar "_verity_slice_tmp_16" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_14") "__solidity_value"),
        .letVar "_verity_slice_tmp_17" (.literal 0),
        .ite (.lt (.add (.localVar "_verity_slice_tmp_16") (.localVar "_verity_slice_tmp_15")) (.localVar "_verity_slice_tmp_16")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_17" (.add (.localVar "_verity_slice_tmp_16") (.localVar "_verity_slice_tmp_15"))],
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_14") "__solidity_value" (.localVar "_verity_slice_tmp_17"),
        .letVar "_verity_slice_tmp_18" (.storage "treasury"),
        .letVar "_verity_slice_tmp_20" (.localVar "fee"),
        .letVar "_verity_slice_tmp_19" (.bitAnd (.localVar "_verity_slice_tmp_18") (.literal addrMask)),
        .letVar "_verity_slice_tmp_21" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_19") "__solidity_value"),
        .letVar "_verity_slice_tmp_22" (.literal 0),
        .ite (.lt (.add (.localVar "_verity_slice_tmp_21") (.localVar "_verity_slice_tmp_20")) (.localVar "_verity_slice_tmp_21")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_22" (.add (.localVar "_verity_slice_tmp_21") (.localVar "_verity_slice_tmp_20"))],
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_19") "__solidity_value" (.localVar "_verity_slice_tmp_22"),
        .letVar "_verity_slice_tmp_23" (.structMember "_tasks" (.param "taskId") "client"),
        .letVar "_verity_slice_tmp_25" (.localVar "remainder"),
        .letVar "_verity_slice_tmp_24" (.bitAnd (.localVar "_verity_slice_tmp_23") (.literal addrMask)),
        .letVar "_verity_slice_tmp_26" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_24") "__solidity_value"),
        .letVar "_verity_slice_tmp_27" (.literal 0),
        .ite (.lt (.add (.localVar "_verity_slice_tmp_26") (.localVar "_verity_slice_tmp_25")) (.localVar "_verity_slice_tmp_26")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_27" (.add (.localVar "_verity_slice_tmp_26") (.localVar "_verity_slice_tmp_25"))],
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_24") "__solidity_value" (.localVar "_verity_slice_tmp_27"),
        .letVar "_verity_slice_tmp_28" (.structMember "_tasks" (.param "taskId") "challenger"),
        .letVar "_verity_slice_tmp_30" (.localVar "bond"),
        .letVar "_verity_slice_tmp_29" (.bitAnd (.localVar "_verity_slice_tmp_28") (.literal addrMask)),
        .letVar "_verity_slice_tmp_31" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_29") "__solidity_value"),
        .letVar "_verity_slice_tmp_32" (.literal 0),
        .ite (.lt (.add (.localVar "_verity_slice_tmp_31") (.localVar "_verity_slice_tmp_30")) (.localVar "_verity_slice_tmp_31")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_32" (.add (.localVar "_verity_slice_tmp_31") (.localVar "_verity_slice_tmp_30"))],
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_29") "__solidity_value" (.localVar "_verity_slice_tmp_32"),
        .letVar "_verity_slice_tmp_33" (.bitAnd (.localVar "payment") (.literal u128Mask)),
        .letVar "_verity_slice_tmp_34" (.bitAnd (.localVar "_verity_slice_tmp_33") (.literal u128Mask)),
        .letVar "_verity_slice_tmp_35" (.bitAnd (.localVar "fee") (.literal u128Mask)),
        .letVar "_verity_slice_tmp_36" (.bitAnd (.localVar "_verity_slice_tmp_35") (.literal u128Mask)),
        .letVar "_verity_slice_tmp_37" (.bitAnd (.localVar "bond") (.literal u128Mask)),
        .letVar "_verity_slice_tmp_38" (.bitAnd (.localVar "_verity_slice_tmp_37") (.literal u128Mask)),
        .emit "ChallengeDefaultResolved" [.param "taskId", .localVar "_verity_slice_tmp_34", .localVar "_verity_slice_tmp_36", .localVar "_verity_slice_tmp_38"],
        .stop ] := rfl

private theorem defaultResolve_exec_eq (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hlive : EscrowLivenessState oracle before (lookupValue bindings "taskId"))
    (hclean : wordNormalize (before.calldata.getD 0 0) < 2 ^ 64)
    (hst : taskState oracle before (lookupValue bindings "taskId") = 5)
    (htime : taskResolutionDeadline oracle before (lookupValue bindings "taskId") < before.blockTimestamp.val) :
    let tid := lookupValue bindings "taskId"
    let worker := taskWorker oracle before tid
    let treasury := treasuryAddr before
    let client := taskClient oracle before tid
    let challenger := taskChallenger oracle before tid
    let escrow := taskEscrow oracle before tid
    let payment := taskPayment oracle before tid
    let fee := taskFee oracle before tid
    let bond := taskBond oracle before tid
    let remainder := escrow - payment - fee
    let credits : List (Nat × Nat) :=
      [(worker, payment), (treasury, fee), (client, remainder), (challenger, bond)]
    let wCred := applyCredits oracle (setTaskStateWorld oracle (beginTransaction before) tid 8) credits
    ∃ wEmit : Verity.ContractState,
      (∀ sl, wEmit.storage sl = wCred.storage sl) ∧
      wEmit.selfBalance = wCred.selfBalance ∧
      wEmit.thisAddress = wCred.thisAddress ∧
      executeBody oracle escrowFields before bindings (escrowFn 33).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) =
        .ok ⟨true, [], wEmit⟩ := by
  intro tid worker treasury client challenger escrow payment fee bond remainder credits wCred
  have htid64 : tid < 2 ^ 64 := hlive.task_wf.tid_lt
  have hc_ne0 : client ≠ 0 := hlive.task_wf.client_ne0
  have hwkr_lt : worker < 2 ^ 160 := taskWorker_lt oracle before tid
  have htr_lt : treasury < 2 ^ 160 := treasuryAddr_lt before
  have hcli_lt : client < 2 ^ 160 := taskClient_lt oracle before tid
  have hchal_lt : challenger < 2 ^ 160 := taskChallenger_lt oracle before tid
  have hesc_lt : escrow < 2 ^ 128 := taskEscrow_lt oracle before tid
  have hpay_lt : payment < 2 ^ 128 := taskPayment_lt oracle before tid
  have hfee_lt : fee < 2 ^ 128 := taskFee_lt oracle before tid
  have hbond_lt : bond < 2 ^ 128 := taskBond_lt oracle before tid
  have hpf_le : payment + fee ≤ escrow := hlive.task_wf.post_verify_le (Or.inr hst)
  have hcons : payment + fee + remainder = escrow := by omega
  have htae : taskActiveEscrow oracle before tid = escrow := by
    have ha : isActiveEscrowState (taskState oracle before tid) = true := hlive.task_wf.active_state
    simp only [taskActiveEscrow, ha, ↓reduceIte]; rfl
  have htab : taskActiveBond oracle before tid = bond := by
    have heq5 : (taskState oracle before tid == 5) = true := by
      change taskState oracle before tid = 5 at hst; simp [hst]
    simp only [taskActiveBond, heq5, ↓reduceIte]; rfl
  let w0 := beginTransaction before
  let s0 := initDenoteState w0 bindings byteCalls immutables
  obtain ⟨b4, hb4_other, hstep_st⟩ := fwd_task_exists_and_state_wb (oracle := oracle) (s := s0) (w := w0)
    (b := bindings) (tid := tid) (expectedSt := 5) rfl hc_ne0 hst (by decide)
  have htid4 : lookupValue b4 "taskId" = tid := hb4_other "taskId" (by decide) (by decide) (by decide) (by decide)
  let b5 := bindValue b4 "_verity_slice_tmp_4" 0
  let b6 := bindValue b5 "escrow" escrow
  let b7 := bindValue b6 "payment" payment
  let b8 := bindValue b7 "fee" fee
  let b9 := bindValue b8 "bond" bond
  have htid9 : lookupValue b9 "taskId" = tid := by
    simp only [b9, b8, b7, b6, b5, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4]
  have hesc9 : lookupValue b9 "escrow" = escrow := by
    simp only [b9, b8, b7, lookup_bind_ite, String.reduceEq, ↓reduceIte, b6]
  have hpay9 : lookupValue b9 "payment" = payment := by
    simp only [b9, b8, lookup_bind_ite, String.reduceEq, ↓reduceIte, b7]
  have hfee9 : lookupValue b9 "fee" = fee := by
    simp only [b9, lookup_bind_ite, String.reduceEq, ↓reduceIte, b8]
  have hbond9 : lookupValue b9 "bond" = bond := lookup_bind_same' _ _ _
  obtain ⟨b10, hb10_val, hb10_other, hsub1⟩ := fwd_checked_sub_wb (oracle := oracle) (s := s0) (w := w0) (b := b9)
    (vA := "escrow") (vB := "payment") (vOut := "_verity_slice_tmp_5") (vAlias := "_verity_slice_tmp_6")
    hesc9 hpay9 (by omega) (by omega) (by decide) (by decide)
  have hfee10 : lookupValue b10 "fee" = fee := (hb10_other "fee" (by decide) (by decide)).trans hfee9
  obtain ⟨b11, hb11_val, hb11_other, hsub2⟩ := fwd_checked_sub_wb (oracle := oracle) (s := s0) (w := w0) (b := b10)
    (vA := "_verity_slice_tmp_6") (vB := "fee") (vOut := "_verity_slice_tmp_7") (vAlias := "remainder")
    hb10_val hfee10 (by omega) (by omega) (by decide) (by decide)
  have htid11 : lookupValue b11 "taskId" = tid :=
    (hb11_other "taskId" (by decide) (by decide)).trans ((hb10_other "taskId" (by decide) (by decide)).trans htid9)
  have hesc11 : lookupValue b11 "escrow" = escrow :=
    (hb11_other "escrow" (by decide) (by decide)).trans ((hb10_other "escrow" (by decide) (by decide)).trans hesc9)
  have hpay11 : lookupValue b11 "payment" = payment :=
    (hb11_other "payment" (by decide) (by decide)).trans ((hb10_other "payment" (by decide) (by decide)).trans hpay9)
  have hfee11 : lookupValue b11 "fee" = fee :=
    (hb11_other "fee" (by decide) (by decide)).trans hfee10
  have hbond11 : lookupValue b11 "bond" = bond :=
    (hb11_other "bond" (by decide) (by decide)).trans ((hb10_other "bond" (by decide) (by decide)).trans hbond9)
  obtain ⟨b12, hb12_other, hcons_step⟩ := fwd_assert_escrow_conservation_wb (oracle := oracle) (s := s0)
    (w := w0) (b := b11) hesc11 hpay11 hfee11 hb11_val (by omega) hcons
  have htid12 : lookupValue b12 "taskId" = tid :=
    (hb12_other "taskId" (by decide) (by decide) (by decide) (by decide) (by decide)).trans htid11
  have hpay12 : lookupValue b12 "payment" = payment :=
    (hb12_other "payment" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hpay11
  have hfee12 : lookupValue b12 "fee" = fee :=
    (hb12_other "fee" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hfee11
  have hrem12 : lookupValue b12 "remainder" = remainder :=
    (hb12_other "remainder" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hb11_val
  have hbond12 : lookupValue b12 "bond" = bond :=
    (hb12_other "bond" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hbond11
  let wState := setTaskStateWorld oracle w0 tid 8
  let w1 := creditOne oracle wState worker payment
  let w2 := creditOne oracle w1 treasury fee
  let w3 := creditOne oracle w2 client remainder
  let w4 := creditOne oracle w3 challenger bond
  have hw_st_eq : ∀ a, withdrawableVal oracle wState a = withdrawableVal oracle before a := by
    intro a; simp only [wState, withdrawableVal,
      setTaskStateWorld_storage_other _ _ _ _ _ (hcol.withdrawable_ne_task a tid 1 (by decide)).symm]; rfl
  have hovf_all : ∀ a, a < 2 ^ 160 → withdrawableVal oracle wState a + (escrow + bond) < 2 ^ 256 := by
    intro a ha; rw [hw_st_eq a]
    have h := solvency_credit_no_overflow hlive.solvent htid64 hc_ne0 ha
    rw [htae, htab] at h; omega
  have hovf1 : withdrawableVal oracle wState worker + payment < 2 ^ 256 :=
    Nat.lt_of_le_of_lt (Nat.add_le_add_left (by omega : payment ≤ escrow + bond) _) (hovf_all worker hwkr_lt)
  have hw1_val : ∀ a, a < 2 ^ 160 →
      withdrawableVal oracle w1 a = withdrawableVal oracle wState a + (if worker = a then payment else 0) :=
    fun a ha => withdrawableVal_creditOne oracle hcol wState hwkr_lt ha hovf1
  have hovf2 : withdrawableVal oracle w1 treasury + fee < 2 ^ 256 := by
    rw [hw1_val treasury htr_lt]
    exact add_ite_lt (worker = treasury)
      (Nat.lt_of_le_of_lt (Nat.add_le_add_left (by omega : payment + fee ≤ escrow + bond) _) (hovf_all treasury htr_lt))
  have hw2_val : ∀ a, a < 2 ^ 160 →
      withdrawableVal oracle w2 a =
        withdrawableVal oracle wState a + ((if worker = a then payment else 0) + (if treasury = a then fee else 0)) := by
    intro a ha
    rw [withdrawableVal_creditOne oracle hcol w1 htr_lt ha hovf2, hw1_val a ha, Nat.add_assoc]
  have hovf3 : withdrawableVal oracle w2 client + remainder < 2 ^ 256 := by
    rw [hw2_val client hcli_lt]
    exact add_ite2_lt (worker = client) (treasury = client)
      (Nat.lt_of_le_of_lt (Nat.add_le_add_left (by omega : payment + fee + remainder ≤ escrow + bond) _) (hovf_all client hcli_lt))
  have hw3_val : ∀ a, a < 2 ^ 160 →
      withdrawableVal oracle w3 a =
        withdrawableVal oracle wState a +
          ((if worker = a then payment else 0) + ((if treasury = a then fee else 0) + (if client = a then remainder else 0))) := by
    intro a ha
    rw [withdrawableVal_creditOne oracle hcol w2 hcli_lt ha hovf3, hw2_val a ha, Nat.add_assoc, Nat.add_assoc]
  have hovf4 : withdrawableVal oracle w3 challenger + bond < 2 ^ 256 := by
    rw [hw3_val challenger hchal_lt]
    exact add_ite3_lt (worker = challenger) (treasury = challenger) (client = challenger)
      (by rw [hcons]; exact hovf_all challenger hchal_lt)
  have hwkr_st : taskWorker oracle wState tid = worker :=
    setTaskStateWorld_taskWorker_same oracle w0 tid 8
  have htr_w1 : treasuryAddr w1 = treasury := by
    simp only [w1, treasuryAddr, creditOne_storage_other _ _ _ _ _ (hcol.scalar_ne_withdrawable 8 worker (by simp [isScalarSlot])).symm,
      wState, setTaskStateWorld_storage_other _ _ _ _ _ (hcol.scalar_ne_task 8 tid 1 (by simp [isScalarSlot]) (by decide)).symm]; rfl
  have hcli_w2 : taskClient oracle w2 tid = client := by
    have hne0 : taskSlot oracle tid 1 ≠ taskSlot oracle tid 0 := fun h =>
      (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid tid 1 0 (by decide) (by decide) h).2
    simp only [w2, w1, taskClient,
      creditOne_storage_other _ _ _ _ _ (hcol.withdrawable_ne_task treasury tid 0 (by decide)),
      creditOne_storage_other _ _ _ _ _ (hcol.withdrawable_ne_task worker tid 0 (by decide)),
      wState, setTaskStateWorld_storage_other _ _ _ _ _ hne0]; rfl
  have hchal_w3 : taskChallenger oracle w3 tid = challenger := by
    have hne10 : taskSlot oracle tid 1 ≠ taskSlot oracle tid 10 := fun h =>
      (by decide : (1 : Nat) ≠ 10) (hcol.task_inj tid tid 1 10 (by decide) (by decide) h).2
    simp only [w3, w2, w1, taskChallenger,
      creditOne_storage_other _ _ _ _ _ (hcol.withdrawable_ne_task client tid 10 (by decide)),
      creditOne_storage_other _ _ _ _ _ (hcol.withdrawable_ne_task treasury tid 10 (by decide)),
      creditOne_storage_other _ _ _ _ _ (hcol.withdrawable_ne_task worker tid 10 (by decide)),
      wState, setTaskStateWorld_storage_other _ _ _ _ _ hne10]; rfl
  obtain ⟨bC1, hbC1_other, hcred1⟩ := fwd_credit_wb (oracle := oracle) (s := s0) (w := wState) (b := b12)
    (addrExpr := .structMember "_tasks" (.param "taskId") "worker")
    (vAddrRaw := "_verity_slice_tmp_13") (vAmtSrc := "payment") (vAmt := "_verity_slice_tmp_15")
    (vMask := "_verity_slice_tmp_14") (vCur := "_verity_slice_tmp_16") (vNew := "_verity_slice_tmp_17")
    (by rw [evalExpr_structMember_tasks_worker oracle _ _ tid (by simp [evalExpr_param, htid12]), setWB_world, hwkr_st])
    hwkr_lt hpay12 hovf1
    (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide)
  have htidC1 : lookupValue bC1 "taskId" = tid :=
    (hbC1_other "taskId" (by decide) (by decide) (by decide) (by decide) (by decide)).trans htid12
  have hpayC1 : lookupValue bC1 "payment" = payment :=
    (hbC1_other "payment" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hpay12
  have hfeeC1 : lookupValue bC1 "fee" = fee :=
    (hbC1_other "fee" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hfee12
  have hremC1 : lookupValue bC1 "remainder" = remainder :=
    (hbC1_other "remainder" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hrem12
  have hbondC1 : lookupValue bC1 "bond" = bond :=
    (hbC1_other "bond" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hbond12
  obtain ⟨bC2, hbC2_other, hcred2⟩ := fwd_credit_wb (oracle := oracle) (s := s0) (w := w1) (b := bC1)
    (addrExpr := .storage "treasury")
    (vAddrRaw := "_verity_slice_tmp_18") (vAmtSrc := "fee") (vAmt := "_verity_slice_tmp_20")
    (vMask := "_verity_slice_tmp_19") (vCur := "_verity_slice_tmp_21") (vNew := "_verity_slice_tmp_22")
    (by rw [evalExpr_storage_treasury, setWB_world, htr_w1])
    htr_lt hfeeC1 hovf2
    (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide)
  have htidC2 : lookupValue bC2 "taskId" = tid :=
    (hbC2_other "taskId" (by decide) (by decide) (by decide) (by decide) (by decide)).trans htidC1
  have hpayC2 : lookupValue bC2 "payment" = payment :=
    (hbC2_other "payment" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hpayC1
  have hfeeC2 : lookupValue bC2 "fee" = fee :=
    (hbC2_other "fee" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hfeeC1
  have hremC2 : lookupValue bC2 "remainder" = remainder :=
    (hbC2_other "remainder" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hremC1
  have hbondC2 : lookupValue bC2 "bond" = bond :=
    (hbC2_other "bond" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hbondC1
  obtain ⟨bC3, hbC3_other, hcred3⟩ := fwd_credit_wb (oracle := oracle) (s := s0) (w := w2) (b := bC2)
    (addrExpr := .structMember "_tasks" (.param "taskId") "client")
    (vAddrRaw := "_verity_slice_tmp_23") (vAmtSrc := "remainder") (vAmt := "_verity_slice_tmp_25")
    (vMask := "_verity_slice_tmp_24") (vCur := "_verity_slice_tmp_26") (vNew := "_verity_slice_tmp_27")
    (by rw [evalExpr_structMember_tasks_client oracle _ _ tid (by simp [evalExpr_param, htidC2]), setWB_world, hcli_w2])
    hcli_lt hremC2 hovf3
    (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide)
  have htidC3 : lookupValue bC3 "taskId" = tid :=
    (hbC3_other "taskId" (by decide) (by decide) (by decide) (by decide) (by decide)).trans htidC2
  have hpayC3 : lookupValue bC3 "payment" = payment :=
    (hbC3_other "payment" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hpayC2
  have hfeeC3 : lookupValue bC3 "fee" = fee :=
    (hbC3_other "fee" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hfeeC2
  have hbondC3 : lookupValue bC3 "bond" = bond :=
    (hbC3_other "bond" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hbondC2
  obtain ⟨bC4, hbC4_other, hcred4⟩ := fwd_credit_wb (oracle := oracle) (s := s0) (w := w3) (b := bC3)
    (addrExpr := .structMember "_tasks" (.param "taskId") "challenger")
    (vAddrRaw := "_verity_slice_tmp_28") (vAmtSrc := "bond") (vAmt := "_verity_slice_tmp_30")
    (vMask := "_verity_slice_tmp_29") (vCur := "_verity_slice_tmp_31") (vNew := "_verity_slice_tmp_32")
    (by rw [evalExpr_structMember_tasks_challenger oracle _ _ tid (by simp [evalExpr_param, htidC3]), setWB_world, hchal_w3])
    hchal_lt hbondC3 hovf4
    (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide)
  have htidC4 : lookupValue bC4 "taskId" = tid :=
    (hbC4_other "taskId" (by decide) (by decide) (by decide) (by decide) (by decide)).trans htidC3
  have hpayC4 : lookupValue bC4 "payment" = payment :=
    (hbC4_other "payment" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hpayC3
  have hfeeC4 : lookupValue bC4 "fee" = fee :=
    (hbC4_other "fee" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hfeeC3
  have hbondC4 : lookupValue bC4 "bond" = bond :=
    (hbC4_other "bond" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hbondC3
  let b33 := bindValue bC4 "_verity_slice_tmp_33" payment
  let b34 := bindValue b33 "_verity_slice_tmp_34" payment
  let b35 := bindValue b34 "_verity_slice_tmp_35" fee
  let b36 := bindValue b35 "_verity_slice_tmp_36" fee
  let b37 := bindValue b36 "_verity_slice_tmp_37" bond
  let b38 := bindValue b37 "_verity_slice_tmp_38" bond
  let wEmit : Verity.ContractState := { w4 with
    events := w4.events ++ [{ name := "ChallengeDefaultResolved", args := valuesAsEventArgs [tid, payment, fee, bond], indexedArgs := [] }] }
  refine ⟨wEmit, fun _ => rfl, rfl, rfl, ?_⟩
  rw [executeBody_eq_finishFrame]
  change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 bindings) (escrowFn 33).body) = _
  rw [defaultResolve_body_eq]
  rw [fwd_abi_guard_pass (idx := 0) (bound := 18446744073709551616) (by decide) (by decide)
    (by exact hclean)]
  rw [hstep_st]
  have hev4 : evalExpr oracle escrowFields (setWB s0 w0 b4)
      (.le .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "resolutionDeadline") (.literal u64Mask))) = some 0 := by
    rw [evalExpr_le (evalExpr_blockTimestamp _ _ _)
      (evalExpr_bitAnd (evalExpr_structMember_tasks_resolutionDeadline oracle _ _ tid (by simp [evalExpr_param, htid4]))
        (evalExpr_literal_lt _ _ _ (by decide)))]
    have hnle : ¬(before.blockTimestamp.val ≤ taskResolutionDeadline oracle before tid) := by
      change taskResolutionDeadline oracle before tid < before.blockTimestamp.val at htime; omega
    simp only [setWB_world, show w0.blockTimestamp = before.blockTimestamp from rfl,
      show taskResolutionDeadline oracle w0 tid = taskResolutionDeadline oracle before tid from rfl,
      bitAnd_u64Mask_eq (taskResolutionDeadline_lt oracle before tid)]
    rw [decide_eq_false hnle]; rfl
  rw [step_letVar hev4]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b5) _) = _
  rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b5, lookup_bind_same'])]
  have heve : evalExpr oracle escrowFields (setWB s0 w0 b5)
      (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)) = some escrow := by
    rw [evalExpr_bitAnd (evalExpr_structMember_tasks_escrowWei oracle _ _ tid
      (by simp only [evalExpr_param, setWB_bindings, b5, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4]))
      (evalExpr_literal_lt _ _ _ (by decide))]
    simp only [setWB_world, show taskEscrow oracle w0 tid = escrow from rfl, bitAnd_u128Mask_eq hesc_lt]
  rw [step_letVar heve]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b6) _) = _
  have hevp : evalExpr oracle escrowFields (setWB s0 w0 b6)
      (.bitAnd (.structMember "_tasks" (.param "taskId") "paymentWei") (.literal u128Mask)) = some payment := by
    rw [evalExpr_bitAnd (evalExpr_structMember_tasks_paymentWei oracle _ _ tid
      (by simp only [evalExpr_param, setWB_bindings, b6, b5, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4]))
      (evalExpr_literal_lt _ _ _ (by decide))]
    simp only [setWB_world, show taskPayment oracle w0 tid = payment from rfl, bitAnd_u128Mask_eq hpay_lt]
  rw [step_letVar hevp]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b7) _) = _
  have hevf : evalExpr oracle escrowFields (setWB s0 w0 b7)
      (.bitAnd (.structMember "_tasks" (.param "taskId") "feeWei") (.literal u128Mask)) = some fee := by
    rw [evalExpr_bitAnd (evalExpr_structMember_tasks_feeWei oracle _ _ tid
      (by simp only [evalExpr_param, setWB_bindings, b7, b6, b5, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4]))
      (evalExpr_literal_lt _ _ _ (by decide))]
    simp only [setWB_world, show taskFee oracle w0 tid = fee from rfl, bitAnd_u128Mask_eq hfee_lt]
  rw [step_letVar hevf]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b8) _) = _
  have hevb : evalExpr oracle escrowFields (setWB s0 w0 b8)
      (.bitAnd (.structMember "_tasks" (.param "taskId") "bondWei") (.literal u128Mask)) = some bond := by
    rw [evalExpr_bitAnd (evalExpr_structMember_tasks_bondWei oracle _ _ tid
      (by simp only [evalExpr_param, setWB_bindings, b8, b7, b6, b5, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4]))
      (evalExpr_literal_lt _ _ _ (by decide))]
    simp only [setWB_world, show taskBond oracle w0 tid = bond from rfl, bitAnd_u128Mask_eq hbond_lt]
  rw [step_letVar hevb]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b9) _) = _
  rw [hsub1, hsub2, hcons_step]
  rw [step_setTaskState_wb (k := tid) (v := 8) (by simp [evalExpr_param, htid12]) (evalExpr_literal_lt _ _ _ (by decide))]
  change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wState b12) _) = _
  rw [hcred1, hcred2, hcred3, hcred4]
  have hev33 : evalExpr oracle escrowFields (setWB s0 w4 bC4) (.bitAnd (.localVar "payment") (.literal u128Mask)) = some payment := by
    rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
    simp only [setWB_bindings, hpayC4, bitAnd_u128Mask_eq hpay_lt]
  rw [step_letVar hev33]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w4 b33) _) = _
  have hev34 : evalExpr oracle escrowFields (setWB s0 w4 b33) (.bitAnd (.localVar "_verity_slice_tmp_33") (.literal u128Mask)) = some payment := by
    rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
    simp only [setWB_bindings, b33, lookup_bind_same', bitAnd_u128Mask_eq hpay_lt]
  rw [step_letVar hev34]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w4 b34) _) = _
  have hev35 : evalExpr oracle escrowFields (setWB s0 w4 b34) (.bitAnd (.localVar "fee") (.literal u128Mask)) = some fee := by
    rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
    simp only [setWB_bindings, b34, b33, lookup_bind_ite, String.reduceEq, ↓reduceIte, hfeeC4, bitAnd_u128Mask_eq hfee_lt]
  rw [step_letVar hev35]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w4 b35) _) = _
  have hev36 : evalExpr oracle escrowFields (setWB s0 w4 b35) (.bitAnd (.localVar "_verity_slice_tmp_35") (.literal u128Mask)) = some fee := by
    rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
    simp only [setWB_bindings, b35, lookup_bind_same', bitAnd_u128Mask_eq hfee_lt]
  rw [step_letVar hev36]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w4 b36) _) = _
  have hev37 : evalExpr oracle escrowFields (setWB s0 w4 b36) (.bitAnd (.localVar "bond") (.literal u128Mask)) = some bond := by
    rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
    simp only [setWB_bindings, b36, b35, b34, b33, lookup_bind_ite, String.reduceEq, ↓reduceIte, hbondC4, bitAnd_u128Mask_eq hbond_lt]
  rw [step_letVar hev37]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w4 b37) _) = _
  have hev38 : evalExpr oracle escrowFields (setWB s0 w4 b37) (.bitAnd (.localVar "_verity_slice_tmp_37") (.literal u128Mask)) = some bond := by
    rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
    simp only [setWB_bindings, b37, lookup_bind_same', bitAnd_u128Mask_eq hbond_lt]
  rw [step_letVar hev38]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w4 b38) _) = _
  have hemit : execStmtList oracle escrowFields (setWB s0 w4 b38)
      [.emit "ChallengeDefaultResolved" [.param "taskId", .localVar "_verity_slice_tmp_34", .localVar "_verity_slice_tmp_36", .localVar "_verity_slice_tmp_38"], .stop] =
      execStmtList oracle escrowFields (setWB s0 wEmit b38) [.stop] := by
    simp only [execStmtList, execStmt, evalExprList, evalExpr_param, evalExpr_localVar,
      Bind.bind, Option.bind, Pure.pure, setWB_bindings, b38, b37, b36, b35, b34, b33,
      lookup_bind_ite, String.reduceEq, ↓reduceIte, htidC4]; rfl
  rw [hemit, fwd_stop, finishFrame_stop_observed]; rfl

/-- Status `Disputed (5)` Permissionless Timeout Liveness: once `block.timestamp > resolutionDeadline`,
    permissionless `defaultResolve(tid)` ALWAYS succeeds (even if the owner disappears and even while
    paused, under ARBITRARY 4-way recipient aliasing!), transitions to `DefaultResolved (8)`, and
    settles 100% of `escrowWei + bondWei` (`worker += payment`, `treasury += fee`, `client += remainder`,
    `challenger += bond`). -/
theorem defaultResolve_live_disputed (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hlive : EscrowLivenessState oracle before (lookupValue bindings "taskId"))
    (hclean : wordNormalize (before.calldata.getD 0 0) < 2 ^ 64)
    (hst : taskState oracle before (lookupValue bindings "taskId") = 5)
    (htime : taskResolutionDeadline oracle before (lookupValue bindings "taskId") < before.blockTimestamp.val) :
    ∃ res : FrameResult,
      executeBody oracle escrowFields before bindings (escrowFn 33).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok res ∧
      res.success = true ∧
      DisputedSettlementPost oracle before res.world (lookupValue bindings "taskId") := by
  obtain ⟨wEmit, hsto, hbal, hthis, hexec⟩ := defaultResolve_exec_eq oracle hcol before bindings hlive hclean hst htime
    (byteCalls := byteCalls) (immutables := immutables)
  let tid := lookupValue bindings "taskId"
  let escrow := taskEscrow oracle before tid
  let payment := taskPayment oracle before tid
  let fee := taskFee oracle before tid
  let bond := taskBond oracle before tid
  let credits : List (Nat × Nat) :=
    [(taskWorker oracle before tid, payment), (treasuryAddr before, fee),
     (taskClient oracle before tid, escrow - payment - fee), (taskChallenger oracle before tid, bond)]
  have hpf_le : payment + fee ≤ escrow := hlive.task_wf.post_verify_le (Or.inr hst)
  have htae : taskActiveEscrow oracle before tid = escrow := by
    have ha : isActiveEscrowState (taskState oracle before tid) = true := hlive.task_wf.active_state
    simp only [taskActiveEscrow, ha, ↓reduceIte]; rfl
  have htab : taskActiveBond oracle before tid = bond := by
    have heq5 : (taskState oracle before tid == 5) = true := by
      change taskState oracle before tid = 5 at hst; simp [hst]
    simp only [taskActiveBond, heq5, ↓reduceIte]; rfl
  have hcred_sum_eq : (credits.map Prod.snd).sum = escrow + bond := by
    simp only [credits, List.map_cons, List.map_nil, List.sum_cons, List.sum_nil, Nat.add_zero]; omega
  have hcred_lt : ∀ p ∈ credits, p.1 < 2 ^ 160 := by
    intro p hp; simp only [credits, List.mem_cons, List.not_mem_nil, or_false] at hp
    rcases hp with rfl | rfl | rfl | rfl
    · exact taskWorker_lt oracle before tid
    · exact treasuryAddr_lt before
    · exact taskClient_lt oracle before tid
    · exact taskChallenger_lt oracle before tid
  have hpost := settlement_world_postconditions oracle hcol hlive.solvent hlive.task_wf.tid_lt hlive.task_wf.client_ne0
    (newSt := 8) (by decide) (by decide) (SolvencyStateEq.of_storage_eq rfl (fun _ => rfl)) rfl rfl hcred_lt
    (by rw [hcred_sum_eq, htae, htab]) hsto hbal hthis
  rcases hpost with ⟨hp1, hp2, hp3, hp4, hp5, hp6, hp7, hp8, hp8t, hp9, hp10, hp11, hp12, hp13⟩
  rw [hcred_sum_eq] at hp10; rw [htae] at hp11; rw [htab] at hp12
  exact ⟨⟨true, [], wEmit⟩, hexec, rfl, hp1, hp2, hp3, hp4, hp5, hp6, hp7, hp8, hp8t, hp9, hp10, hp11, hp12, hp13⟩

/-! ### `reclaimExpiredClaim` (`escrowFn 25`) — Anti-Griefing Claim-Reopen Liveness in `Claimed (1)` -/

private theorem reclaimExpiredClaim_body_eq :
    (escrowFn 25).body =
      [ .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty],
        .letVar "_verity_slice_tmp_0" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_0") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_1" (.structMember "_tasks" (.param "taskId") "state"),
        .ite (.lt (.localVar "_verity_slice_tmp_1") (.literal 9)) [] [.panicCode (.literal 33)],
        .letVar "_verity_slice_tmp_2" (.bitAnd (.localVar "_verity_slice_tmp_1") (.literal 255)),
        .letVar "_verity_slice_tmp_3" (.logicalNot (.eq (.localVar "_verity_slice_tmp_2") (.literal 1))),
        .ite (.localVar "_verity_slice_tmp_3") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "claimedAt" (.structMember "taskClaimedAt" (.param "taskId") "__solidity_value"),
        .letVar "_verity_slice_tmp_7" (.eq (.bitAnd (.localVar "claimedAt") (.literal u64Mask)) (.literal 0)),
        .letVar "_verity_slice_tmp_8" (.localVar "_verity_slice_tmp_7"),
        .ite (.localVar "_verity_slice_tmp_7") []
          [.letVar "_verity_slice_tmp_4" (.bitAnd (.localVar "claimedAt") (.literal u64Mask)),
           .letVar "_verity_slice_tmp_5" (.literal 0),
           .ite (.lt (.add (.localVar "_verity_slice_tmp_4") (.literal 86400)) (.localVar "_verity_slice_tmp_4"))
             [.panic .arithmeticOverflow]
             [.assignVar "_verity_slice_tmp_5" (.add (.localVar "_verity_slice_tmp_4") (.literal 86400))],
           .letVar "_verity_slice_tmp_6" (.localVar "_verity_slice_tmp_5"),
           .assignVar "_verity_slice_tmp_8" (.le .blockTimestamp (.localVar "_verity_slice_tmp_6"))],
        .letVar "_verity_slice_tmp_9" (.localVar "_verity_slice_tmp_8"),
        .ite (.localVar "_verity_slice_tmp_9") [.requireError (.literal 0) "DeadlineNotReached" []] [],
        .letVar "_verity_slice_tmp_10" (.gt .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "deadline") (.literal u64Mask))),
        .ite (.localVar "_verity_slice_tmp_10") [.requireError (.literal 0) "DeadlinePassed" []] [],
        .letVar "prevWorker" (.structMember "_tasks" (.param "taskId") "worker"),
        .letVar "_verity_slice_tmp_11" (.bitAnd (.localVar "prevWorker") (.literal addrMask)),
        .letVar "activeClaims" (.structMember "workerActiveClaims" (.localVar "_verity_slice_tmp_11") "__solidity_value"),
        .letVar "_verity_slice_tmp_12" (.gt (.bitAnd (.localVar "activeClaims") (.literal 255)) (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_12")
          [.letVar "_verity_slice_tmp_14" (.bitAnd (.localVar "activeClaims") (.literal 255)),
           .letVar "_verity_slice_tmp_15" (.literal 0),
           .ite (.lt (.localVar "_verity_slice_tmp_14") (.literal 1)) [.panic .arithmeticOverflow]
             [.assignVar "_verity_slice_tmp_15" (.sub (.localVar "_verity_slice_tmp_14") (.literal 1))],
           .letVar "_verity_slice_tmp_16" (.localVar "_verity_slice_tmp_15"),
           .letVar "_verity_slice_tmp_17" (.localVar "_verity_slice_tmp_16"),
           .letVar "_verity_slice_tmp_13" (.bitAnd (.localVar "prevWorker") (.literal addrMask)),
           .setStructMember "workerActiveClaims" (.localVar "_verity_slice_tmp_13") "__solidity_value" (.bitAnd (.localVar "_verity_slice_tmp_17") (.literal 255))] [],
        .letVar "_verity_slice_tmp_19" (.bitAnd .blockTimestamp (.literal u64Mask)),
        .letVar "_verity_slice_tmp_20" (.bitAnd (.localVar "_verity_slice_tmp_19") (.literal u64Mask)),
        .letVar "_verity_slice_tmp_21" (.literal 0),
        .ite (.lt (.literal u64Mask) (.add (.localVar "_verity_slice_tmp_20") (.literal 60)))
          [.panic .arithmeticOverflow]
          [.assignVar "_verity_slice_tmp_21" (.add (.localVar "_verity_slice_tmp_20") (.literal 60))],
        .letVar "_verity_slice_tmp_22" (.localVar "_verity_slice_tmp_21"),
        .letVar "_verity_slice_tmp_23" (.localVar "_verity_slice_tmp_22"),
        .letVar "_verity_slice_tmp_18" (.bitAnd (.localVar "prevWorker") (.literal addrMask)),
        .setStructMember2 "reopenCooldownUntil" (.param "taskId") (.localVar "_verity_slice_tmp_18") "__solidity_value" (.bitAnd (.localVar "_verity_slice_tmp_23") (.literal u64Mask)),
        .letVar "_verity_slice_tmp_24" (.literal 0),
        .setStructMember "taskClaimedAt" (.param "taskId") "__solidity_value" (.bitAnd (.localVar "_verity_slice_tmp_24") (.literal u64Mask)),
        .setStructMember "_tasks" (.param "taskId") "worker" (.literal 0),
        .setStructMember "_tasks" (.param "taskId") "state" (.literal 0),
        .letVar "_verity_slice_tmp_25" (.bitAnd (.localVar "prevWorker") (.literal addrMask)),
        .emit "TaskReopened" [.param "taskId", .localVar "_verity_slice_tmp_25", .literal 0],
        .stop ] := rfl

/-- Anti-Griefing Liveness in `Claimed (1)`: if a worker claims a task and stalls for more than
    24 hours (`claimedAt + 86400 < block.timestamp ≤ deadline`, with `block.timestamp + 60 < 2^64`),
    permissionless `reclaimExpiredClaim(tid)` ALWAYS succeeds (for ANY caller, even while paused),
    reopens the task to `Open (0)` with `worker = 0`, clears `taskClaimedAt`, and preserves all
    `withdrawable` balances, all other tasks, `reentrancyLockVal`, and `SolvencyInvariant`. -/
theorem reclaimExpiredClaim_live (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hlive : EscrowLivenessState oracle before (lookupValue bindings "taskId"))
    (hclean : wordNormalize (before.calldata.getD 0 0) < 2 ^ 64)
    (hst : taskState oracle before (lookupValue bindings "taskId") = 1)
    (hclaimed_pos : 0 < taskClaimedAtVal oracle before (lookupValue bindings "taskId"))
    (hclaim_expired : taskClaimedAtVal oracle before (lookupValue bindings "taskId") + 86400 < before.blockTimestamp.val)
    (hbefore_dl : before.blockTimestamp.val ≤ taskDeadline oracle before (lookupValue bindings "taskId"))
    (hts_bound : before.blockTimestamp.val + 60 < 2 ^ 64) :
    let tid := lookupValue bindings "taskId"
    ∃ res : FrameResult,
      executeBody oracle escrowFields before bindings (escrowFn 25).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok res ∧
      res.success = true ∧
      taskState oracle res.world tid = 0 ∧
      taskWorker oracle res.world tid = 0 ∧
      (∀ a, a < 2 ^ 160 → withdrawableVal oracle res.world a = withdrawableVal oracle before a) ∧
      (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle res.world id = taskState oracle before id) ∧
      res.world.selfBalance = before.selfBalance ∧
      reentrancyLockVal res.world = reentrancyLockVal before ∧
      SolvencyInvariant oracle res.world := by
  intro tid
  have htid64 : tid < 2 ^ 64 := hlive.task_wf.tid_lt
  have hc_ne0 : taskClient oracle before tid ≠ 0 := hlive.task_wf.client_ne0
  let claimedAt := taskClaimedAtVal oracle before tid
  let prevWkr := taskWorker oracle before tid
  let ac := workerActiveClaimsVal oracle before prevWkr
  let ts := before.blockTimestamp.val
  change 0 < claimedAt at hclaimed_pos
  change claimedAt + 86400 < before.blockTimestamp.val at hclaim_expired
  have hca_lt : claimedAt < 2 ^ 64 := taskClaimedAtVal_lt oracle before tid
  have hwkr_lt : prevWkr < 2 ^ 160 := taskWorker_lt oracle before tid
  have hac_lt : ac < 2 ^ 8 := workerActiveClaimsVal_lt oracle before prevWkr
  have hts_lt : ts < 2 ^ 64 := by omega
  let w0 := beginTransaction before
  let s0 := initDenoteState w0 bindings byteCalls immutables
  obtain ⟨b4, hb4_other, hstep_st⟩ := fwd_task_exists_and_state_wb (oracle := oracle) (s := s0) (w := w0)
    (b := bindings) (tid := tid) (expectedSt := 1) rfl hc_ne0 hst (by decide)
  have htid4 : lookupValue b4 "taskId" = tid := hb4_other "taskId" (by decide) (by decide) (by decide) (by decide)
  let b5 := bindValue b4 "claimedAt" claimedAt
  let b6 := bindValue b5 "_verity_slice_tmp_7" 0
  let b7 := bindValue b6 "_verity_slice_tmp_8" 0
  let b7a := bindValue b7 "_verity_slice_tmp_4" claimedAt
  let b7b := bindValue b7a "_verity_slice_tmp_5" 0
  let b7c := bindValue b7b "_verity_slice_tmp_5" (claimedAt + 86400)
  let b7d := bindValue b7c "_verity_slice_tmp_6" (claimedAt + 86400)
  let b7e := bindValue b7d "_verity_slice_tmp_8" 0
  let b8 := bindValue b7e "_verity_slice_tmp_9" 0
  let b9 := bindValue b8 "_verity_slice_tmp_10" 0
  let b10 := bindValue b9 "prevWorker" prevWkr
  let b11 := bindValue b10 "_verity_slice_tmp_11" prevWkr
  let b12 := bindValue b11 "activeClaims" ac
  let wAfterClaims :=
    if ac > 0 then
      w0.modifyPhysicalSlots [workerActiveClaimsSlot oracle prevWkr]
        (fun cur => Uint256.ofNat (packedWordWrite cur.val (ac - 1) { offset := 0, width := 8 }))
    else w0
  let wCooldown := wAfterClaims.modifyPhysicalSlots [reopenCooldownSlot oracle tid prevWkr]
    (fun cur => Uint256.ofNat (packedWordWrite cur.val (ts + 60) { offset := 0, width := 64 }))
  let wClaimed0 := wCooldown.modifyPhysicalSlots [taskClaimedAtSlot oracle tid]
    (fun cur => Uint256.ofNat (packedWordWrite cur.val 0 { offset := 0, width := 64 }))
  let wWkr0 := wClaimed0.modifyPhysicalSlots [taskSlot oracle tid 1]
    (fun cur => Uint256.ofNat (packedWordWrite cur.val 0 { offset := 0, width := 160 }))
  let wOpen := wWkr0.modifyPhysicalSlots [taskSlot oracle tid 1]
    (fun cur => Uint256.ofNat (packedWordWrite cur.val 0 { offset := 160, width := 8 }))
  let wEmit : Verity.ContractState := { wOpen with
    events := wOpen.events ++ [{ name := "TaskReopened", args := valuesAsEventArgs [tid, prevWkr, 0], indexedArgs := [] }] }
  -- Auxiliary-write step (lines 19..20)
  have hclaims_step : ∃ bC,
      lookupValue bC "taskId" = tid ∧
      lookupValue bC "prevWorker" = prevWkr ∧
      execStmtList oracle escrowFields (setWB s0 w0 b12)
        (.letVar "_verity_slice_tmp_12" (.gt (.bitAnd (.localVar "activeClaims") (.literal 255)) (.literal 0)) ::
         .ite (.localVar "_verity_slice_tmp_12")
           [.letVar "_verity_slice_tmp_14" (.bitAnd (.localVar "activeClaims") (.literal 255)),
            .letVar "_verity_slice_tmp_15" (.literal 0),
            .ite (.lt (.localVar "_verity_slice_tmp_14") (.literal 1)) [.panic .arithmeticOverflow]
              [.assignVar "_verity_slice_tmp_15" (.sub (.localVar "_verity_slice_tmp_14") (.literal 1))],
            .letVar "_verity_slice_tmp_16" (.localVar "_verity_slice_tmp_15"),
            .letVar "_verity_slice_tmp_17" (.localVar "_verity_slice_tmp_16"),
            .letVar "_verity_slice_tmp_13" (.bitAnd (.localVar "prevWorker") (.literal addrMask)),
            .setStructMember "workerActiveClaims" (.localVar "_verity_slice_tmp_13") "__solidity_value" (.bitAnd (.localVar "_verity_slice_tmp_17") (.literal 255))] [] ::
         (escrowFn 25).body.drop 21) =
      execStmtList oracle escrowFields (setWB s0 wAfterClaims bC) ((escrowFn 25).body.drop 21) := by
    have htid12 : lookupValue b12 "taskId" = tid := by
      simp only [b12, b11, b10, b9, b8, b7e, b7d, b7c, b7b, b7a, b7, b6, b5,
        lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4]
    have hwkr12 : lookupValue b12 "prevWorker" = prevWkr := by
      simp only [b12, b11, lookup_bind_ite, String.reduceEq, ↓reduceIte, b10]
    by_cases hac : ac > 0
    · let c1 := bindValue b12 "_verity_slice_tmp_12" 1
      let c2 := bindValue c1 "_verity_slice_tmp_14" ac
      let c3 := bindValue c2 "_verity_slice_tmp_15" 0
      let c4 := bindValue c3 "_verity_slice_tmp_15" (ac - 1)
      let c5 := bindValue c4 "_verity_slice_tmp_16" (ac - 1)
      let c6 := bindValue c5 "_verity_slice_tmp_17" (ac - 1)
      let c7 := bindValue c6 "_verity_slice_tmp_13" prevWkr
      refine ⟨c7, by simp only [c7, c6, c5, c4, c3, c2, c1, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid12],
        by simp only [c7, c6, c5, c4, c3, c2, c1, lookup_bind_ite, String.reduceEq, ↓reduceIte, hwkr12], ?_⟩
      have hev12 : evalExpr oracle escrowFields (setWB s0 w0 b12)
          (.gt (.bitAnd (.localVar "activeClaims") (.literal 255)) (.literal 0)) = some 1 := by
        rw [evalExpr_gt (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
          (evalExpr_literal_lt _ _ _ (by decide))]
        simp only [setWB_bindings, b12, lookup_bind_same', bitAnd_u8Mask_eq hac_lt, decide_eq_true hac, boolWord, ↓reduceIte]
      rw [step_letVar hev12]; change execStmtList oracle escrowFields (setWB s0 w0 c1) _ = _
      have hbody : execStmtList oracle escrowFields (setWB s0 w0 c1)
          [.letVar "_verity_slice_tmp_14" (.bitAnd (.localVar "activeClaims") (.literal 255)),
           .letVar "_verity_slice_tmp_15" (.literal 0),
           .ite (.lt (.localVar "_verity_slice_tmp_14") (.literal 1)) [.panic .arithmeticOverflow]
             [.assignVar "_verity_slice_tmp_15" (.sub (.localVar "_verity_slice_tmp_14") (.literal 1))],
           .letVar "_verity_slice_tmp_16" (.localVar "_verity_slice_tmp_15"),
           .letVar "_verity_slice_tmp_17" (.localVar "_verity_slice_tmp_16"),
           .letVar "_verity_slice_tmp_13" (.bitAnd (.localVar "prevWorker") (.literal addrMask)),
           .setStructMember "workerActiveClaims" (.localVar "_verity_slice_tmp_13") "__solidity_value" (.bitAnd (.localVar "_verity_slice_tmp_17") (.literal 255))] =
          .continue (setWB s0 wAfterClaims c7) := by
        have hev14 : evalExpr oracle escrowFields (setWB s0 w0 c1) (.bitAnd (.localVar "activeClaims") (.literal 255)) = some ac := by
          rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
          simp only [setWB_bindings, c1, lookup_bind_ite, String.reduceEq, ↓reduceIte, b12, bitAnd_u8Mask_eq hac_lt]
        rw [step_letVar hev14]; change execStmtList oracle escrowFields (setWB s0 w0 c2) _ = _
        rw [step_letVar (evalExpr_literal_lt _ _ _ (n := 0) (by decide))]; change execStmtList oracle escrowFields (setWB s0 w0 c3) _ = _
        have hlt1 : evalExpr oracle escrowFields (setWB s0 w0 c3) (.lt (.localVar "_verity_slice_tmp_14") (.literal 1)) = some 0 := by
          rw [evalExpr_lt (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
          simp only [setWB_bindings, c3, lookup_bind_ite, String.reduceEq, ↓reduceIte, c2,
            decide_eq_false (show ¬(ac < 1) by omega), boolWord, Bool.false_eq_true, ↓reduceIte]
        have hsub1 : evalExpr oracle escrowFields (setWB s0 w0 c3) (.sub (.localVar "_verity_slice_tmp_14") (.literal 1)) = some (ac - 1) := by
          rw [evalExpr_sub (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
          simp only [setWB_bindings, c3, lookup_bind_ite, String.reduceEq, ↓reduceIte, c2,
            uint256_sub_val_of_le (show ac < 2 ^ 256 by omega) (show 1 ≤ ac by omega)]
        rw [fwd_ite_false_seq hlt1 (by rw [step_assignVar hsub1]; rfl)]
        change execStmtList oracle escrowFields (setWB s0 w0 c4) _ = _
        rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 c4) (.localVar "_verity_slice_tmp_15") = some (ac - 1) by
          simp only [evalExpr_localVar, setWB_bindings, c4, lookup_bind_same'])]
        change execStmtList oracle escrowFields (setWB s0 w0 c5) _ = _
        rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 c5) (.localVar "_verity_slice_tmp_16") = some (ac - 1) by
          simp only [evalExpr_localVar, setWB_bindings, c5, lookup_bind_same'])]
        change execStmtList oracle escrowFields (setWB s0 w0 c6) _ = _
        have hev13 : evalExpr oracle escrowFields (setWB s0 w0 c6) (.bitAnd (.localVar "prevWorker") (.literal addrMask)) = some prevWkr := by
          rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
          simp only [setWB_bindings, c6, c5, c4, c3, c2, c1, lookup_bind_ite, String.reduceEq, ↓reduceIte, hwkr12,
            bitAnd_addrMask_eq hwkr_lt]
        rw [step_letVar hev13]; change execStmtList oracle escrowFields (setWB s0 w0 c7) _ = _
        rw [fwd_setWorkerActiveClaims_wb (k := prevWkr) (v := ac - 1)
          (by simp only [evalExpr_localVar, setWB_bindings, c7, lookup_bind_same'])
          (by rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
              simp only [setWB_bindings, c7, lookup_bind_ite, String.reduceEq, ↓reduceIte, c6,
                bitAnd_u8Mask_eq (show ac - 1 < 2 ^ 8 by omega)])]
        simp only [wAfterClaims, hac, ↓reduceIte]; rfl
      rw [fwd_ite_true_seq (by simp only [evalExpr_localVar, setWB_bindings, c1, lookup_bind_same']) one_ne_zero hbody]
    · let c1 := bindValue b12 "_verity_slice_tmp_12" 0
      refine ⟨c1, by simp only [c1, lookup_bind_ite, String.reduceEq, ↓reduceIte, htid12],
        by simp only [c1, lookup_bind_ite, String.reduceEq, ↓reduceIte, hwkr12], ?_⟩
      have hev12 : evalExpr oracle escrowFields (setWB s0 w0 b12)
          (.gt (.bitAnd (.localVar "activeClaims") (.literal 255)) (.literal 0)) = some 0 := by
        rw [evalExpr_gt (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
          (evalExpr_literal_lt _ _ _ (by decide))]
        simp only [setWB_bindings, b12, lookup_bind_same', bitAnd_u8Mask_eq hac_lt, decide_eq_false hac,
          boolWord, Bool.false_eq_true, ↓reduceIte]
      rw [step_letVar hev12]; change execStmtList oracle escrowFields (setWB s0 w0 c1) _ = _
      rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, c1, lookup_bind_same'])]
      simp only [wAfterClaims, hac, ↓reduceIte]
  obtain ⟨bC, htidC, hwkrC, hstep_claims⟩ := hclaims_step
  have hts_ac : wAfterClaims.blockTimestamp = before.blockTimestamp := by
    simp only [wAfterClaims]; split <;> rfl
  let d1 := bindValue bC "_verity_slice_tmp_19" ts
  let d2 := bindValue d1 "_verity_slice_tmp_20" ts
  let d3 := bindValue d2 "_verity_slice_tmp_21" 0
  let d4 := bindValue d3 "_verity_slice_tmp_21" (ts + 60)
  let d5 := bindValue d4 "_verity_slice_tmp_22" (ts + 60)
  let d6 := bindValue d5 "_verity_slice_tmp_23" (ts + 60)
  let d7 := bindValue d6 "_verity_slice_tmp_18" prevWkr
  let d8 := bindValue d7 "_verity_slice_tmp_24" 0
  let d9 := bindValue d8 "_verity_slice_tmp_25" prevWkr
  have hfull :
      executeBody oracle escrowFields before bindings (escrowFn 25).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) =
        .ok ⟨true, [], wEmit⟩ := by
    rw [executeBody_eq_finishFrame]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 bindings) (escrowFn 25).body) = _
    rw [reclaimExpiredClaim_body_eq]
    rw [fwd_abi_guard_pass (idx := 0) (bound := 18446744073709551616) (by decide) (by decide)
      (by exact hclean)]
    rw [hstep_st]
    have hevca : evalExpr oracle escrowFields (setWB s0 w0 b4)
        (.structMember "taskClaimedAt" (.param "taskId") "__solidity_value") = some claimedAt :=
      evalExpr_structMember_taskClaimedAt oracle (setWB s0 w0 b4) (.param "taskId") tid (by simp [evalExpr_param, htid4])
    rw [step_letVar hevca]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b5) _) = _
    have hev7 : evalExpr oracle escrowFields (setWB s0 w0 b5)
        (.eq (.bitAnd (.localVar "claimedAt") (.literal u64Mask)) (.literal 0)) = some 0 := by
      rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
        (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, b5, lookup_bind_same', bitAnd_u64Mask_eq hca_lt,
        decide_eq_false (show claimedAt ≠ 0 by omega), boolWord, Bool.false_eq_true, ↓reduceIte]
    rw [step_letVar hev7]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b6) _) = _
    rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b6) (.localVar "_verity_slice_tmp_7") = some 0 by
      simp only [evalExpr_localVar, setWB_bindings, b6, lookup_bind_same'])]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b7) _) = _
    have hinner_ca : execStmtList oracle escrowFields (setWB s0 w0 b7)
        [.letVar "_verity_slice_tmp_4" (.bitAnd (.localVar "claimedAt") (.literal u64Mask)),
         .letVar "_verity_slice_tmp_5" (.literal 0),
         .ite (.lt (.add (.localVar "_verity_slice_tmp_4") (.literal 86400)) (.localVar "_verity_slice_tmp_4"))
           [.panic .arithmeticOverflow]
           [.assignVar "_verity_slice_tmp_5" (.add (.localVar "_verity_slice_tmp_4") (.literal 86400))],
         .letVar "_verity_slice_tmp_6" (.localVar "_verity_slice_tmp_5"),
         .assignVar "_verity_slice_tmp_8" (.le .blockTimestamp (.localVar "_verity_slice_tmp_6"))] =
        .continue (setWB s0 w0 b7e) := by
      have hev4 : evalExpr oracle escrowFields (setWB s0 w0 b7) (.bitAnd (.localVar "claimedAt") (.literal u64Mask)) = some claimedAt := by
        rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
        simp only [setWB_bindings, b7, b6, lookup_bind_ite, String.reduceEq, ↓reduceIte, b5, bitAnd_u64Mask_eq hca_lt]
      rw [step_letVar hev4]; change execStmtList oracle escrowFields (setWB s0 w0 b7a) _ = _
      rw [step_letVar (evalExpr_literal_lt _ _ _ (n := 0) (by decide))]; change execStmtList oracle escrowFields (setWB s0 w0 b7b) _ = _
      have hadd : evalExpr oracle escrowFields (setWB s0 w0 b7b) (.add (.localVar "_verity_slice_tmp_4") (.literal 86400)) = some (claimedAt + 86400) := by
        rw [evalExpr_add (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
        simp only [setWB_bindings, b7b, lookup_bind_ite, String.reduceEq, ↓reduceIte, b7a,
          uint256_add_val_of_lt (show claimedAt + 86400 < 2 ^ 256 by omega)]
      have hlt : evalExpr oracle escrowFields (setWB s0 w0 b7b)
          (.lt (.add (.localVar "_verity_slice_tmp_4") (.literal 86400)) (.localVar "_verity_slice_tmp_4")) = some 0 := by
        rw [evalExpr_lt hadd (evalExpr_localVar _ _ _ _)]
        simp only [setWB_bindings, b7b, lookup_bind_ite, String.reduceEq, ↓reduceIte, b7a,
          decide_eq_false (show ¬(claimedAt + 86400 < claimedAt) by omega), boolWord, Bool.false_eq_true, ↓reduceIte]
      rw [fwd_ite_false_seq hlt (by rw [step_assignVar hadd]; rfl)]
      change execStmtList oracle escrowFields (setWB s0 w0 b7c) _ = _
      rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b7c) (.localVar "_verity_slice_tmp_5") = some (claimedAt + 86400) by
        simp only [evalExpr_localVar, setWB_bindings, b7c, lookup_bind_same'])]
      change execStmtList oracle escrowFields (setWB s0 w0 b7d) _ = _
      have hle : evalExpr oracle escrowFields (setWB s0 w0 b7d) (.le .blockTimestamp (.localVar "_verity_slice_tmp_6")) = some 0 := by
        rw [evalExpr_le (evalExpr_blockTimestamp _ _ _) (evalExpr_localVar _ _ _ _)]
        simp only [setWB_world, setWB_bindings, b7d, lookup_bind_same', show w0.blockTimestamp = before.blockTimestamp from rfl,
          decide_eq_false (show ¬(before.blockTimestamp.val ≤ claimedAt + 86400) by omega),
          boolWord, Bool.false_eq_true, ↓reduceIte]
      rw [step_assignVar hle]; rfl
    rw [fwd_ite_false_seq (by simp only [evalExpr_localVar, setWB_bindings, b7, lookup_bind_ite, String.reduceEq, ↓reduceIte, b6]) hinner_ca]
    rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b7e) (.localVar "_verity_slice_tmp_8") = some 0 by
      simp only [evalExpr_localVar, setWB_bindings, b7e, lookup_bind_same'])]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b8) _) = _
    rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b8, lookup_bind_same'])]
    have hev10 : evalExpr oracle escrowFields (setWB s0 w0 b8)
        (.gt .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "deadline") (.literal u64Mask))) = some 0 := by
      rw [evalExpr_gt (evalExpr_blockTimestamp _ _ _)
        (evalExpr_bitAnd (evalExpr_structMember_tasks_deadline oracle _ _ tid
          (by simp only [evalExpr_param, setWB_bindings, b8, b7e, b7d, b7c, b7b, b7a, b7, b6, b5,
            lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4]))
          (evalExpr_literal_lt _ _ _ (by decide)))]
      simp only [setWB_world, show w0.blockTimestamp = before.blockTimestamp from rfl,
        show taskDeadline oracle w0 tid = taskDeadline oracle before tid from rfl,
        bitAnd_u64Mask_eq (taskDeadline_lt oracle before tid),
        decide_eq_false (show ¬(taskDeadline oracle before tid < before.blockTimestamp.val) by
          change before.blockTimestamp.val ≤ taskDeadline oracle before tid at hbefore_dl; omega),
        boolWord, Bool.false_eq_true, ↓reduceIte]
    rw [step_letVar hev10]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b9) _) = _
    rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b9, lookup_bind_same'])]
    have hevpw : evalExpr oracle escrowFields (setWB s0 w0 b9) (.structMember "_tasks" (.param "taskId") "worker") = some prevWkr := by
      rw [evalExpr_structMember_tasks_worker oracle _ _ tid
        (by simp only [evalExpr_param, setWB_bindings, b9, b8, b7e, b7d, b7c, b7b, b7a, b7, b6, b5,
          lookup_bind_ite, String.reduceEq, ↓reduceIte, htid4])]; rfl
    rw [step_letVar hevpw]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b10) _) = _
    have hev11 : evalExpr oracle escrowFields (setWB s0 w0 b10) (.bitAnd (.localVar "prevWorker") (.literal addrMask)) = some prevWkr := by
      rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, b10, lookup_bind_same', bitAnd_addrMask_eq hwkr_lt]
    rw [step_letVar hev11]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b11) _) = _
    have hevac : evalExpr oracle escrowFields (setWB s0 w0 b11)
        (.structMember "workerActiveClaims" (.localVar "_verity_slice_tmp_11") "__solidity_value") = some ac :=
      evalExpr_structMember_workerActiveClaims oracle (setWB s0 w0 b11) (.localVar "_verity_slice_tmp_11") prevWkr
        (by simp only [evalExpr_localVar, setWB_bindings, b11, lookup_bind_same'])
    rw [step_letVar hevac]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b12) _) = _
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b12) (_ :: _ :: (escrowFn 25).body.drop 21)) = _
    rw [hstep_claims]
    have hdrop21 : (escrowFn 25).body.drop 21 =
        [ .letVar "_verity_slice_tmp_19" (.bitAnd .blockTimestamp (.literal u64Mask)),
          .letVar "_verity_slice_tmp_20" (.bitAnd (.localVar "_verity_slice_tmp_19") (.literal u64Mask)),
          .letVar "_verity_slice_tmp_21" (.literal 0),
          .ite (.lt (.literal u64Mask) (.add (.localVar "_verity_slice_tmp_20") (.literal 60)))
            [.panic .arithmeticOverflow]
            [.assignVar "_verity_slice_tmp_21" (.add (.localVar "_verity_slice_tmp_20") (.literal 60))],
          .letVar "_verity_slice_tmp_22" (.localVar "_verity_slice_tmp_21"),
          .letVar "_verity_slice_tmp_23" (.localVar "_verity_slice_tmp_22"),
          .letVar "_verity_slice_tmp_18" (.bitAnd (.localVar "prevWorker") (.literal addrMask)),
          .setStructMember2 "reopenCooldownUntil" (.param "taskId") (.localVar "_verity_slice_tmp_18") "__solidity_value" (.bitAnd (.localVar "_verity_slice_tmp_23") (.literal u64Mask)),
          .letVar "_verity_slice_tmp_24" (.literal 0),
          .setStructMember "taskClaimedAt" (.param "taskId") "__solidity_value" (.bitAnd (.localVar "_verity_slice_tmp_24") (.literal u64Mask)),
          .setStructMember "_tasks" (.param "taskId") "worker" (.literal 0),
          .setStructMember "_tasks" (.param "taskId") "state" (.literal 0),
          .letVar "_verity_slice_tmp_25" (.bitAnd (.localVar "prevWorker") (.literal addrMask)),
          .emit "TaskReopened" [.param "taskId", .localVar "_verity_slice_tmp_25", .literal 0],
          .stop ] := rfl
    rw [hdrop21]
    have hev19 : evalExpr oracle escrowFields (setWB s0 wAfterClaims bC) (.bitAnd .blockTimestamp (.literal u64Mask)) = some ts := by
      rw [evalExpr_bitAnd (evalExpr_blockTimestamp _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_world, hts_ac, show before.blockTimestamp.val = ts from rfl, bitAnd_u64Mask_eq hts_lt]
    rw [step_letVar hev19]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wAfterClaims d1) _) = _
    have hev20 : evalExpr oracle escrowFields (setWB s0 wAfterClaims d1) (.bitAnd (.localVar "_verity_slice_tmp_19") (.literal u64Mask)) = some ts := by
      rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, d1, lookup_bind_same', bitAnd_u64Mask_eq hts_lt]
    rw [step_letVar hev20]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wAfterClaims d2) _) = _
    rw [step_letVar (evalExpr_literal_lt _ _ _ (n := 0) (by decide))]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wAfterClaims d3) _) = _
    have hadd60 : evalExpr oracle escrowFields (setWB s0 wAfterClaims d3) (.add (.localVar "_verity_slice_tmp_20") (.literal 60)) = some (ts + 60) := by
      rw [evalExpr_add (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, d3, lookup_bind_ite, String.reduceEq, ↓reduceIte, d2,
        uint256_add_val_of_lt (show ts + 60 < 2 ^ 256 by omega)]
    have hlt60 : evalExpr oracle escrowFields (setWB s0 wAfterClaims d3)
        (.lt (.literal u64Mask) (.add (.localVar "_verity_slice_tmp_20") (.literal 60))) = some 0 := by
      rw [evalExpr_lt (evalExpr_literal_lt _ _ _ (by decide)) hadd60]
      simp only [decide_eq_false (show ¬(u64Mask < ts + 60) by unfold u64Mask; omega),
        boolWord, Bool.false_eq_true, ↓reduceIte]
    rw [fwd_ite_false_seq hlt60 (by rw [step_assignVar hadd60]; rfl)]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wAfterClaims d4) _) = _
    rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 wAfterClaims d4) (.localVar "_verity_slice_tmp_21") = some (ts + 60) by
      simp only [evalExpr_localVar, setWB_bindings, d4, lookup_bind_same'])]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wAfterClaims d5) _) = _
    rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 wAfterClaims d5) (.localVar "_verity_slice_tmp_22") = some (ts + 60) by
      simp only [evalExpr_localVar, setWB_bindings, d5, lookup_bind_same'])]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wAfterClaims d6) _) = _
    have hev18 : evalExpr oracle escrowFields (setWB s0 wAfterClaims d6) (.bitAnd (.localVar "prevWorker") (.literal addrMask)) = some prevWkr := by
      rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, d6, d5, d4, d3, d2, d1, lookup_bind_ite, String.reduceEq, ↓reduceIte, hwkrC,
        bitAnd_addrMask_eq hwkr_lt]
    rw [step_letVar hev18]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wAfterClaims d7) _) = _
    rw [fwd_setReopenCooldown_wb (k1 := tid) (k2 := prevWkr) (v := ts + 60)
      (by simp only [evalExpr_param, setWB_bindings, d7, d6, d5, d4, d3, d2, d1, lookup_bind_ite, String.reduceEq, ↓reduceIte, htidC])
      (by simp only [evalExpr_localVar, setWB_bindings, d7, lookup_bind_same'])
      (by rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
          simp only [setWB_bindings, d7, lookup_bind_ite, String.reduceEq, ↓reduceIte, d6,
            bitAnd_u64Mask_eq (show ts + 60 < 2 ^ 64 by omega)])]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wCooldown d7) _) = _
    rw [step_letVar (evalExpr_literal_lt _ _ _ (n := 0) (by decide))]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wCooldown d8) _) = _
    rw [fwd_setTaskClaimedAt_wb (k := tid) (v := 0)
      (by simp only [evalExpr_param, setWB_bindings, d8, d7, d6, d5, d4, d3, d2, d1, lookup_bind_ite, String.reduceEq, ↓reduceIte, htidC])
      (by rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
          simp only [setWB_bindings, d8, lookup_bind_same']; decide)]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wClaimed0 d8) _) = _
    rw [fwd_setTaskWorker_wb (k := tid) (v := 0)
      (by simp only [evalExpr_param, setWB_bindings, d8, d7, d6, d5, d4, d3, d2, d1, lookup_bind_ite, String.reduceEq, ↓reduceIte, htidC])
      (evalExpr_literal_lt _ _ _ (n := 0) (by decide))]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wWkr0 d8) _) = _
    rw [step_setTaskState_wb (k := tid) (v := 0)
      (by simp only [evalExpr_param, setWB_bindings, d8, d7, d6, d5, d4, d3, d2, d1, lookup_bind_ite, String.reduceEq, ↓reduceIte, htidC])
      (evalExpr_literal_lt _ _ _ (n := 0) (by decide))]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wOpen d8) _) = _
    have hev25 : evalExpr oracle escrowFields (setWB s0 wOpen d8) (.bitAnd (.localVar "prevWorker") (.literal addrMask)) = some prevWkr := by
      rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, d8, d7, d6, d5, d4, d3, d2, d1, lookup_bind_ite, String.reduceEq, ↓reduceIte, hwkrC,
        bitAnd_addrMask_eq hwkr_lt]
    rw [step_letVar hev25]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wOpen d9) _) = _
    have hemit : execStmtList oracle escrowFields (setWB s0 wOpen d9)
        [.emit "TaskReopened" [.param "taskId", .localVar "_verity_slice_tmp_25", .literal 0], .stop] =
        execStmtList oracle escrowFields (setWB s0 wEmit d9) [.stop] := by
      simp only [execStmtList, execStmt, evalExprList, evalExpr_param, evalExpr_localVar, evalExpr_literal,
        wordNormalize_lt 0 (by decide), Bind.bind, Option.bind, Pure.pure, setWB_bindings,
        d9, d8, d7, d6, d5, d4, d3, d2, d1, lookup_bind_ite, String.reduceEq, ↓reduceIte, htidC]; rfl
    rw [hemit, fwd_stop, finishFrame_stop_observed]; rfl
  -- Storage framing for non-slot-1 locations
  have hpres : ∀ s, (s = 5 ∨ s = rawReentrancyLockSlot ∨ (∃ a, s = withdrawableSlot oracle a) ∨
      (∃ id off, off < 12 ∧ s = taskSlot oracle id off ∧ s ≠ taskSlot oracle tid 1)) →
      wEmit.storage s = before.storage s := by
    intro s hs
    have hne_t1 : taskSlot oracle tid 1 ≠ s := by
      rcases hs with rfl | rfl | ⟨a, rfl⟩ | ⟨id, off, hoff, rfl, hne⟩
      · exact (hcol.scalar_ne_task 5 tid 1 (by simp [isScalarSlot]) (by decide)).symm
      · exact (hcol.scalar_ne_task rawReentrancyLockSlot tid 1 (by simp [isScalarSlot]) (by decide)).symm
      · exact (hcol.withdrawable_ne_task a tid 1 (by decide)).symm
      · exact hne.symm
    have hne13 : taskClaimedAtSlot oracle tid ≠ s := by
      rcases hs with rfl | rfl | ⟨a, rfl⟩ | ⟨id, off, hoff, rfl, _⟩
      · exact hcol.aux1_ne_scalar 13 tid 5 (by simp [isAuxMap1Base]) (by simp [isScalarSlot])
      · exact hcol.aux1_ne_scalar 13 tid rawReentrancyLockSlot (by simp [isAuxMap1Base]) (by simp [isScalarSlot])
      · exact hcol.aux1_ne_withdrawable 13 tid a (by simp [isAuxMap1Base])
      · exact hcol.aux1_ne_task 13 tid id off (by simp [isAuxMap1Base]) hoff
    have hne14 : reopenCooldownSlot oracle tid prevWkr ≠ s := by
      rcases hs with rfl | rfl | ⟨a, rfl⟩ | ⟨id, off, hoff, rfl, _⟩
      · exact hcol.aux2_ne_scalar 14 tid prevWkr 0 5 (by simp [isAuxMap2Base]) (by decide) (by simp [isScalarSlot])
      · exact hcol.aux2_ne_scalar 14 tid prevWkr 0 rawReentrancyLockSlot (by simp [isAuxMap2Base]) (by decide) (by simp [isScalarSlot])
      · exact hcol.aux2_ne_withdrawable 14 tid prevWkr 0 a (by simp [isAuxMap2Base]) (by decide)
      · exact hcol.aux2_ne_task 14 tid prevWkr 0 id off (by simp [isAuxMap2Base]) (by decide) hoff
    have hne12 : workerActiveClaimsSlot oracle prevWkr ≠ s := by
      rcases hs with rfl | rfl | ⟨a, rfl⟩ | ⟨id, off, hoff, rfl, _⟩
      · exact hcol.aux1_ne_scalar 12 prevWkr 5 (by simp [isAuxMap1Base]) (by simp [isScalarSlot])
      · exact hcol.aux1_ne_scalar 12 prevWkr rawReentrancyLockSlot (by simp [isAuxMap1Base]) (by simp [isScalarSlot])
      · exact hcol.aux1_ne_withdrawable 12 prevWkr a (by simp [isAuxMap1Base])
      · exact hcol.aux1_ne_task 12 prevWkr id off (by simp [isAuxMap1Base]) hoff
    change wOpen.storage s = before.storage s
    simp only [wOpen, wWkr0, wClaimed0, wCooldown,
      modifySlot_other _ _ _ _ hne_t1, modifySlot_other _ _ _ _ hne13, modifySlot_other _ _ _ _ hne14]
    dsimp only [wAfterClaims]; split
    · exact modifySlot_other _ _ _ _ hne12
    · rfl
  have hst_open : taskState oracle wEmit tid = 0 := by
    have hlt0 : ∀ x, packedWordWrite x 0 { offset := 160, width := 8 } < 2 ^ 256 := fun _ => (Uint256.or _ _).isLt
    change readPacked (wOpen.storage (taskSlot oracle tid 1)).val { offset := 160, width := 8 } = 0
    simp only [wOpen, modifySlot_same, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
      Nat.mod_eq_of_lt (hlt0 _), readPacked_packedWordWrite_same _ 0 { offset := 160, width := 8 } (by decide)]
    decide
  have hwkr_zero : taskWorker oracle wEmit tid = 0 := by
    have hlt0s : ∀ x, packedWordWrite x 0 { offset := 160, width := 8 } < 2 ^ 256 := fun _ => (Uint256.or _ _).isLt
    have hlt0w : ∀ x, packedWordWrite x 0 { offset := 0, width := 160 } < 2 ^ 256 := fun _ => (Uint256.or _ _).isLt
    have hdisj : ∀ x, readPacked (packedWordWrite x 0 { offset := 160, width := 8 }) { offset := 0, width := 160 } =
        readPacked x { offset := 0, width := 160 } := fun x =>
      readPacked_packedWordWrite_disjoint x 0 { offset := 160, width := 8 } { offset := 0, width := 160 }
        (by decide) (by decide) (Or.inr (by decide))
    change readPacked (wOpen.storage (taskSlot oracle tid 1)).val { offset := 0, width := 160 } = 0
    simp only [wOpen, wWkr0, modifySlot_same, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
      Nat.mod_eq_of_lt (hlt0s _), hdisj, Nat.mod_eq_of_lt (hlt0w _),
      readPacked_packedWordWrite_same _ 0 { offset := 0, width := 160 } (by decide)]
    decide
  have hw_eq : ∀ a, a < 2 ^ 160 → withdrawableVal oracle wEmit a = withdrawableVal oracle before a :=
    fun a _ => by simp only [withdrawableVal, hpres _ (Or.inr (Or.inr (Or.inl ⟨a, rfl⟩)))]
  have hst_other : ∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle wEmit id = taskState oracle before id := by
    intro id hid hne
    have hne_s : taskSlot oracle id 1 ≠ taskSlot oracle tid 1 := by
      intro hEq; have hm := (hcol.task_inj id tid 1 1 (by decide) (by decide) hEq).1
      rw [Nat.mod_eq_of_lt hid, Nat.mod_eq_of_lt htid64] at hm; exact hne hm
    simp only [taskState, hpres _ (Or.inr (Or.inr (Or.inr ⟨id, 1, by decide, rfl, hne_s⟩)))]
  have hbal_eq : wEmit.selfBalance = before.selfBalance := by
    change wOpen.selfBalance = before.selfBalance
    simp only [wOpen, wWkr0, wClaimed0, wCooldown, wAfterClaims]; split <;> rfl
  have hlock_eq : reentrancyLockVal wEmit = reentrancyLockVal before := by
    simp only [reentrancyLockVal, hpres rawReentrancyLockSlot (Or.inr (Or.inl rfl))]
  have hsol_new : SolvencyInvariant oracle wEmit := by
    have hnxt_eq : nextTaskIdVal wEmit = nextTaskIdVal before := by
      simp only [nextTaskIdVal, hpres 5 (Or.inl rfl)]
    have hcli_eq : ∀ id, id < 2 ^ 64 → taskClient oracle wEmit id = taskClient oracle before id := by
      intro id _
      have hne_s : taskSlot oracle id 0 ≠ taskSlot oracle tid 1 := fun h =>
        (by decide : (0 : Nat) ≠ 1) (hcol.task_inj id tid 0 1 (by decide) (by decide) h).2
      simp only [taskClient, hpres _ (Or.inr (Or.inr (Or.inr ⟨id, 0, by decide, rfl, hne_s⟩)))]
    have hesc_eq : ∀ id, id < 2 ^ 64 → taskEscrow oracle wEmit id = taskEscrow oracle before id := by
      intro id _
      have hne_s : taskSlot oracle id 2 ≠ taskSlot oracle tid 1 := fun h =>
        (by decide : (2 : Nat) ≠ 1) (hcol.task_inj id tid 2 1 (by decide) (by decide) h).2
      simp only [taskEscrow, hpres _ (Or.inr (Or.inr (Or.inr ⟨id, 2, by decide, rfl, hne_s⟩)))]
    have hbond_eq : ∀ id, id < 2 ^ 64 → taskBond oracle wEmit id = taskBond oracle before id := by
      intro id _
      have hne_s : taskSlot oracle id 11 ≠ taskSlot oracle tid 1 := fun h =>
        (by decide : (11 : Nat) ≠ 1) (hcol.task_inj id tid 11 1 (by decide) (by decide) h).2
      simp only [taskBond, hpres _ (Or.inr (Or.inr (Or.inr ⟨id, 11, by decide, rfl, hne_s⟩)))]
    have htotW : totalWithdrawable oracle wEmit = totalWithdrawable oracle before := by
      unfold totalWithdrawable; exact Finset.sum_congr rfl (fun x _ => hw_eq x.val x.isLt)
    have htotE : totalActiveEscrow oracle wEmit = totalActiveEscrow oracle before := by
      unfold totalActiveEscrow; rw [hnxt_eq]
      refine Finset.sum_congr rfl (fun x hx => ?_)
      have hx64 : x < 2 ^ 64 := Nat.lt_trans (Finset.mem_range.mp hx) (nextTaskIdVal_lt before)
      by_cases hxt : x = tid
      · subst hxt; simp only [taskActiveEscrow, hst_open, show taskState oracle before tid = 1 from hst,
          isActiveEscrowState, hesc_eq tid hx64]; rfl
      · simp only [taskActiveEscrow, hst_other x hx64 hxt, hesc_eq x hx64]
    have htotB : totalActiveBond oracle wEmit = totalActiveBond oracle before := by
      unfold totalActiveBond; rw [hnxt_eq]
      refine Finset.sum_congr rfl (fun x hx => ?_)
      have hx64 : x < 2 ^ 64 := Nat.lt_trans (Finset.mem_range.mp hx) (nextTaskIdVal_lt before)
      by_cases hxt : x = tid
      · subst hxt; simp only [taskActiveBond, hst_open, show taskState oracle before tid = 1 from hst]; rfl
      · simp only [taskActiveBond, hst_other x hx64 hxt, hbond_eq x hx64]
    refine ⟨?_, ?_⟩
    · have h0 := hlive.solvent.1; unfold totalLiabilities at h0 ⊢
      rw [htotW, htotE, htotB, hbal_eq]; exact h0
    · intro id hid hge; rw [hnxt_eq] at hge; rw [hcli_eq id hid]; exact hlive.solvent.2 id hid hge
  exact ⟨⟨true, [], wEmit⟩, hfull, rfl, hst_open, hwkr_zero, hw_eq, hst_other, hbal_eq, hlock_eq, hsol_new⟩

/-! ### `resolveChallenge` (`escrowFn 32`) — Owner Adjudication Liveness (`challengerWon` ∈ {true, false}) -/

private theorem resolveChallenge_prefix_eq :
    (escrowFn 32).body.take 22 =
      [ .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty],
        .ite (.lt (.calldataload (.literal 36)) (.literal 2)) [] [.revertEmpty],
        .letVar "_verity_slice_tmp_0" (.logicalNot (.eq (.bitAnd (.storage "_owner") (.literal addrMask)) (.bitAnd .caller (.literal addrMask)))),
        .ite (.localVar "_verity_slice_tmp_0") [.letVar "_verity_slice_tmp_1" (.bitAnd .caller (.literal addrMask)), .requireError (.literal 0) "OwnableUnauthorizedAccount" [.localVar "_verity_slice_tmp_1"]] [],
        .letVar "_verity_slice_tmp_2" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_2") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_3" (.structMember "_tasks" (.param "taskId") "state"),
        .ite (.lt (.localVar "_verity_slice_tmp_3") (.literal 9)) [] [.panicCode (.literal 33)],
        .letVar "_verity_slice_tmp_4" (.bitAnd (.localVar "_verity_slice_tmp_3") (.literal 255)),
        .letVar "_verity_slice_tmp_5" (.logicalNot (.eq (.localVar "_verity_slice_tmp_4") (.literal 5))),
        .ite (.localVar "_verity_slice_tmp_5") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_6" (.gt .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "resolutionDeadline") (.literal u64Mask))),
        .ite (.localVar "_verity_slice_tmp_6") [.requireError (.literal 0) "DeadlinePassed" []] [],
        .letVar "_verity_slice_tmp_7" (.eq (.bitAnd .caller (.literal addrMask)) (.bitAnd (.structMember "_tasks" (.param "taskId") "worker") (.literal addrMask))),
        .letVar "_verity_slice_tmp_8" (.localVar "_verity_slice_tmp_7"),
        .ite (.localVar "_verity_slice_tmp_7") [] [.assignVar "_verity_slice_tmp_8" (.eq (.bitAnd .caller (.literal addrMask)) (.bitAnd (.structMember "_tasks" (.param "taskId") "challenger") (.literal addrMask)))],
        .letVar "_verity_slice_tmp_9" (.localVar "_verity_slice_tmp_8"),
        .ite (.localVar "_verity_slice_tmp_9") [.requireError (.literal 0) "NotParticipant" []] [],
        .letVar "escrow" (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)),
        .letVar "bond" (.bitAnd (.structMember "_tasks" (.param "taskId") "bondWei") (.literal u128Mask)),
        .setStructMember "_tasks" (.param "taskId") "state" (.literal 6),
        .letVar "bondSlashed" (.literal 0) ] := rfl

/-- Owner adjudication in `Disputed (5)` with `challengerWon = 1 (true)` before `resolutionDeadline`:
    guaranteed to succeed (even while paused!), transitions to `Resolved (6)`, refunds 100% of
    `escrowWei` to `client` and 100% of `bondWei` to `challenger` (even if `client == challenger`!),
    preserving `SolvencyInvariant`. -/
theorem resolveChallenge_live_challengerWon (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hlive : EscrowLivenessState oracle before (lookupValue bindings "taskId"))
    (hclean0 : wordNormalize (before.calldata.getD 0 0) < 2 ^ 64)
    (hclean1 : wordNormalize (before.calldata.getD 1 0) < 2)
    (hwon : lookupValue bindings "challengerWon" = 1)
    (hst : taskState oracle before (lookupValue bindings "taskId") = 5)
    (howner : before.sender.val = ownerAddr before)
    (htime : before.blockTimestamp.val ≤ taskResolutionDeadline oracle before (lookupValue bindings "taskId"))
    (hne_wkr : before.sender.val ≠ taskWorker oracle before (lookupValue bindings "taskId"))
    (hne_chal : before.sender.val ≠ taskChallenger oracle before (lookupValue bindings "taskId")) :
    let tid := lookupValue bindings "taskId"
    let client := taskClient oracle before tid
    let challenger := taskChallenger oracle before tid
    let escrow := taskEscrow oracle before tid
    let bond := taskBond oracle before tid
    let credits : List (Nat × Nat) := [(client, escrow), (challenger, bond)]
    ∃ res : FrameResult,
      executeBody oracle escrowFields before bindings (escrowFn 32).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok res ∧
      res.success = true ∧
      taskState oracle res.world tid = 6 ∧
      (∀ a, a < 2 ^ 160 →
        withdrawableVal oracle res.world a = withdrawableVal oracle before a + creditSum a credits) ∧
      totalWithdrawable oracle res.world = totalWithdrawable oracle before + (escrow + bond) ∧
      totalActiveEscrow oracle res.world + escrow = totalActiveEscrow oracle before ∧
      totalActiveBond oracle res.world + bond = totalActiveBond oracle before ∧
      reentrancyLockVal res.world = reentrancyLockVal before ∧
      res.world.selfBalance = before.selfBalance ∧
      SolvencyInvariant oracle res.world := by
  intro tid client challenger escrow bond credits
  have htid64 : tid < 2 ^ 64 := hlive.task_wf.tid_lt
  have hc_ne0 : client ≠ 0 := hlive.task_wf.client_ne0
  have hown_lt : ownerAddr before < 2 ^ 160 := ownerAddr_lt before
  have hcli_lt : client < 2 ^ 160 := taskClient_lt oracle before tid
  have hchal_lt : challenger < 2 ^ 160 := taskChallenger_lt oracle before tid
  have hwkr_lt : taskWorker oracle before tid < 2 ^ 160 := taskWorker_lt oracle before tid
  have hesc_lt : escrow < 2 ^ 128 := taskEscrow_lt oracle before tid
  have hbond_lt : bond < 2 ^ 128 := taskBond_lt oracle before tid
  have htae : taskActiveEscrow oracle before tid = escrow := by
    have ha : isActiveEscrowState (taskState oracle before tid) = true := hlive.task_wf.active_state
    simp only [taskActiveEscrow, ha, ↓reduceIte]; rfl
  have htab : taskActiveBond oracle before tid = bond := by
    have heq5 : (taskState oracle before tid == 5) = true := by
      change taskState oracle before tid = 5 at hst; simp [hst]
    simp only [taskActiveBond, heq5, ↓reduceIte]; rfl
  have hcred_lt : ∀ p ∈ credits, p.1 < 2 ^ 160 := by
    intro p hp; simp only [credits, List.mem_cons, List.not_mem_nil, or_false] at hp
    rcases hp with rfl | rfl <;> assumption
  have hcred_sum_eq : (credits.map Prod.snd).sum = escrow + bond := by
    simp only [credits, List.map_cons, List.map_nil, List.sum_cons, List.sum_nil, Nat.add_zero]
  let w0 := beginTransaction before
  let s0 := initDenoteState w0 bindings byteCalls immutables
  have hsol0 : SolvencyStateEq oracle before w0 := SolvencyStateEq.of_storage_eq rfl (fun _ => rfl)
  let b0 := bindValue bindings "_verity_slice_tmp_0" 0
  let b1 := bindValue b0 "_verity_slice_tmp_2" 0
  let b2 := bindValue b1 "_verity_slice_tmp_3" 5
  let b3 := bindValue b2 "_verity_slice_tmp_4" 5
  let b4 := bindValue b3 "_verity_slice_tmp_5" 0
  let b5 := bindValue b4 "_verity_slice_tmp_6" 0
  let b6 := bindValue b5 "_verity_slice_tmp_7" 0
  let b7 := bindValue b6 "_verity_slice_tmp_8" 0
  let b7' := bindValue b7 "_verity_slice_tmp_8" 0
  let b8 := bindValue b7' "_verity_slice_tmp_9" 0
  let b9 := bindValue b8 "escrow" escrow
  let b10 := bindValue b9 "bond" bond
  let b11 := bindValue b10 "bondSlashed" 0
  let wState := w0.modifyPhysicalSlots [taskSlot oracle tid 1]
    (fun cur => Uint256.ofNat (packedWordWrite cur.val 6 { offset := 160, width := 8 }))
  let w1 := wState.writePhysicalSlots [withdrawableSlot oracle client]
    (Uint256.ofNat (withdrawableVal oracle wState client + escrow))
  let w2 := w1.writePhysicalSlots [withdrawableSlot oracle challenger]
    (Uint256.ofNat (withdrawableVal oracle w1 challenger + bond))
  have hw2_eq_cred : w2 = applyCredits oracle wState credits := rfl
  have hw_st_eq : ∀ a, withdrawableVal oracle wState a = withdrawableVal oracle before a := by
    intro a; simp only [wState, withdrawableVal,
      modifySlot_other _ _ _ _ (hcol.withdrawable_ne_task a tid 1 (by decide)).symm]; rfl
  have hovf_all : ∀ a, a < 2 ^ 160 → withdrawableVal oracle wState a + (escrow + bond) < 2 ^ 256 := by
    intro a ha; rw [hw_st_eq a]
    have h := solvency_credit_no_overflow hlive.solvent htid64 hc_ne0 ha
    rw [htae, htab] at h; omega
  have hovf1 : withdrawableVal oracle wState client + escrow < 2 ^ 256 := by
    have := hovf_all client hcli_lt; omega
  have hw1_val : ∀ a, a < 2 ^ 160 →
      withdrawableVal oracle w1 a = withdrawableVal oracle wState a + (if client = a then escrow else 0) :=
    fun a ha => withdrawableVal_creditOne oracle hcol wState hcli_lt ha hovf1
  have hovf2 : withdrawableVal oracle w1 challenger + bond < 2 ^ 256 := by
    rw [hw1_val challenger hchal_lt]; have := hovf_all challenger hchal_lt; split <;> omega
  have hcli_st : taskClient oracle wState tid = client := by
    have hne : taskSlot oracle tid 1 ≠ taskSlot oracle tid 0 := fun h =>
      (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid tid 1 0 (by decide) (by decide) h).2
    simp only [wState, taskClient, modifySlot_other _ _ _ _ hne]; rfl
  have hchal_w1 : taskChallenger oracle w1 tid = challenger := by
    have hne : taskSlot oracle tid 1 ≠ taskSlot oracle tid 10 := fun h =>
      (by decide : (1 : Nat) ≠ 10) (hcol.task_inj tid tid 1 10 (by decide) (by decide) h).2
    simp only [w1, taskChallenger,
      writeSlot_other _ _ _ _ (hcol.withdrawable_ne_task client tid 10 (by decide)),
      wState, modifySlot_other _ _ _ _ hne]; rfl
  have htid11 : lookupValue b11 "taskId" = tid := by
    simp only [b11, b10, b9, b8, b7', b7, b6, b5, b4, b3, b2, b1, b0, lookup_bind_ite, String.reduceEq, ↓reduceIte]; rfl
  have hwon11 : lookupValue b11 "challengerWon" = 1 := by
    simp only [b11, b10, b9, b8, b7', b7, b6, b5, b4, b3, b2, b1, b0, lookup_bind_ite, String.reduceEq, ↓reduceIte, hwon]
  have hesc11 : lookupValue b11 "escrow" = escrow := by
    simp only [b11, b10, lookup_bind_ite, String.reduceEq, ↓reduceIte, b9]
  have hbond11 : lookupValue b11 "bond" = bond := by
    simp only [b11, lookup_bind_ite, String.reduceEq, ↓reduceIte, b10]
  have hbs11 : lookupValue b11 "bondSlashed" = 0 := lookup_bind_same' _ _ _
  obtain ⟨bC1, hbC1_other, hcred1⟩ := fwd_credit_wb (oracle := oracle) (s := s0) (w := wState) (b := b11)
    (addrExpr := .structMember "_tasks" (.param "taskId") "client")
    (vAddrRaw := "_verity_slice_tmp_10") (vAmtSrc := "escrow") (vAmt := "_verity_slice_tmp_12")
    (vMask := "_verity_slice_tmp_11") (vCur := "_verity_slice_tmp_13") (vNew := "_verity_slice_tmp_14")
    (by rw [evalExpr_structMember_tasks_client oracle _ _ tid (by simp [evalExpr_param, htid11]), setWB_world, hcli_st])
    hcli_lt hesc11 hovf1
    (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide)
  have htidC1 : lookupValue bC1 "taskId" = tid :=
    (hbC1_other "taskId" (by decide) (by decide) (by decide) (by decide) (by decide)).trans htid11
  have hwonC1 : lookupValue bC1 "challengerWon" = 1 :=
    (hbC1_other "challengerWon" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hwon11
  have hbondC1 : lookupValue bC1 "bond" = bond :=
    (hbC1_other "bond" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hbond11
  have hbsC1 : lookupValue bC1 "bondSlashed" = 0 :=
    (hbC1_other "bondSlashed" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hbs11
  obtain ⟨bC2, hbC2_other, hcred2⟩ := fwd_credit_wb (oracle := oracle) (s := s0) (w := w1) (b := bC1)
    (addrExpr := .structMember "_tasks" (.param "taskId") "challenger")
    (vAddrRaw := "_verity_slice_tmp_15") (vAmtSrc := "bond") (vAmt := "_verity_slice_tmp_17")
    (vMask := "_verity_slice_tmp_16") (vCur := "_verity_slice_tmp_18") (vNew := "_verity_slice_tmp_19")
    (by rw [evalExpr_structMember_tasks_challenger oracle _ _ tid (by simp [evalExpr_param, htidC1]), setWB_world, hchal_w1])
    hchal_lt hbondC1 hovf2
    (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide) (by decide)
  have htidC2 : lookupValue bC2 "taskId" = tid :=
    (hbC2_other "taskId" (by decide) (by decide) (by decide) (by decide) (by decide)).trans htidC1
  have hwonC2 : lookupValue bC2 "challengerWon" = 1 :=
    (hbC2_other "challengerWon" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hwonC1
  have hbsC2 : lookupValue bC2 "bondSlashed" = 0 :=
    (hbC2_other "bondSlashed" (by decide) (by decide) (by decide) (by decide) (by decide)).trans hbsC1
  let b57 := bindValue bC2 "_verity_slice_tmp_57" 1
  let b58 := bindValue b57 "_verity_slice_tmp_58" 0
  let wEmit : Verity.ContractState := { w2 with
    events := w2.events ++ [{ name := "ChallengeResolved", args := valuesAsEventArgs [tid, 1, 0], indexedArgs := [] }] }
  have hfull :
      executeBody oracle escrowFields before bindings (escrowFn 32).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) =
        .ok ⟨true, [], wEmit⟩ := by
    rw [executeBody_eq_finishFrame]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 bindings) (escrowFn 32).body) = _
    have hsplit : (escrowFn 32).body = (escrowFn 32).body.take 22 ++ (escrowFn 32).body.drop 22 :=
      (List.take_append_drop 22 _).symm
    rw [hsplit, resolveChallenge_prefix_eq]; simp only [List.cons_append, List.nil_append]
    rw [fwd_abi_guard_pass (idx := 0) (bound := 18446744073709551616) (by decide) (by decide) hclean0]
    rw [fwd_abi_guard_pass (idx := 1) (bound := 2) (by decide) (by decide) hclean1]
    have hev0 : evalExpr oracle escrowFields (setWB s0 w0 bindings)
        (.logicalNot (.eq (.bitAnd (.storage "_owner") (.literal addrMask)) (.bitAnd .caller (.literal addrMask)))) = some 0 := by
      rw [evalExpr_logicalNot (evalExpr_eq
        (evalExpr_bitAnd (evalExpr_storage_owner oracle _) (evalExpr_literal_lt _ _ _ (by decide)))
        (evalExpr_bitAnd (evalExpr_caller _ _ _) (evalExpr_literal_lt _ _ _ (by decide))))]
      simp only [setWB_world, show ownerAddr w0 = ownerAddr before from rfl,
        show w0.sender.val = ownerAddr before from howner, bitAnd_addrMask_eq hown_lt]; decide
    rw [step_letVar hev0]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b0) _) = _
    rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b0, lookup_bind_same'])]
    have hev2 : evalExpr oracle escrowFields (setWB s0 w0 b0)
        (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)) = some 0 := by
      rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_structMember_tasks_client oracle _ _ tid
        (by simp only [evalExpr_param, setWB_bindings, b0, lookup_bind_ite, String.reduceEq, ↓reduceIte]; rfl))
        (evalExpr_literal_lt _ _ _ (by decide))) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_world, show taskClient oracle w0 tid = client from rfl, bitAnd_addrMask_eq hcli_lt,
        decide_eq_false hc_ne0, boolWord, Bool.false_eq_true, ↓reduceIte]
    rw [step_letVar hev2]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b1) _) = _
    rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b1, lookup_bind_same'])]
    have hev3 : evalExpr oracle escrowFields (setWB s0 w0 b1) (.structMember "_tasks" (.param "taskId") "state") = some 5 := by
      rw [evalExpr_structMember_tasks_state oracle _ _ tid
        (by simp only [evalExpr_param, setWB_bindings, b1, b0, lookup_bind_ite, String.reduceEq, ↓reduceIte]; rfl)]
      exact congrArg some hst
    rw [step_letVar hev3]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b2) _) = _
    rw [fwd_ite_empty_then_true (by
      rw [evalExpr_lt (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, b2, lookup_bind_same']; decide) one_ne_zero]
    rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b2) (.bitAnd (.localVar "_verity_slice_tmp_3") (.literal 255)) = some 5 by
      rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, b2, lookup_bind_same']; decide)]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b3) _) = _
    rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b3) (.logicalNot (.eq (.localVar "_verity_slice_tmp_4") (.literal 5))) = some 0 by
      rw [evalExpr_logicalNot (evalExpr_eq (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))]
      simp only [setWB_bindings, b3, lookup_bind_same']; decide)]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b4) _) = _
    rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b4, lookup_bind_same'])]
    have hev6 : evalExpr oracle escrowFields (setWB s0 w0 b4)
        (.gt .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "resolutionDeadline") (.literal u64Mask))) = some 0 := by
      rw [evalExpr_gt (evalExpr_blockTimestamp _ _ _)
        (evalExpr_bitAnd (evalExpr_structMember_tasks_resolutionDeadline oracle _ _ tid
          (by simp only [evalExpr_param, setWB_bindings, b4, b3, b2, b1, b0, lookup_bind_ite, String.reduceEq, ↓reduceIte]; rfl))
          (evalExpr_literal_lt _ _ _ (by decide)))]
      have hng : ¬(before.blockTimestamp.val > taskResolutionDeadline oracle before tid) := by
        change before.blockTimestamp.val ≤ taskResolutionDeadline oracle before tid at htime; omega
      simp only [setWB_world, show w0.blockTimestamp = before.blockTimestamp from rfl,
        show taskResolutionDeadline oracle w0 tid = taskResolutionDeadline oracle before tid from rfl,
        bitAnd_u64Mask_eq (taskResolutionDeadline_lt oracle before tid)]
      rw [decide_eq_false hng]; rfl
    rw [step_letVar hev6]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b5) _) = _
    rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b5, lookup_bind_same'])]
    have hev7 : evalExpr oracle escrowFields (setWB s0 w0 b5)
        (.eq (.bitAnd .caller (.literal addrMask)) (.bitAnd (.structMember "_tasks" (.param "taskId") "worker") (.literal addrMask))) = some 0 := by
      rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_caller _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
        (evalExpr_bitAnd (evalExpr_structMember_tasks_worker oracle _ _ tid
          (by simp only [evalExpr_param, setWB_bindings, b5, b4, b3, b2, b1, b0, lookup_bind_ite, String.reduceEq, ↓reduceIte]; rfl))
          (evalExpr_literal_lt _ _ _ (by decide)))]
      simp only [setWB_world, show w0.sender.val = before.sender.val from rfl,
        show taskWorker oracle w0 tid = taskWorker oracle before tid from rfl,
        bitAnd_addrMask_eq (show before.sender.val < 2 ^ 160 by rw [howner]; exact hown_lt),
        bitAnd_addrMask_eq hwkr_lt,
        decide_eq_false (show before.sender.val ≠ taskWorker oracle before tid from hne_wkr),
        boolWord, Bool.false_eq_true, ↓reduceIte]
    rw [step_letVar hev7]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b6) _) = _
    rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b6) (.localVar "_verity_slice_tmp_7") = some 0 by
      simp only [evalExpr_localVar, setWB_bindings, b6, lookup_bind_same'])]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b7) _) = _
    have hev8 : evalExpr oracle escrowFields (setWB s0 w0 b7)
        (.eq (.bitAnd .caller (.literal addrMask)) (.bitAnd (.structMember "_tasks" (.param "taskId") "challenger") (.literal addrMask))) = some 0 := by
      rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_caller _ _ _) (evalExpr_literal_lt _ _ _ (by decide)))
        (evalExpr_bitAnd (evalExpr_structMember_tasks_challenger oracle _ _ tid
          (by simp only [evalExpr_param, setWB_bindings, b7, b6, b5, b4, b3, b2, b1, b0, lookup_bind_ite, String.reduceEq, ↓reduceIte]; rfl))
          (evalExpr_literal_lt _ _ _ (by decide)))]
      simp only [setWB_world, show w0.sender.val = before.sender.val from rfl,
        show taskChallenger oracle w0 tid = challenger from rfl,
        bitAnd_addrMask_eq (show before.sender.val < 2 ^ 160 by rw [howner]; exact hown_lt),
        bitAnd_addrMask_eq hchal_lt,
        decide_eq_false (show before.sender.val ≠ challenger from hne_chal),
        boolWord, Bool.false_eq_true, ↓reduceIte]
    rw [fwd_ite_false_seq (by simp only [evalExpr_localVar, setWB_bindings, b7, lookup_bind_ite, String.reduceEq, ↓reduceIte, b6])
      (by rw [step_assignVar hev8]; rfl)]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b7') _) = _
    rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 w0 b7') (.localVar "_verity_slice_tmp_8") = some 0 by
      simp only [evalExpr_localVar, setWB_bindings, b7', lookup_bind_same'])]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b8) _) = _
    rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b8, lookup_bind_same'])]
    have heve : evalExpr oracle escrowFields (setWB s0 w0 b8)
        (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)) = some escrow := by
      rw [evalExpr_bitAnd (evalExpr_structMember_tasks_escrowWei oracle _ _ tid
        (by simp only [evalExpr_param, setWB_bindings, b8, b7', b7, b6, b5, b4, b3, b2, b1, b0, lookup_bind_ite, String.reduceEq, ↓reduceIte]; rfl))
        (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_world, show taskEscrow oracle w0 tid = escrow from rfl, bitAnd_u128Mask_eq hesc_lt]
    rw [step_letVar heve]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b9) _) = _
    have hevb : evalExpr oracle escrowFields (setWB s0 w0 b9)
        (.bitAnd (.structMember "_tasks" (.param "taskId") "bondWei") (.literal u128Mask)) = some bond := by
      rw [evalExpr_bitAnd (evalExpr_structMember_tasks_bondWei oracle _ _ tid
        (by simp only [evalExpr_param, setWB_bindings, b9, b8, b7', b7, b6, b5, b4, b3, b2, b1, b0, lookup_bind_ite, String.reduceEq, ↓reduceIte]; rfl))
        (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_world, show taskBond oracle w0 tid = bond from rfl, bitAnd_u128Mask_eq hbond_lt]
    rw [step_letVar hevb]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w0 b10) _) = _
    rw [step_setTaskState_wb (k := tid) (v := 6)
      (by simp only [evalExpr_param, setWB_bindings, b10, b9, b8, b7', b7, b6, b5, b4, b3, b2, b1, b0, lookup_bind_ite, String.reduceEq, ↓reduceIte]; rfl)
      (evalExpr_literal_lt _ _ _ (by decide))]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wState b10) _) = _
    rw [step_letVar (evalExpr_literal_lt _ _ _ (n := 0) (by decide))]
    change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 wState b11) ((escrowFn 32).body.drop 22)) = _
    -- Step 22: ite challengerWon (takes then-branch: 2 credits!)
    have hdrop22_head : ∃ elseBr, (escrowFn 32).body.drop 22 =
        .ite (.param "challengerWon")
          [ .letVar "_verity_slice_tmp_10" (.structMember "_tasks" (.param "taskId") "client"),
            .letVar "_verity_slice_tmp_12" (.localVar "escrow"),
            .letVar "_verity_slice_tmp_11" (.bitAnd (.localVar "_verity_slice_tmp_10") (.literal addrMask)),
            .letVar "_verity_slice_tmp_13" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_11") "__solidity_value"),
            .letVar "_verity_slice_tmp_14" (.literal 0),
            .ite (.lt (.add (.localVar "_verity_slice_tmp_13") (.localVar "_verity_slice_tmp_12")) (.localVar "_verity_slice_tmp_13")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_14" (.add (.localVar "_verity_slice_tmp_13") (.localVar "_verity_slice_tmp_12"))],
            .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_11") "__solidity_value" (.localVar "_verity_slice_tmp_14"),
            .letVar "_verity_slice_tmp_15" (.structMember "_tasks" (.param "taskId") "challenger"),
            .letVar "_verity_slice_tmp_17" (.localVar "bond"),
            .letVar "_verity_slice_tmp_16" (.bitAnd (.localVar "_verity_slice_tmp_15") (.literal addrMask)),
            .letVar "_verity_slice_tmp_18" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_16") "__solidity_value"),
            .letVar "_verity_slice_tmp_19" (.literal 0),
            .ite (.lt (.add (.localVar "_verity_slice_tmp_18") (.localVar "_verity_slice_tmp_17")) (.localVar "_verity_slice_tmp_18")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_19" (.add (.localVar "_verity_slice_tmp_18") (.localVar "_verity_slice_tmp_17"))],
            .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_16") "__solidity_value" (.localVar "_verity_slice_tmp_19") ]
          elseBr ::
        [ .letVar "_verity_slice_tmp_57" (.logicalNot (.logicalNot (.param "challengerWon"))),
          .letVar "_verity_slice_tmp_58" (.bitAnd (.localVar "bondSlashed") (.literal u128Mask)),
          .emit "ChallengeResolved" [.param "taskId", .localVar "_verity_slice_tmp_57", .localVar "_verity_slice_tmp_58"],
          .stop ] := ⟨_, rfl⟩
    obtain ⟨elseBr, hdrop22⟩ := hdrop22_head
    rw [hdrop22]
    have hthen : execStmtList oracle escrowFields (setWB s0 wState b11)
        [ .letVar "_verity_slice_tmp_10" (.structMember "_tasks" (.param "taskId") "client"),
          .letVar "_verity_slice_tmp_12" (.localVar "escrow"),
          .letVar "_verity_slice_tmp_11" (.bitAnd (.localVar "_verity_slice_tmp_10") (.literal addrMask)),
          .letVar "_verity_slice_tmp_13" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_11") "__solidity_value"),
          .letVar "_verity_slice_tmp_14" (.literal 0),
          .ite (.lt (.add (.localVar "_verity_slice_tmp_13") (.localVar "_verity_slice_tmp_12")) (.localVar "_verity_slice_tmp_13")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_14" (.add (.localVar "_verity_slice_tmp_13") (.localVar "_verity_slice_tmp_12"))],
          .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_11") "__solidity_value" (.localVar "_verity_slice_tmp_14"),
          .letVar "_verity_slice_tmp_15" (.structMember "_tasks" (.param "taskId") "challenger"),
          .letVar "_verity_slice_tmp_17" (.localVar "bond"),
          .letVar "_verity_slice_tmp_16" (.bitAnd (.localVar "_verity_slice_tmp_15") (.literal addrMask)),
          .letVar "_verity_slice_tmp_18" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_16") "__solidity_value"),
          .letVar "_verity_slice_tmp_19" (.literal 0),
          .ite (.lt (.add (.localVar "_verity_slice_tmp_18") (.localVar "_verity_slice_tmp_17")) (.localVar "_verity_slice_tmp_18")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_19" (.add (.localVar "_verity_slice_tmp_18") (.localVar "_verity_slice_tmp_17"))],
          .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_16") "__solidity_value" (.localVar "_verity_slice_tmp_19") ] =
        .continue (setWB s0 w2 bC2) := by
      rw [hcred1]; change execStmtList oracle escrowFields (setWB s0 w1 bC1) _ = _
      rw [hcred2]; rfl
    rw [fwd_ite_true_seq (by simp only [evalExpr_param, setWB_bindings, hwon11]) one_ne_zero hthen]
    have hev57 : evalExpr oracle escrowFields (setWB s0 w2 bC2) (.logicalNot (.logicalNot (.param "challengerWon"))) = some 1 := by
      rw [evalExpr_logicalNot (evalExpr_logicalNot (evalExpr_param _ _ _ _))]
      simp only [setWB_bindings, hwonC2]; decide
    rw [step_letVar hev57]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w2 b57) _) = _
    have hev58 : evalExpr oracle escrowFields (setWB s0 w2 b57) (.bitAnd (.localVar "bondSlashed") (.literal u128Mask)) = some 0 := by
      rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, b57, lookup_bind_ite, String.reduceEq, ↓reduceIte, hbsC2]; decide
    rw [step_letVar hev58]; change finishFrame w0 (execStmtList oracle escrowFields (setWB s0 w2 b58) _) = _
    have hemit : execStmtList oracle escrowFields (setWB s0 w2 b58)
        [.emit "ChallengeResolved" [.param "taskId", .localVar "_verity_slice_tmp_57", .localVar "_verity_slice_tmp_58"], .stop] =
        execStmtList oracle escrowFields (setWB s0 wEmit b58) [.stop] := by
      simp only [execStmtList, execStmt, evalExprList, evalExpr_param, evalExpr_localVar,
        Bind.bind, Option.bind, Pure.pure, setWB_bindings, b58, b57,
        lookup_bind_ite, String.reduceEq, ↓reduceIte, htidC2]; rfl
    rw [hemit, fwd_stop, finishFrame_stop_observed]; rfl
  have hemit_sto : ∀ sl, wEmit.storage sl = w2.storage sl := fun _ => rfl
  have hsol_post := solvency_preserved_by_settlement oracle hcol
    (w0 := before) (wPre := w0) (wFinal := wEmit) (tid := tid) (newSt := 6)
    (credits := credits) hlive.solvent htid64 hc_ne0 (by decide) (by decide) hsol0
    hcred_lt (by rw [hcred_sum_eq, htae, htab])
    (SolvencyStateEq.of_storage_eq rfl hemit_sto)
  have hnoovf_all : ∀ a, a < 2 ^ 160 → withdrawableVal oracle wState a + creditSum a credits < 2 ^ 256 := by
    intro a ha; have hle := creditSum_le_total a credits; have := hovf_all a ha; omega
  refine ⟨⟨true, [], wEmit⟩, hfull, rfl, ?_, ?_, ?_, ?_, ?_, ?_, ?_, hsol_post.1⟩
  · simp only [taskState, hemit_sto, hw2_eq_cred]
    rw [applyCredits_preserves_other_slot oracle wState credits (taskSlot oracle tid 1)
      (fun p _ => hcol.withdrawable_ne_task p.1 tid 1 (by decide))]
    have hlt6 : ∀ x, packedWordWrite x 6 { offset := 160, width := 8 } < 2 ^ 256 := fun _ => (Uint256.or _ _).isLt
    simp only [wState, modifySlot_same, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
      Nat.mod_eq_of_lt (hlt6 _), readPacked_packedWordWrite_same _ 6 { offset := 160, width := 8 } (by decide)]
    decide
  · intro a ha
    rw [show withdrawableVal oracle wEmit a = withdrawableVal oracle (applyCredits oracle wState credits) a by
      simp [withdrawableVal, hemit_sto, hw2_eq_cred]]
    rw [applyCredits_withdrawable oracle hcol wState credits hcred_lt hnoovf_all a ha, hw_st_eq a]
  · simpa [hcred_sum_eq] using hsol_post.2.1
  · simpa [htae] using hsol_post.2.2.1
  · simpa [htab] using hsol_post.2.2.2
  · simp only [reentrancyLockVal, hemit_sto, hw2_eq_cred]
    rw [applyCredits_preserves_other_slot oracle wState credits rawReentrancyLockSlot
      (fun p _ => (hcol.scalar_ne_withdrawable rawReentrancyLockSlot p.1 (by simp [isScalarSlot])).symm)]
    simp only [wState, modifySlot_other _ _ _ _
      (hcol.scalar_ne_task rawReentrancyLockSlot tid 1 (by simp [isScalarSlot]) (by decide)).symm]; rfl
  · change w2.selfBalance = before.selfBalance
    rw [hw2_eq_cred, applyCredits_selfBalance]; rfl

/-! =========================================================================
    SECTION 4: END-TO-END PULL-WITHDRAWAL LIVENESS (`withdraw` & `withdrawFor`)
               AND INDUCTIVE MULTI-RECIPIENT DRAIN TRACE
    ========================================================================= -/

/-- A `ByteCallEnvironment` whose receiver hook for `target` accepts incoming ETH transfers
    without reverting or mutating `ShillbotEscrow`'s persistent storage, balance, or address
    (e.g., an EOA or non-reverting smart-contract wallet). -/
def AcceptingReceiverHook (byteCalls : ByteCallEnvironment) (target : Nat) : Prop :=
  ∃ adv gas,
    byteCalls.adversary = some adv ∧
    byteCalls.gas = some gas ∧
    ∀ (paidWorld : Verity.ContractState) (val : Nat),
      ∃ obs,
        ByteExternalCall.executeChecked adv
          { kind := .call, caller := paidWorld.thisAddress.val,
            target := target % 2 ^ 160, value := val, gas := gas, calldata := [] }
          paidWorld = .ok obs ∧
        obs.success = true ∧
        (∀ sl, obs.world.storage sl = paidWorld.storage sl) ∧
        obs.world.selfBalance = paidWorld.selfBalance ∧
        obs.world.thisAddress = paidWorld.thisAddress

/-- Constructive non-vacuity witness: Verity's standard `staticAdversary` returning
    `(true, [], [])` satisfies `AcceptingReceiverHook` for EVERY recipient and gas bound. -/
theorem staticAdversary_acceptingReceiverHook (g target : Nat) :
    AcceptingReceiverHook
      { adversary := some (DenoteByteExternalCalls.staticAdversary (fun _ _ => (true, [], [])))
        gas := some g }
      target := by
  refine ⟨DenoteByteExternalCalls.staticAdversary (fun _ _ => (true, [], [])), g, rfl, rfl, ?_⟩
  intro paidWorld val
  exact ⟨⟨true, paidWorld, [], []⟩, rfl, rfl, fun _ => rfl, rfl, rfl⟩

/-- Exact postcondition of a successful pull-withdrawal (`withdraw` or `withdrawFor`) for `recip`. -/
def WithdrawPost (oracle : DenoteOracle) (before after : Verity.ContractState) (recip : Nat) : Prop :=
  let amt := withdrawableVal oracle before recip
  withdrawableVal oracle after recip = 0 ∧
  (∀ a, a < 2 ^ 160 → a ≠ recip → withdrawableVal oracle after a = withdrawableVal oracle before a) ∧
  (∀ id, id < 2 ^ 64 → taskState oracle after id = taskState oracle before id) ∧
  (∀ id, id < 2 ^ 64 → taskClient oracle after id = taskClient oracle before id) ∧
  (∀ id, id < 2 ^ 64 → taskEscrow oracle after id = taskEscrow oracle before id) ∧
  (∀ id, id < 2 ^ 64 → taskBond oracle after id = taskBond oracle before id) ∧
  nextTaskIdVal after = nextTaskIdVal before ∧
  after.thisAddress = before.thisAddress ∧
  reentrancyLockVal after = 1 ∧
  totalWithdrawable oracle after + amt = totalWithdrawable oracle before ∧
  totalActiveEscrow oracle after = totalActiveEscrow oracle before ∧
  totalActiveBond oracle after = totalActiveBond oracle before ∧
  (recip ≠ before.thisAddress.val → after.selfBalance.val + amt = before.selfBalance.val) ∧
  (recip = before.thisAddress.val → after.selfBalance = before.selfBalance) ∧
  SolvencyInvariant oracle after

/-- Shared 30-statement pull-withdrawal body parameterized by recipient expression
    (`.caller` for `withdraw`, `.param "to"` for `withdrawFor`). -/
private def withdrawCoreBody (recipExpr : Expr) : List Stmt :=
  [ .letVar "raw_slot" (.literal rawReentrancyLockSlot),
    .letVar "_verity_slice_tmp_0" (.storageArrayElement "_verity_raw_storage" (.localVar "raw_slot")),
    .letVar "_verity_slice_tmp_1" (.localVar "_verity_slice_tmp_0"),
    .letVar "_verity_slice_tmp_2" (.eq (.localVar "_verity_slice_tmp_1") (.literal 2)),
    .ite (.localVar "_verity_slice_tmp_2") [.requireError (.literal 0) "ReentrancyGuardReentrantCall" []] [],
    .letVar "_verity_slice_tmp_3" (.literal 2),
    .letVar "raw_slot_1" (.literal rawReentrancyLockSlot),
    .setStorageArrayElement "_verity_raw_storage" (.localVar "raw_slot_1") (.localVar "_verity_slice_tmp_3"),
    .letVar "amount" (.structMember "withdrawable" recipExpr "__solidity_value"),
    .letVar "_verity_slice_tmp_5" (.eq (.localVar "amount") (.literal 0)),
    .ite (.localVar "_verity_slice_tmp_5") [.requireError (.literal 0) "NothingToWithdraw" []] [],
    .letVar "_verity_slice_tmp_6" (.literal 0),
    .setStructMember "withdrawable" recipExpr "__solidity_value" (.localVar "_verity_slice_tmp_6"),
    .letVar "_verity_slice_tmp_7" (.bitAnd recipExpr (.literal addrMask)),
    .emit "Withdrawn" [.localVar "_verity_slice_tmp_7", .localVar "amount"],
    .letVar "_verity_slice_tmp_8" (.mload (.literal 64)),
    .letVar "_verity_slice_tmp_9" (.add (.localVar "_verity_slice_tmp_8") (.literal 0)),
    .ite (.le (.localVar "_verity_slice_tmp_9") (.literal u64Mask)) [] [.panicCode (.literal 65)],
    .ite (.ge (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_8")) [] [.panicCode (.literal 65)],
    .mstore (.literal 64) (.localVar "_verity_slice_tmp_9"),
    .letVar "emptyData" (.localVar "_verity_slice_tmp_8"),
    .letVar "_verity_slice_tmp_10" (.literal 0),
    .letVar "ok" (.literal 0),
    .ecm (Compiler.ECM.YulMemoryValueCall.module "_verity_slice_tmp_11")
      [recipExpr, .localVar "amount", .localVar "emptyData", .localVar "_verity_slice_tmp_10", .literal 0, .literal 0],
    .assignVar "ok" (.bitAnd (.localVar "_verity_slice_tmp_11") (.literal 1)),
    .require (.localVar "ok") "withdraw failed",
    .letVar "_verity_slice_tmp_4" (.literal 1),
    .letVar "raw_slot_2" (.literal rawReentrancyLockSlot),
    .setStorageArrayElement "_verity_raw_storage" (.localVar "raw_slot_2") (.localVar "_verity_slice_tmp_4"),
    .stop ]

private theorem withdraw_body_split :
    (escrowFn 46).body = .mstore (.literal 64) (.literal 128) :: withdrawCoreBody .caller := rfl

private theorem withdrawFor_body_split :
    (escrowFn 47).body =
      .mstore (.literal 64) (.literal 128) ::
      .ite (.lt (.calldataload (.literal 4)) (.literal 1461501637330902918203684832716283019655932542976)) [] [.revertEmpty] ::
      withdrawCoreBody (.param "to") := rfl

private theorem fwd_yulMemoryValueCall_empty_ok {oracle : DenoteOracle} {fields : List Field}
    {s : DenoteState} {resVar : String} {args : List Expr} {rest : List Stmt}
    {recip amount gas : Nat} {adv obs}
    (hmod_beq : (Compiler.ECM.YulMemoryValueCall.module resVar ==
      Compiler.ECM.YulMemoryValueCall.module resVar) = true)
    (hadv : s.byteCallAdversary = some adv) (hgas : s.byteCallGas = some gas)
    (hargs : evalExprList oracle fields s args = some [recip, amount, 128, 0, 0, 0])
    (hbal : ¬(s.world.selfBalance.val < amount))
    (hchk : ByteExternalCall.executeChecked adv
      { kind := .call, caller := s.world.thisAddress.val,
        target := recip % 2 ^ 160, value := amount, gas := gas, calldata := [] }
      (if recip % 2 ^ 160 == s.world.thisAddress.val then s.world
       else { s.world with selfBalance := s.world.selfBalance - Uint256.ofNat amount }) = .ok obs)
    (hobs_suc : obs.success = true) :
    execStmtList oracle fields s
      (.ecm (Compiler.ECM.YulMemoryValueCall.module resVar) args :: rest) =
    execStmtList oracle fields
      { s with
        world := { (obs.world.copyPhysicalMemory (Denote.rawPhysicalByte obs.returndata) 0 0 0) with
          rawReturndata := some obs.returndata }
        bindings := bindValue s.bindings resVar 1
        byteCallAccesses := s.byteCallAccesses ++ obs.touched } rest := by
  have hmod_tr : (Compiler.ECM.YulMemoryValueCall.module resVar).byteTransport =
      some (.yulMemoryValueCall resVar) := rfl
  have hrange0 : ((decide (0 < 0) && decide (yulMemoryCallRangeLimit < 0 + 128)) ||
      (decide (0 < 0) && decide (yulMemoryCallRangeLimit < 0 + 0))) = false := by decide
  simp only [execStmtList, execStmt, hmod_tr, executeByteYulMemoryValueCall, hmod_beq,
    hadv, hgas, hargs, hrange0, Bool.false_eq_true, hbal, ↓reduceIte, List.range_zero, List.map_nil,
    Bind.bind, Except.bind, Pure.pure, Except.pure, hchk, hobs_suc, Nat.zero_min]

private theorem withdrawCore_post (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before wZeroed wUnlocked : Verity.ContractState) (recip : Nat)
    (hrec_lt : recip < 2 ^ 160)
    (hinv : SolvencyInvariant oracle before)
    (hwUnlocked_sto_lock : wUnlocked.storage rawReentrancyLockSlot = Uint256.ofNat 1)
    (hwUnlocked_sto_other : ∀ sl, sl ≠ rawReentrancyLockSlot → wUnlocked.storage sl = wZeroed.storage sl)
    (hwZeroed_sto_rec : wZeroed.storage (withdrawableSlot oracle recip) = Uint256.ofNat 0)
    (hwZeroed_sto_other : ∀ sl, sl ≠ rawReentrancyLockSlot → sl ≠ withdrawableSlot oracle recip →
      wZeroed.storage sl = before.storage sl)
    (hthis_eq : wUnlocked.thisAddress = before.thisAddress)
    (hbal_ext : recip ≠ before.thisAddress.val →
      wUnlocked.selfBalance.val + withdrawableVal oracle before recip = before.selfBalance.val)
    (hbal_self : recip = before.thisAddress.val → wUnlocked.selfBalance = before.selfBalance) :
    WithdrawPost oracle before wUnlocked recip := by
  have hne_slot : rawReentrancyLockSlot ≠ withdrawableSlot oracle recip :=
    hcol.scalar_ne_withdrawable rawReentrancyLockSlot recip (by simp [isScalarSlot])
  have hw_rec_zero : withdrawableVal oracle wUnlocked recip = 0 := by
    simp only [withdrawableVal, hwUnlocked_sto_other _ hne_slot.symm, hwZeroed_sto_rec,
      Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.zero_mod]
  have hw_other : ∀ a, a < 2 ^ 160 → a ≠ recip →
      withdrawableVal oracle wUnlocked a = withdrawableVal oracle before a := by
    intro a ha hne
    have hne_l : withdrawableSlot oracle a ≠ rawReentrancyLockSlot :=
      (hcol.scalar_ne_withdrawable rawReentrancyLockSlot a (by simp [isScalarSlot])).symm
    have hne_w : withdrawableSlot oracle a ≠ withdrawableSlot oracle recip := by
      intro hEq; have hm := hcol.withdrawable_inj a recip hEq
      rw [Nat.mod_eq_of_lt ha, Nat.mod_eq_of_lt hrec_lt] at hm; exact hne hm
    simp only [withdrawableVal, hwUnlocked_sto_other _ hne_l, hwZeroed_sto_other _ hne_l hne_w]
  have htask_sto : ∀ id off, off < 12 → wUnlocked.storage (taskSlot oracle id off) = before.storage (taskSlot oracle id off) := by
    intro id off hoff
    have hne_l : taskSlot oracle id off ≠ rawReentrancyLockSlot :=
      (hcol.scalar_ne_task rawReentrancyLockSlot id off (by simp [isScalarSlot]) hoff).symm
    have hne_w : taskSlot oracle id off ≠ withdrawableSlot oracle recip :=
      (hcol.withdrawable_ne_task recip id off hoff).symm
    rw [hwUnlocked_sto_other _ hne_l, hwZeroed_sto_other _ hne_l hne_w]
  have hnxt_eq : nextTaskIdVal wUnlocked = nextTaskIdVal before := by
    have hne_l : (5 : Nat) ≠ rawReentrancyLockSlot := by decide
    have hne_w : (5 : Nat) ≠ withdrawableSlot oracle recip :=
      hcol.scalar_ne_withdrawable 5 recip (by simp [isScalarSlot])
    simp only [nextTaskIdVal, hwUnlocked_sto_other 5 hne_l, hwZeroed_sto_other 5 hne_l hne_w]
  have hlock_one : reentrancyLockVal wUnlocked = 1 := by
    simp only [reentrancyLockVal, hwUnlocked_sto_lock, Uint256.val_ofNat, Uint256.modulus,
      UINT256_MODULUS, Nat.mod_eq_of_lt (show 1 < 2 ^ 256 by omega)]
  have htotW_eq : totalWithdrawable oracle wUnlocked + withdrawableVal oracle before recip =
      totalWithdrawable oracle before := by
    unfold totalWithdrawable
    let idx : Fin (2 ^ 160) := ⟨recip, hrec_lt⟩
    have h1 := Finset.add_sum_erase Finset.univ
      (fun a : Fin (2 ^ 160) => withdrawableVal oracle before a.val) (Finset.mem_univ idx)
    have h2 := Finset.add_sum_erase Finset.univ
      (fun a : Fin (2 ^ 160) => withdrawableVal oracle wUnlocked a.val) (Finset.mem_univ idx)
    have hrest : ∑ x ∈ Finset.univ.erase idx, withdrawableVal oracle wUnlocked x.val =
        ∑ x ∈ Finset.univ.erase idx, withdrawableVal oracle before x.val := by
      refine Finset.sum_congr rfl (fun x hx => ?_)
      have hne : x.val ≠ recip := fun h => (Finset.mem_erase.mp hx).1 (Fin.ext h)
      exact hw_other x.val x.isLt hne
    change withdrawableVal oracle before recip + _ = _ at h1
    change withdrawableVal oracle wUnlocked recip + _ = _ at h2
    rw [hw_rec_zero, hrest] at h2
    omega
  have htotE_eq : totalActiveEscrow oracle wUnlocked = totalActiveEscrow oracle before := by
    unfold totalActiveEscrow; rw [hnxt_eq]
    refine Finset.sum_congr rfl (fun id _ => ?_)
    simp only [taskActiveEscrow, taskState, taskEscrow, htask_sto id 1 (by decide), htask_sto id 2 (by decide)]
  have htotB_eq : totalActiveBond oracle wUnlocked = totalActiveBond oracle before := by
    unfold totalActiveBond; rw [hnxt_eq]
    refine Finset.sum_congr rfl (fun id _ => ?_)
    simp only [taskActiveBond, taskState, taskBond, htask_sto id 1 (by decide), htask_sto id 11 (by decide)]
  have hsol_post : SolvencyInvariant oracle wUnlocked := by
    refine ⟨?_, ?_⟩
    · have h0 := hinv.1; unfold totalLiabilities at h0 ⊢
      rw [htotE_eq, htotB_eq]
      by_cases hself : recip = before.thisAddress.val
      · rw [hbal_self hself]; omega
      · have hbe := hbal_ext hself; omega
    · intro id hid hge; rw [hnxt_eq] at hge
      simp only [taskClient, htask_sto id 0 (by decide)]
      exact hinv.2 id hid hge
  exact ⟨hw_rec_zero, hw_other,
    fun id _ => by simp only [taskState, htask_sto id 1 (by decide)],
    fun id _ => by simp only [taskClient, htask_sto id 0 (by decide)],
    fun id _ => by simp only [taskEscrow, htask_sto id 2 (by decide)],
    fun id _ => by simp only [taskBond, htask_sto id 11 (by decide)],
    hnxt_eq, hthis_eq, hlock_one, htotW_eq, htotE_eq, htotB_eq, hbal_ext, hbal_self, hsol_post⟩

/-- Unified forward-execution liveness kernel for `withdrawCoreBody` (shared by `withdraw` & `withdrawFor`). -/
private theorem withdrawCore_live (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before wInit : Verity.ContractState) (s0 : DenoteState) (b0 : Env)
    (recipExpr : Expr) (recip : Nat)
    (hrec_lt : recip < 2 ^ 160)
    (hrec_eval : ∀ (w : Verity.ContractState) (b : Env),
      lookupValue b "to" = lookupValue b0 "to" →
      w.sender = wInit.sender →
      evalExpr oracle escrowFields (setWB s0 w b) recipExpr = some recip)
    (hwInit_sto : ∀ sl, wInit.storage sl = before.storage sl)
    (hwInit_bal : wInit.selfBalance = before.selfBalance)
    (hwInit_this : wInit.thisAddress = before.thisAddress)
    (hwInit_mem64 : (wInit.memory 64).val = 128)
    (hinv : SolvencyInvariant oracle before)
    (hunlock : reentrancyLockVal before ≠ 2)
    (hpos : 0 < withdrawableVal oracle before recip)
    (hhook : AcceptingReceiverHook { adversary := s0.byteCallAdversary, gas := s0.byteCallGas } recip) :
    ∃ res : FrameResult,
      finishFrame (beginTransaction before)
        (execStmtList oracle escrowFields (setWB s0 wInit b0) (withdrawCoreBody recipExpr)) = .ok res ∧
      res.success = true ∧
      WithdrawPost oracle before res.world recip := by
  obtain ⟨adv, gas, hadv, hgas, hresp⟩ := hhook
  let amount := withdrawableVal oracle before recip
  change 0 < amount at hpos
  have hlock_lt : rawReentrancyLockSlot < 2 ^ 256 := by decide
  have hne_slot : rawReentrancyLockSlot ≠ withdrawableSlot oracle recip :=
    hcol.scalar_ne_withdrawable rawReentrancyLockSlot recip (by simp [isScalarSlot])
  have hamt_le_bal : amount ≤ before.selfBalance.val :=
    solvency_withdrawable_le_selfBalance hinv hrec_lt
  have hlock_init : reentrancyLockVal wInit = reentrancyLockVal before := by
    simp only [reentrancyLockVal, hwInit_sto]
  let b1 := bindValue b0 "raw_slot" rawReentrancyLockSlot
  let b2 := bindValue b1 "_verity_slice_tmp_0" (reentrancyLockVal before)
  let b3 := bindValue b2 "_verity_slice_tmp_1" (reentrancyLockVal before)
  let b4 := bindValue b3 "_verity_slice_tmp_2" 0
  let b5 := bindValue b4 "_verity_slice_tmp_3" 2
  let b6 := bindValue b5 "raw_slot_1" rawReentrancyLockSlot
  let wLocked := wInit.writePhysicalSlots [rawReentrancyLockSlot] (Uint256.ofNat 2)
  let b7 := bindValue b6 "amount" amount
  let b8 := bindValue b7 "_verity_slice_tmp_5" 0
  let b9 := bindValue b8 "_verity_slice_tmp_6" 0
  let wZeroed := wLocked.writePhysicalSlots [withdrawableSlot oracle recip] (Uint256.ofNat 0)
  let b10 := bindValue b9 "_verity_slice_tmp_7" recip
  let wEmit : Verity.ContractState := { wZeroed with
    events := wZeroed.events ++ [{ name := "Withdrawn", args := valuesAsEventArgs [recip, amount], indexedArgs := [] }] }
  let b11 := bindValue b10 "_verity_slice_tmp_8" 128
  let b12 := bindValue b11 "_verity_slice_tmp_9" 128
  let wPre := wEmit.writePhysicalMemoryValue 64 (Uint256.ofNat 128)
  let b13 := bindValue b12 "emptyData" 128
  let b14 := bindValue b13 "_verity_slice_tmp_10" 0
  let b15 := bindValue b14 "ok" 0
  let paid : Verity.ContractState :=
    if recip % 2 ^ 160 == wPre.thisAddress.val then wPre
    else { wPre with selfBalance := wPre.selfBalance - Uint256.ofNat amount }
  have hpaid_this : paid.thisAddress = before.thisAddress := by
    dsimp only [paid]; split <;> exact hwInit_this
  obtain ⟨obs, hchk, hobs_suc, hobs_sto, hobs_bal, hobs_this⟩ := hresp paid amount
  let wPostCall : Verity.ContractState :=
    { (obs.world.copyPhysicalMemory (Denote.rawPhysicalByte obs.returndata) 0 0 0) with
      rawReturndata := some obs.returndata }
  let b16 := bindValue b15 "_verity_slice_tmp_11" 1
  let b17 := bindValue b16 "ok" 1
  let b18 := bindValue b17 "_verity_slice_tmp_4" 1
  let b19 := bindValue b18 "raw_slot_2" rawReentrancyLockSlot
  let wUnlocked := wPostCall.writePhysicalSlots [rawReentrancyLockSlot] (Uint256.ofNat 1)
  have hmem64_emit : (wEmit.memory 64).val = 128 := hwInit_mem64
  have hwPre_bal : wPre.selfBalance = before.selfBalance := hwInit_bal
  have hwPre_this : wPre.thisAddress = before.thisAddress := hwInit_this
  have hnot_lt_bal : ¬(wPre.selfBalance.val < amount) := by rw [hwPre_bal]; omega
  -- Step 1: Forward execution through all 30 statements of `withdrawCoreBody`!
  have hexec :
      finishFrame (beginTransaction before)
        (execStmtList oracle escrowFields (setWB s0 wInit b0) (withdrawCoreBody recipExpr)) =
        .ok ⟨true, [], wUnlocked⟩ := by
    unfold withdrawCoreBody
    rw [step_letVar (evalExpr_literal_lt _ _ _ hlock_lt)]
    change finishFrame _ (execStmtList oracle escrowFields (setWB s0 wInit b1) _) = _
    have hev0 : evalExpr oracle escrowFields (setWB s0 wInit b1)
        (.storageArrayElement "_verity_raw_storage" (.localVar "raw_slot")) = some (reentrancyLockVal before) := by
      rw [evalExpr_rawLockSlot oracle (setWB s0 wInit b1) (.localVar "raw_slot")
        (by simp only [evalExpr_localVar, setWB_bindings, b1, lookup_bind_same']), setWB_world, hlock_init]
    rw [step_letVar hev0]; change finishFrame _ (execStmtList oracle escrowFields (setWB s0 wInit b2) _) = _
    rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 wInit b2) (.localVar "_verity_slice_tmp_0") = some (reentrancyLockVal before) by
      simp only [evalExpr_localVar, setWB_bindings, b2, lookup_bind_same'])]
    change finishFrame _ (execStmtList oracle escrowFields (setWB s0 wInit b3) _) = _
    have hev2 : evalExpr oracle escrowFields (setWB s0 wInit b3) (.eq (.localVar "_verity_slice_tmp_1") (.literal 2)) = some 0 := by
      rw [evalExpr_eq (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, b3, lookup_bind_same', decide_eq_false hunlock, boolWord, Bool.false_eq_true, ↓reduceIte]
    rw [step_letVar hev2]; change finishFrame _ (execStmtList oracle escrowFields (setWB s0 wInit b4) _) = _
    rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b4, lookup_bind_same'])]
    rw [step_letVar (evalExpr_literal_lt _ _ _ (n := 2) (by decide))]
    change finishFrame _ (execStmtList oracle escrowFields (setWB s0 wInit b5) _) = _
    rw [step_letVar (evalExpr_literal_lt _ _ _ hlock_lt)]
    change finishFrame _ (execStmtList oracle escrowFields (setWB s0 wInit b6) _) = _
    have hsetLock : ∀ rest,
        execStmtList oracle escrowFields (setWB s0 wInit b6)
          (.setStorageArrayElement "_verity_raw_storage" (.localVar "raw_slot_1") (.localVar "_verity_slice_tmp_3") :: rest) =
        execStmtList oracle escrowFields (setWB s0 wLocked b6) rest := by
      intro rest
      simp only [execStmtList, execStmt, evalExpr, setWB_bindings, b6, b5,
        lookup_bind_ite, String.reduceEq, ↓reduceIte,
        findFieldWithResolvedSlot_rawStorage, writeMappingTargets, fieldIsTransient,
        List.map_cons, List.map_nil, wordNormalize_lt _ hlock_lt, Bool.false_eq_true, ↓reduceIte]; rfl
    rw [hsetLock]
    have hrec6 : evalExpr oracle escrowFields (setWB s0 wLocked b6) recipExpr = some recip :=
      hrec_eval wLocked b6 (by simp only [b6, b5, b4, b3, b2, b1, lookup_bind_ite, String.reduceEq, ↓reduceIte]) rfl
    have hevamt : evalExpr oracle escrowFields (setWB s0 wLocked b6)
        (.structMember "withdrawable" recipExpr "__solidity_value") = some amount := by
      rw [evalExpr_structMember_withdrawable oracle (setWB s0 wLocked b6) recipExpr recip hrec6]
      simp only [setWB_world, withdrawableVal, wLocked, writeSlot_other _ _ _ _ hne_slot, hwInit_sto]; rfl
    rw [step_letVar hevamt]; change finishFrame _ (execStmtList oracle escrowFields (setWB s0 wLocked b7) _) = _
    have hev5 : evalExpr oracle escrowFields (setWB s0 wLocked b7) (.eq (.localVar "amount") (.literal 0)) = some 0 := by
      rw [evalExpr_eq (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, b7, lookup_bind_same',
        decide_eq_false (show amount ≠ 0 by omega), boolWord, Bool.false_eq_true, ↓reduceIte]
    rw [step_letVar hev5]; change finishFrame _ (execStmtList oracle escrowFields (setWB s0 wLocked b8) _) = _
    rw [fwd_ite_empty_else_false (by simp only [evalExpr_localVar, setWB_bindings, b8, lookup_bind_same'])]
    rw [step_letVar (evalExpr_literal_lt _ _ _ (n := 0) (by decide))]
    change finishFrame _ (execStmtList oracle escrowFields (setWB s0 wLocked b9) _) = _
    have hrec9 : evalExpr oracle escrowFields (setWB s0 wLocked b9) recipExpr = some recip :=
      hrec_eval wLocked b9 (by simp only [b9, b8, b7, b6, b5, b4, b3, b2, b1, lookup_bind_ite, String.reduceEq, ↓reduceIte]) rfl
    rw [step_setWithdrawable_wb (v := 0) hrec9 (by simp only [evalExpr_localVar, setWB_bindings, b9, lookup_bind_same'])]
    change finishFrame _ (execStmtList oracle escrowFields (setWB s0 wZeroed b9) _) = _
    have hrec9z : evalExpr oracle escrowFields (setWB s0 wZeroed b9) recipExpr = some recip :=
      hrec_eval wZeroed b9 (by simp only [b9, b8, b7, b6, b5, b4, b3, b2, b1, lookup_bind_ite, String.reduceEq, ↓reduceIte]) rfl
    have hev7 : evalExpr oracle escrowFields (setWB s0 wZeroed b9) (.bitAnd recipExpr (.literal addrMask)) = some recip := by
      rw [evalExpr_bitAnd hrec9z (evalExpr_literal_lt _ _ _ (by decide)), bitAnd_addrMask_eq hrec_lt]
    rw [step_letVar hev7]; change finishFrame _ (execStmtList oracle escrowFields (setWB s0 wZeroed b10) _) = _
    have hemit : ∀ rest,
        execStmtList oracle escrowFields (setWB s0 wZeroed b10)
          (.emit "Withdrawn" [.localVar "_verity_slice_tmp_7", .localVar "amount"] :: rest) =
        execStmtList oracle escrowFields (setWB s0 wEmit b10) rest := by
      intro rest
      simp only [execStmtList, execStmt, evalExprList, evalExpr_localVar, Bind.bind, Option.bind,
        Pure.pure, setWB_bindings, b10, b9, b8, b7, lookup_bind_ite, String.reduceEq, ↓reduceIte]; rfl
    rw [hemit]
    have hev8 : evalExpr oracle escrowFields (setWB s0 wEmit b10) (.mload (.literal 64)) = some 128 := by
      rw [evalExpr_mload (evalExpr_literal_lt _ _ _ (by decide))]; exact congrArg some hmem64_emit
    rw [step_letVar hev8]; change finishFrame _ (execStmtList oracle escrowFields (setWB s0 wEmit b11) _) = _
    have hev9 : evalExpr oracle escrowFields (setWB s0 wEmit b11) (.add (.localVar "_verity_slice_tmp_8") (.literal 0)) = some 128 := by
      rw [evalExpr_add (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, b11, lookup_bind_same',
        uint256_add_val_of_lt (a := 128) (b := 0) (by omega)]
    rw [step_letVar hev9]; change finishFrame _ (execStmtList oracle escrowFields (setWB s0 wEmit b12) _) = _
    rw [fwd_ite_empty_then_true (by
      rw [evalExpr_le (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      simp only [setWB_bindings, b12, lookup_bind_same',
        decide_eq_true (show 128 ≤ u64Mask by unfold u64Mask; omega), boolWord, ↓reduceIte]) one_ne_zero]
    rw [fwd_ite_empty_then_true (by
      rw [evalExpr_ge (evalExpr_localVar _ _ _ _) (evalExpr_localVar _ _ _ _)]
      simp only [setWB_bindings, b12, b11, lookup_bind_ite, String.reduceEq, ↓reduceIte,
        decide_eq_true (show 128 ≥ 128 by omega), boolWord, ↓reduceIte]) one_ne_zero]
    have hmstore : ∀ rest,
        execStmtList oracle escrowFields (setWB s0 wEmit b12) (.mstore (.literal 64) (.localVar "_verity_slice_tmp_9") :: rest) =
        execStmtList oracle escrowFields (setWB s0 wPre b12) rest := by
      intro rest
      simp only [execStmtList, execStmt, evalExpr, wordNormalize_lt 64 (by decide),
        setWB_bindings, b12, lookup_bind_same']; rfl
    rw [hmstore]
    rw [step_letVar (show evalExpr oracle escrowFields (setWB s0 wPre b12) (.localVar "_verity_slice_tmp_8") = some 128 by
      simp only [evalExpr_localVar, setWB_bindings, b12, b11, lookup_bind_ite, String.reduceEq, ↓reduceIte])]
    change finishFrame _ (execStmtList oracle escrowFields (setWB s0 wPre b13) _) = _
    rw [step_letVar (evalExpr_literal_lt _ _ _ (n := 0) (by decide))]
    change finishFrame _ (execStmtList oracle escrowFields (setWB s0 wPre b14) _) = _
    rw [step_letVar (evalExpr_literal_lt _ _ _ (n := 0) (by decide))]
    change finishFrame _ (execStmtList oracle escrowFields (setWB s0 wPre b15) _) = _
    -- External `YulMemoryValueCall`
    have hrec15 : evalExpr oracle escrowFields (setWB s0 wPre b15) recipExpr = some recip :=
      hrec_eval wPre b15 (by simp only [b15, b14, b13, b12, b11, b10, b9, b8, b7, b6, b5, b4, b3, b2, b1,
        lookup_bind_ite, String.reduceEq, ↓reduceIte]) rfl
    have hecm_args : evalExprList oracle escrowFields (setWB s0 wPre b15)
        [recipExpr, .localVar "amount", .localVar "emptyData", .localVar "_verity_slice_tmp_10",
         .literal 0, .literal 0] = some [recip, amount, 128, 0, 0, 0] := by
      simp only [evalExprList, hrec15, evalExpr, Bind.bind, Option.bind, Pure.pure,
        setWB_bindings, b15, b14, b13, b12, b11, b10, b9, b8, b7,
        lookup_bind_ite, String.reduceEq, ↓reduceIte, wordNormalize_lt 0 (by decide)]
    have hcaller_eq : wPre.thisAddress.val = paid.thisAddress.val := by
      rw [hwPre_this, hpaid_this]
    have hchk' : ByteExternalCall.executeChecked adv
        { kind := .call, caller := wPre.thisAddress.val,
          target := recip % 2 ^ 160, value := amount, gas := gas, calldata := [] }
        paid = .ok obs := by
      rw [hcaller_eq]; exact hchk
    let sPost : DenoteState :=
      { (setWB s0 wPre b15) with
        world := wPostCall
        bindings := b16
        byteCallAccesses := s0.byteCallAccesses ++ obs.touched }
    rw [fwd_yulMemoryValueCall_empty_ok (s := setWB s0 wPre b15)
      (resVar := "_verity_slice_tmp_11") rfl hadv hgas hecm_args hnot_lt_bal hchk' hobs_suc]
    change finishFrame _ (execStmtList oracle escrowFields sPost _) = _
    have hok1 : evalExpr oracle escrowFields sPost (.bitAnd (.localVar "_verity_slice_tmp_11") (.literal 1)) = some 1 := by
      rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ (by decide))]
      have h11 : (Uint256.and (Uint256.ofNat 1) (Uint256.ofNat 1)).val = 1 :=
        bitAnd_mask_eq (w := 1) (by decide) (by decide)
      simp only [sPost, b16, lookup_bind_same', h11]
    rw [step_assignVar hok1]
    change finishFrame _ (execStmtList oracle escrowFields (setWB sPost wPostCall b17) _) = _
    have hreq : ∀ rest,
        execStmtList oracle escrowFields (setWB sPost wPostCall b17)
          (.require (.localVar "ok") "withdraw failed" :: rest) =
        execStmtList oracle escrowFields (setWB sPost wPostCall b17) rest := by
      intro rest
      simp only [execStmtList, execStmt, evalExpr_localVar, setWB_bindings, b17, lookup_bind_same',
        bne_iff_ne, ne_eq, one_ne_zero, not_false_eq_true, ↓reduceIte]
    rw [hreq]
    rw [step_letVar (evalExpr_literal_lt _ _ _ (n := 1) (by decide))]
    change finishFrame _ (execStmtList oracle escrowFields (setWB sPost wPostCall b18) _) = _
    rw [step_letVar (evalExpr_literal_lt _ _ _ hlock_lt)]
    change finishFrame _ (execStmtList oracle escrowFields (setWB sPost wPostCall b19) _) = _
    have hsetUnlock : ∀ rest,
        execStmtList oracle escrowFields (setWB sPost wPostCall b19)
          (.setStorageArrayElement "_verity_raw_storage" (.localVar "raw_slot_2") (.localVar "_verity_slice_tmp_4") :: rest) =
        execStmtList oracle escrowFields (setWB sPost wUnlocked b19) rest := by
      intro rest
      simp only [execStmtList, execStmt, evalExpr, setWB_bindings, b19, b18,
        lookup_bind_ite, String.reduceEq, ↓reduceIte,
        findFieldWithResolvedSlot_rawStorage, writeMappingTargets, fieldIsTransient,
        List.map_cons, List.map_nil, wordNormalize_lt _ hlock_lt, Bool.false_eq_true, ↓reduceIte]; rfl
    rw [hsetUnlock, fwd_stop, finishFrame_stop_observed]; rfl
  -- Step 2: Derive ALL `WithdrawPost` postconditions cleanly via `withdrawCore_post`!
  have hwPost_sto : ∀ sl, wPostCall.storage sl = wZeroed.storage sl := by
    intro sl
    change (obs.world.copyPhysicalMemory (Denote.rawPhysicalByte obs.returndata) 0 0 0).storage sl = wZeroed.storage sl
    have hcp : (obs.world.copyPhysicalMemory (Denote.rawPhysicalByte obs.returndata) 0 0 0).storage sl = obs.world.storage sl := rfl
    rw [hcp, hobs_sto sl]
    have hpaid_sto : paid.storage sl = wPre.storage sl := by dsimp only [paid]; split <;> rfl
    rw [hpaid_sto]; rfl
  have hthis_eq : wUnlocked.thisAddress = before.thisAddress := by
    change (obs.world.copyPhysicalMemory (Denote.rawPhysicalByte obs.returndata) 0 0 0).thisAddress = before.thisAddress
    have hcp : (obs.world.copyPhysicalMemory (Denote.rawPhysicalByte obs.returndata) 0 0 0).thisAddress = obs.world.thisAddress := rfl
    rw [hcp, hobs_this, hpaid_this]
  have hbal_eq_paid : wUnlocked.selfBalance = paid.selfBalance := by
    change (obs.world.copyPhysicalMemory (Denote.rawPhysicalByte obs.returndata) 0 0 0).selfBalance = paid.selfBalance
    have hcp : (obs.world.copyPhysicalMemory (Denote.rawPhysicalByte obs.returndata) 0 0 0).selfBalance = obs.world.selfBalance := rfl
    rw [hcp, hobs_bal]
  have hbal_ext : recip ≠ before.thisAddress.val → wUnlocked.selfBalance.val + amount = before.selfBalance.val := by
    intro hne_this
    rw [hbal_eq_paid]
    have hbmod : (recip % 2 ^ 160 == wPre.thisAddress.val) = false := by
      rw [Nat.mod_eq_of_lt hrec_lt, hwPre_this]
      exact beq_false_of_ne hne_this
    simp only [paid, hbmod, Bool.false_eq_true, ↓reduceIte, hwPre_bal]
    have hsub : (before.selfBalance - Uint256.ofNat amount).val = before.selfBalance.val - amount := by
      have hamt_lt256 : amount < 2 ^ 256 := Nat.lt_of_le_of_lt hamt_le_bal before.selfBalance.isLt
      have hdiff_lt : before.selfBalance.val - amount < 2 ^ 256 := Nat.lt_of_le_of_lt (Nat.sub_le _ _) before.selfBalance.isLt
      change (Uint256.sub before.selfBalance (Uint256.ofNat amount)).val = before.selfBalance.val - amount
      simp only [Uint256.sub, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
        Nat.mod_eq_of_lt hamt_lt256, hamt_le_bal, ↓reduceIte, Nat.mod_eq_of_lt hdiff_lt]
    rw [hsub]; omega
  have hbal_self : recip = before.thisAddress.val → wUnlocked.selfBalance = before.selfBalance := by
    intro heq_this
    rw [hbal_eq_paid]
    have hbmod : (recip % 2 ^ 160 == wPre.thisAddress.val) = true := by
      rw [Nat.mod_eq_of_lt hrec_lt, hwPre_this, heq_this, beq_self_eq_true]
    simp only [paid, hbmod, ↓reduceIte, hwPre_bal]
  exact ⟨⟨true, [], wUnlocked⟩, hexec, rfl,
    withdrawCore_post oracle hcol before wZeroed wUnlocked recip hrec_lt hinv
      (writeSlot_same wPostCall rawReentrancyLockSlot (Uint256.ofNat 1))
      (fun sl hsl => by rw [writeSlot_other wPostCall rawReentrancyLockSlot sl _ hsl.symm, hwPost_sto sl])
      (writeSlot_same wLocked (withdrawableSlot oracle recip) (Uint256.ofNat 0))
      (fun sl hsl1 hsl2 => by
        rw [show wZeroed.storage sl = wLocked.storage sl from writeSlot_other _ _ _ _ hsl2.symm,
            show wLocked.storage sl = wInit.storage sl from writeSlot_other _ _ _ _ hsl1.symm, hwInit_sto])
      hthis_eq hbal_ext hbal_self⟩

/-- Pull-Withdrawal Liveness (`withdraw()`, `escrowFn 46`):
    for EVERY address `a = before.sender.val` with `withdrawable[a] > 0`, unlocked reentrancy guard,
    `SolvencyInvariant`, and an accepting receiver hook, `withdraw()` is GUARANTEED to succeed
    (even while paused!), transfers exact `withdrawable[a]` wei out of `selfBalance` (when
    `a ≠ thisAddress`), zeroes `withdrawable[a]`, decrements `totalWithdrawable` & `totalLiabilities`
    by exact `withdrawable[a]`, restores `reentrancyLockVal = 1`, and preserves `SolvencyInvariant`! -/
theorem withdraw_live (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hinv : SolvencyInvariant oracle before)
    (hunlock : reentrancyLockVal before ≠ 2)
    (hpos : 0 < withdrawableVal oracle before before.sender.val)
    (hhook : AcceptingReceiverHook byteCalls before.sender.val) :
    ∃ res : FrameResult,
      executeBody oracle escrowFields before bindings (escrowFn 46).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok res ∧
      res.success = true ∧
      WithdrawPost oracle before res.world before.sender.val := by
  let w0 := beginTransaction before
  let s0 := initDenoteState w0 bindings byteCalls immutables
  let wInit := w0.writePhysicalMemoryValue 64 (Uint256.ofNat 128)
  have hmem64 : (wInit.memory 64).val = 128 := by
    simp only [wInit, Compiler.CompilationModel.PhysicalMemory.writePhysicalMemoryValue_at,
      Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt (show 128 < 2 ^ 256 by omega)]
  obtain ⟨res, hexec, hsuc, hpost⟩ := withdrawCore_live oracle hcol before wInit s0 bindings
    .caller before.sender.val before.sender.isLt
    (fun w b _ hs => by simp only [evalExpr_caller, setWB_world, hs]; rfl)
    (fun _ => rfl) rfl rfl hmem64 hinv hunlock hpos hhook
  refine ⟨res, ?_, hsuc, hpost⟩
  rw [executeBody_eq_finishFrame, withdraw_body_split]
  change finishFrame w0 (execStmtList oracle escrowFields s0 (.mstore (.literal 64) (.literal 128) :: withdrawCoreBody .caller)) = _
  rw [fwd_mstore (evalExpr_literal_lt _ _ _ (by decide)) (evalExpr_literal_lt _ _ _ (by decide))]
  exact hexec

/-- Permissionless Pull-Withdrawal Liveness (`withdrawFor(to)`, `escrowFn 47`):
    ANY caller can push any recipient `recip < 2 ^ 160`'s owed balance `withdrawable[recip] > 0`
    out of `ShillbotEscrow` (even while paused!), guaranteed to succeed, zero `withdrawable[recip]`,
    extract exact `withdrawable[recip]` wei, restore `reentrancyLockVal = 1`, and preserve `SolvencyInvariant`. -/
theorem withdrawFor_live (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hinv : SolvencyInvariant oracle before)
    (hunlock : reentrancyLockVal before ≠ 2)
    (hrec_lt : lookupValue bindings "to" < 2 ^ 160)
    (hclean : wordNormalize (before.calldata.getD 0 0) < 2 ^ 160)
    (hpos : 0 < withdrawableVal oracle before (lookupValue bindings "to"))
    (hhook : AcceptingReceiverHook byteCalls (lookupValue bindings "to")) :
    ∃ res : FrameResult,
      executeBody oracle escrowFields before bindings (escrowFn 47).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok res ∧
      res.success = true ∧
      WithdrawPost oracle before res.world (lookupValue bindings "to") := by
  let recip := lookupValue bindings "to"
  let w0 := beginTransaction before
  let s0 := initDenoteState w0 bindings byteCalls immutables
  let wInit := w0.writePhysicalMemoryValue 64 (Uint256.ofNat 128)
  have hmem64 : (wInit.memory 64).val = 128 := by
    simp only [wInit, Compiler.CompilationModel.PhysicalMemory.writePhysicalMemoryValue_at,
      Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt (show 128 < 2 ^ 256 by omega)]
  obtain ⟨res, hexec, hsuc, hpost⟩ := withdrawCore_live oracle hcol before wInit s0 bindings
    (.param "to") recip hrec_lt
    (fun w b hto _ => by simp only [evalExpr_param, setWB_bindings, hto]; rfl)
    (fun _ => rfl) rfl rfl hmem64 hinv hunlock hpos hhook
  refine ⟨res, ?_, hsuc, hpost⟩
  rw [executeBody_eq_finishFrame, withdrawFor_body_split]
  change finishFrame w0 (execStmtList oracle escrowFields s0
    (.mstore (.literal 64) (.literal 128) ::
     .ite (.lt (.calldataload (.literal 4)) (.literal 1461501637330902918203684832716283019655932542976)) [] [.revertEmpty] ::
     withdrawCoreBody (.param "to"))) = _
  rw [fwd_mstore (evalExpr_literal_lt _ _ _ (by decide)) (evalExpr_literal_lt _ _ _ (by decide))]
  have hcd_wInit : wInit.calldata = before.calldata := rfl
  rw [fwd_abi_guard_pass (idx := 0) (bound := 1461501637330902918203684832716283019655932542976)
    (by decide) (by omega) (by change wordNormalize (wInit.calldata.getD 0 0) < _; rw [hcd_wInit]; omega)]
  exact hexec

/-! ### Explicit Multi-Transaction Execution Trace & Inductive Multi-Recipient Drain -/

/-- Set ONLY the next-transaction call envelope (`sender`, `calldata`, `calldataSize`,
    `msgValue := 0`, `blockTimestamp`) on `w` without modifying any persistent state
    (`storage`, `selfBalance`, `thisAddress`, etc.). -/
def withTxEnvelope (w : Verity.ContractState) (caller : Address) (ts : Uint256)
    (cd : List Nat) : Verity.ContractState :=
  { w with
    sender := caller
    msgValue := Uint256.ofNat 0
    blockTimestamp := ts
    calldata := cd
    calldataSize := Uint256.ofNat (4 + 32 * cd.length) }

/-- A single verified, ABI-decoded, non-reverting transaction step on `shillbotEscrowModel.functions`
    with monotonic block timestamp (`wBefore.blockTimestamp.val ≤ ts.val`). -/
def EscrowLiveStep (oracle : DenoteOracle) (byteCalls : ByteCallEnvironment)
    (immutables : String → Uint256) (wBefore wAfter : Verity.ContractState) : Prop :=
  ∃ (fnIdx : Nat) (hfn : fnIdx < shillbotEscrowModel.functions.length)
    (caller : Address) (ts : Uint256) (calldata : List Nat) (bindings : Env),
    wBefore.blockTimestamp.val ≤ ts.val ∧
    DecodedCall (escrowFn fnIdx hfn) (withTxEnvelope wBefore caller ts calldata) bindings ∧
    ∃ res : FrameResult,
      executeBody oracle escrowFields (withTxEnvelope wBefore caller ts calldata) bindings
        (escrowFn fnIdx hfn).body shillbotEscrowModel.errors
        (byteCalls := byteCalls) (immutables := immutables) = .ok res ∧
      res.success = true ∧
      res.world = wAfter

/-- Multi-transaction verified liveness trace (`0` or more consecutive `EscrowLiveStep`s),
    carrying exact step count `k`. -/
inductive EscrowLiveTrace (oracle : DenoteOracle) (byteCalls : ByteCallEnvironment)
    (immutables : String → Uint256) :
    Nat → Verity.ContractState → Verity.ContractState → Prop where
  | nil (w : Verity.ContractState) :
      EscrowLiveTrace oracle byteCalls immutables 0 w w
  | cons {k : Nat} {w0 w1 w2 : Verity.ContractState} :
      EscrowLiveStep oracle byteCalls immutables w0 w1 →
      EscrowLiveTrace oracle byteCalls immutables k w1 w2 →
      EscrowLiveTrace oracle byteCalls immutables (k + 1) w0 w2

/-- Single-step permissionless `withdrawFor(r)` packaged directly as an `EscrowLiveStep`
    with `w` (not `wCall`) in all postconditions. -/
private theorem withdrawFor_step_live (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (byteCalls : ByteCallEnvironment) (immutables : String → Uint256)
    (caller : Address) (w : Verity.ContractState) (r : Nat)
    (hinv : SolvencyInvariant oracle w)
    (hunlock : reentrancyLockVal w ≠ 2)
    (hr_lt : r < 2 ^ 160)
    (hr_ext : r ≠ w.thisAddress.val)
    (hpos : 0 < withdrawableVal oracle w r)
    (hr_hook : AcceptingReceiverHook byteCalls r) :
    ∃ w1 : Verity.ContractState,
      EscrowLiveStep oracle byteCalls immutables w w1 ∧
      withdrawableVal oracle w1 r = 0 ∧
      (∀ a, a < 2 ^ 160 → a ≠ r → withdrawableVal oracle w1 a = withdrawableVal oracle w a) ∧
      (∀ id, id < 2 ^ 64 → taskState oracle w1 id = taskState oracle w id) ∧
      (∀ id, id < 2 ^ 64 → taskClient oracle w1 id = taskClient oracle w id) ∧
      (∀ id, id < 2 ^ 64 → taskEscrow oracle w1 id = taskEscrow oracle w id) ∧
      (∀ id, id < 2 ^ 64 → taskBond oracle w1 id = taskBond oracle w id) ∧
      nextTaskIdVal w1 = nextTaskIdVal w ∧
      w1.thisAddress = w.thisAddress ∧
      reentrancyLockVal w1 = 1 ∧
      w1.selfBalance.val + withdrawableVal oracle w r = w.selfBalance.val ∧
      totalWithdrawable oracle w1 + withdrawableVal oracle w r = totalWithdrawable oracle w ∧
      SolvencyInvariant oracle w1 := by
  let wCall := withTxEnvelope w caller w.blockTimestamp [r]
  have hclean : wordNormalize (wCall.calldata.getD 0 0) < 2 ^ 160 := by
    simp only [wCall, withTxEnvelope, List.getD_eq_getElem?_getD, List.getElem?_cons_zero,
      Option.getD_some, wordNormalize, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
    have hr256 : r < 2 ^ 256 := Nat.lt_trans hr_lt (Nat.pow_lt_pow_right (by decide) (by decide))
    rw [Nat.mod_eq_of_lt hr256]; exact hr_lt
  have hsol_eq : SolvencyStateEq oracle w wCall :=
    SolvencyStateEq.of_storage_eq rfl (fun _ => rfl)
  have hsol_call : SolvencyInvariant oracle wCall := hsol_eq.preserves_solvency hinv
  have hlook : lookupValue [("to", r)] "to" = r := rfl
  obtain ⟨res, hexec, hsuc, hpost⟩ := withdrawFor_live oracle hcol wCall [("to", r)]
    hsol_call hunlock hr_lt hclean hpos hr_hook (byteCalls := byteCalls) (immutables := immutables)
  rcases hpost with ⟨hw1_r0, hw1_other, hst1, hcli1, hesc1, hbond1, hnxt1, hthis1, hlock1,
    htotW1, _, _, hbal1_ext, _, hinv1⟩
  rw [hlook] at hw1_r0 hw1_other htotW1 hbal1_ext
  have hfn47 : 47 < shillbotEscrowModel.functions.length := by
    rw [shillbotEscrow_function_count]; omega
  have hstep1 : EscrowLiveStep oracle byteCalls immutables w res.world :=
    ⟨47, hfn47, caller, w.blockTimestamp, [r], [("to", r)],
     Nat.le_refl _, decodedCall_withdrawFor wCall hr_lt rfl, ⟨res, hexec, hsuc, rfl⟩⟩
  have htotW1' : totalWithdrawable oracle res.world + withdrawableVal oracle w r = totalWithdrawable oracle w := by
    rw [← hsol_eq.totalWithdrawable_eq]; exact htotW1
  exact ⟨res.world, hstep1, hw1_r0, hw1_other, hst1, hcli1, hesc1, hbond1, hnxt1, hthis1,
    hlock1, hbal1_ext hr_ext, htotW1', hinv1⟩

/-- Inductive permissionless drain over a duplicate-free list `recipients` using ONLY `withdrawFor`
    (`escrowFn 47`), guaranteed to succeed for ANY caller at constant timestamp, zeroing every
    recipient's `withdrawable` balance and extracting exact `(recipients.map (withdrawableVal oracle w)).sum`
    wei from `selfBalance`. -/
theorem drainNodup_live (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (byteCalls : ByteCallEnvironment) (immutables : String → Uint256)
    (caller : Address) (recipients : List Nat) :
    recipients.Nodup →
    ∀ (w : Verity.ContractState),
      SolvencyInvariant oracle w →
      reentrancyLockVal w ≠ 2 →
      (∀ a ∈ recipients, a < 2 ^ 160 ∧ a ≠ w.thisAddress.val ∧ AcceptingReceiverHook byteCalls a) →
      ∃ (k : Nat) (wFinal : Verity.ContractState),
        k ≤ recipients.length ∧
        EscrowLiveTrace oracle byteCalls immutables k w wFinal ∧
        (∀ a ∈ recipients, withdrawableVal oracle wFinal a = 0) ∧
        (∀ a, a < 2 ^ 160 → a ∉ recipients → withdrawableVal oracle wFinal a = withdrawableVal oracle w a) ∧
        (∀ id, id < 2 ^ 64 → taskState oracle wFinal id = taskState oracle w id) ∧
        (∀ id, id < 2 ^ 64 → taskClient oracle wFinal id = taskClient oracle w id) ∧
        (∀ id, id < 2 ^ 64 → taskEscrow oracle wFinal id = taskEscrow oracle w id) ∧
        (∀ id, id < 2 ^ 64 → taskBond oracle wFinal id = taskBond oracle w id) ∧
        nextTaskIdVal wFinal = nextTaskIdVal w ∧
        wFinal.thisAddress = w.thisAddress ∧
        wFinal.selfBalance.val + (recipients.map (withdrawableVal oracle w)).sum = w.selfBalance.val ∧
        totalWithdrawable oracle wFinal + (recipients.map (withdrawableVal oracle w)).sum =
          totalWithdrawable oracle w ∧
        reentrancyLockVal wFinal ≠ 2 ∧
        (reentrancyLockVal w = 1 → reentrancyLockVal wFinal = 1) ∧
        (0 < (recipients.map (withdrawableVal oracle w)).sum → reentrancyLockVal wFinal = 1) ∧
        SolvencyInvariant oracle wFinal := by
  induction recipients with
  | nil =>
    intro _ w hinv hunlock _
    refine ⟨0, w, Nat.le_refl 0, EscrowLiveTrace.nil w,
      (fun _ h => nomatch h), fun _ _ _ => rfl, fun _ _ => rfl, fun _ _ => rfl,
      fun _ _ => rfl, fun _ _ => rfl, rfl, rfl,
      Nat.add_zero _, Nat.add_zero _, hunlock, id,
      fun h => False.elim (Nat.not_lt_zero 0 h), hinv⟩
  | cons r rest ih =>
    intro hnodup w hinv hunlock hreqs
    have hr_not_in : r ∉ rest := (List.nodup_cons.mp hnodup).1
    have hnodup_rest : rest.Nodup := (List.nodup_cons.mp hnodup).2
    have ⟨hr_lt, hr_ext, hr_hook⟩ := hreqs r (List.mem_cons_self)
    have hrest_reqs : ∀ a ∈ rest, a < 2 ^ 160 ∧ a ≠ w.thisAddress.val ∧ AcceptingReceiverHook byteCalls a :=
      fun a ha => hreqs a (List.mem_cons_of_mem r ha)
    have hmap_cons : ((r :: rest).map (withdrawableVal oracle w)).sum =
        withdrawableVal oracle w r + (rest.map (withdrawableVal oracle w)).sum := rfl
    by_cases hpos : 0 < withdrawableVal oracle w r
    · obtain ⟨w1, hstep1, hw1_r0, hw1_other, hst1, hcli1, hesc1, hbond1, hnxt1, hthis1, hlock1,
        hbal1, htotW1', hinv1⟩ :=
        withdrawFor_step_live oracle hcol byteCalls immutables caller w r hinv hunlock hr_lt hr_ext hpos hr_hook
      have hrest_reqs1 : ∀ a ∈ rest, a < 2 ^ 160 ∧ a ≠ w1.thisAddress.val ∧ AcceptingReceiverHook byteCalls a := by
        intro a ha; obtain ⟨h1, h2, h3⟩ := hrest_reqs a ha
        exact ⟨h1, by rw [hthis1]; exact h2, h3⟩
      obtain ⟨k, wFinal, hk_le, htrace, hf_rest0, hf_other, hst2, hcli2, hesc2, hbond2,
        hnxt2, hthis2, hbal2, htotW2, hlock2_ne, hlock2_pres, _, hinv2⟩ :=
        ih hnodup_rest w1 hinv1 (by rw [hlock1]; decide) hrest_reqs1
      have hsum_rest_eq : (rest.map (withdrawableVal oracle w1)).sum =
          (rest.map (withdrawableVal oracle w)).sum := by
        congr 1; apply List.map_congr_left; intro a ha
        have hne : a ≠ r := fun heq => hr_not_in (heq ▸ ha)
        exact hw1_other a (hrest_reqs a ha).1 hne
      refine ⟨k + 1, wFinal, Nat.add_le_add_right hk_le 1, EscrowLiveTrace.cons hstep1 htrace,
        ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, hlock2_ne, fun _ => hlock2_pres hlock1,
        fun _ => hlock2_pres hlock1, hinv2⟩
      · intro a ha
        rcases List.mem_cons.mp ha with rfl | hrest
        · rw [hf_other a hr_lt hr_not_in]; exact hw1_r0
        · exact hf_rest0 a hrest
      · intro a ha hnotin
        have hne : a ≠ r := fun h => hnotin (h ▸ List.mem_cons_self)
        have hnotr : a ∉ rest := fun h => hnotin (List.mem_cons_of_mem r h)
        rw [hf_other a ha hnotr]; exact hw1_other a ha hne
      · intro id hid; rw [hst2 id hid, hst1 id hid]
      · intro id hid; rw [hcli2 id hid, hcli1 id hid]
      · intro id hid; rw [hesc2 id hid, hesc1 id hid]
      · intro id hid; rw [hbond2 id hid, hbond1 id hid]
      · rw [hnxt2, hnxt1]
      · rw [hthis2, hthis1]
      · rw [hmap_cons]; rw [hsum_rest_eq] at hbal2
        rw [Nat.add_comm (withdrawableVal oracle w r), ← Nat.add_assoc, hbal2, hbal1]
      · rw [hmap_cons]; rw [hsum_rest_eq] at htotW2
        rw [Nat.add_comm (withdrawableVal oracle w r), ← Nat.add_assoc, htotW2, htotW1']
    · -- `withdrawable[r] == 0`: skip `r` (0 steps needed!)
      have hr0 : withdrawableVal oracle w r = 0 := Nat.eq_zero_of_not_pos hpos
      have hmap0 : ((r :: rest).map (withdrawableVal oracle w)).sum =
          (rest.map (withdrawableVal oracle w)).sum := by
        rw [hmap_cons, hr0, Nat.zero_add]
      obtain ⟨k, wFinal, hk_le, htrace, hf_rest0, hf_other, hst2, hcli2, hesc2, hbond2,
        hnxt2, hthis2, hbal2, htotW2, hlock2_ne, hlock2_pres, hlock2_one, hinv2⟩ :=
        ih hnodup_rest w hinv hunlock hrest_reqs
      refine ⟨k, wFinal, Nat.le_trans hk_le (Nat.le_succ _), htrace,
        ?_, ?_, hst2, hcli2, hesc2, hbond2, hnxt2, hthis2, ?_, ?_, hlock2_ne, hlock2_pres, ?_, hinv2⟩
      · intro a ha
        rcases List.mem_cons.mp ha with rfl | hrest
        · rw [hf_other a hr_lt hr_not_in, hr0]
        · exact hf_rest0 a hrest
      · intro a ha hnotin
        exact hf_other a ha (fun h => hnotin (List.mem_cons_of_mem r h))
      · rw [hmap0]; exact hbal2
      · rw [hmap0]; exact htotW2
      · intro hsum_pos; rw [hmap0] at hsum_pos; exact hlock2_one hsum_pos

/-- Permissionless drain over ANY (possibly aliased / duplicate-containing!) list `recipients`:
    deduplicates once and extracts exact `(recipients.dedup.map (withdrawableVal oracle w)).sum`
    wei from `selfBalance` in at most `recipients.dedup.length` `withdrawFor` transactions! -/
theorem drainRecipients_live (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (byteCalls : ByteCallEnvironment) (immutables : String → Uint256)
    (caller : Address) (recipients : List Nat) (w : Verity.ContractState)
    (hinv : SolvencyInvariant oracle w)
    (hunlock : reentrancyLockVal w ≠ 2)
    (hreqs : ∀ a ∈ recipients, a < 2 ^ 160 ∧ a ≠ w.thisAddress.val ∧ AcceptingReceiverHook byteCalls a) :
    ∃ (k : Nat) (wFinal : Verity.ContractState),
      k ≤ recipients.dedup.length ∧
      EscrowLiveTrace oracle byteCalls immutables k w wFinal ∧
      (∀ a ∈ recipients, withdrawableVal oracle wFinal a = 0) ∧
      (∀ a, a < 2 ^ 160 → a ∉ recipients → withdrawableVal oracle wFinal a = withdrawableVal oracle w a) ∧
      (∀ id, id < 2 ^ 64 → taskState oracle wFinal id = taskState oracle w id) ∧
      (∀ id, id < 2 ^ 64 → taskClient oracle wFinal id = taskClient oracle w id) ∧
      (∀ id, id < 2 ^ 64 → taskEscrow oracle wFinal id = taskEscrow oracle w id) ∧
      (∀ id, id < 2 ^ 64 → taskBond oracle wFinal id = taskBond oracle w id) ∧
      nextTaskIdVal wFinal = nextTaskIdVal w ∧
      wFinal.thisAddress = w.thisAddress ∧
      wFinal.selfBalance.val + (recipients.dedup.map (withdrawableVal oracle w)).sum = w.selfBalance.val ∧
      totalWithdrawable oracle wFinal + (recipients.dedup.map (withdrawableVal oracle w)).sum =
        totalWithdrawable oracle w ∧
      reentrancyLockVal wFinal ≠ 2 ∧
      (0 < (recipients.dedup.map (withdrawableVal oracle w)).sum → reentrancyLockVal wFinal = 1) ∧
      SolvencyInvariant oracle wFinal := by
  obtain ⟨k, wFinal, hk_le, htr, hz, ho, hst, hcli, hesc, hbond, hnxt, hthis, hbal, htotW,
    hlock_ne, _, hlock_one, hinvF⟩ :=
    drainNodup_live oracle hcol byteCalls immutables caller recipients.dedup
      (List.nodup_dedup recipients) w hinv hunlock (fun a ha => hreqs a (List.mem_dedup.mp ha))
  exact ⟨k, wFinal, hk_le, htr,
    fun a ha => hz a (List.mem_dedup.mpr ha),
    fun a ha hnot => ho a ha (fun h => hnot (List.mem_dedup.mp h)),
    hst, hcli, hesc, hbond, hnxt, hthis, hbal, htotW, hlock_ne, hlock_one, hinvF⟩

/-! =========================================================================
    SECTION 5: MASTER COMPOSED MULTI-TRANSACTION ANTI-FUND-LOCK THEOREMS
               (ALL 6 ACTIVE STATUSES, ARBITRARY ALIASING, PERMISSIONLESS)
    ========================================================================= -/

/-! ### Aliasing-Safe List Credit-Sum Accounting -/

private theorem list_sum_map_add (L : List Nat) (f g : Nat → Nat) :
    (L.map (fun a => f a + g a)).sum = (L.map f).sum + (L.map g).sum := by
  induction L with
  | nil => rfl
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons, ih]
    omega

private theorem list_sum_map_ite_not_mem (L : List Nat) (addr amt : Nat) (hnot : addr ∉ L) :
    (L.map (fun a => if addr = a then amt else 0)).sum = 0 := by
  induction L with
  | nil => rfl
  | cons x xs ih =>
    have hne : addr ≠ x := fun h => hnot (h ▸ List.mem_cons_self)
    have hnot' : addr ∉ xs := fun h => hnot (List.mem_cons_of_mem x h)
    simp only [List.map_cons, List.sum_cons, hne, ↓reduceIte, Nat.zero_add, ih hnot']

private theorem list_sum_map_ite_mem (L : List Nat) (addr amt : Nat)
    (hnodup : L.Nodup) (hmem : addr ∈ L) :
    (L.map (fun a => if addr = a then amt else 0)).sum = amt := by
  induction L with
  | nil => exact nomatch hmem
  | cons x xs ih =>
    have hnot_xs : x ∉ xs := (List.nodup_cons.mp hnodup).1
    have hnodup_xs : xs.Nodup := (List.nodup_cons.mp hnodup).2
    rcases List.mem_cons.mp hmem with rfl | hxs
    · simp only [List.map_cons, List.sum_cons, ↓reduceIte,
        list_sum_map_ite_not_mem xs addr amt hnot_xs, Nat.add_zero]
    · have hne : addr ≠ x := fun h => hnot_xs (h ▸ hxs)
      simp only [List.map_cons, List.sum_cons, hne, ↓reduceIte, Nat.zero_add, ih hnodup_xs hxs]

/-- Universal aliasing-safe conservation lemma: for ANY duplicate-free recipient set `L`
    covering every credited address in `credits`, summing `creditSum a credits` over `a ∈ L`
    equals the EXACT sum of all credit amounts `(credits.map Prod.snd).sum` — regardless of
    whether 2, 3, or all 4 roles (`worker`, `treasury`, `client`, `challenger`) alias! -/
theorem sum_creditSum_nodup (L : List Nat) (credits : List (Nat × Nat))
    (hnodup : L.Nodup) (hsub : ∀ p ∈ credits, p.1 ∈ L) :
    (L.map (fun a => creditSum a credits)).sum = (credits.map Prod.snd).sum := by
  induction credits with
  | nil =>
    simp only [List.map_nil, List.sum_nil]
    clear hnodup hsub
    induction L with
    | nil => rfl
    | cons x xs ihL =>
      rw [List.map_cons, List.sum_cons, creditSum_nil, Nat.zero_add, ihL]
  | cons p rest ih =>
    rcases p with ⟨addr, amt⟩
    have haddr_mem : addr ∈ L := hsub (addr, amt) List.mem_cons_self
    have hrest_sub : ∀ q ∈ rest, q.1 ∈ L := fun q hq => hsub q (List.mem_cons_of_mem _ hq)
    have hcongr : (L.map (fun a => creditSum a ((addr, amt) :: rest))).sum =
        (L.map (fun a => (if addr = a then amt else 0) + creditSum a rest)).sum := by
      congr 1; apply List.map_congr_left; intro a _; exact creditSum_cons a addr amt rest
    rw [hcongr, list_sum_map_add, list_sum_map_ite_mem L addr amt hnodup haddr_mem, ih hrest_sub]
    simp only [List.map_cons, List.sum_cons]

/-! ### Explicit Recipient Sets & Concrete Permissionless Timeout Witness for ALL 6 Active Statuses -/

/-- Exact settlement recipient list for any active task `tid` (may contain duplicates when roles alias):
    - `Open (0)`, `Claimed (1)`, `Submitted (2)`, `Approved (7)`: `[client]`
    - `Verified (3)`: `[worker, treasury, client]`
    - `Disputed (5)`: `[worker, treasury, client, challenger]` -/
def activeTaskRecipients (oracle : DenoteOracle) (w : Verity.ContractState) (tid : Nat) : List Nat :=
  let st := taskState oracle w tid
  if st = 3 then
    [taskWorker oracle w tid, treasuryAddr w, taskClient oracle w tid]
  else if st = 5 then
    [taskWorker oracle w tid, treasuryAddr w, taskClient oracle w tid, taskChallenger oracle w tid]
  else
    [taskClient oracle w tid]

theorem activeTaskRecipients_lt (oracle : DenoteOracle) (w : Verity.ContractState) (tid : Nat) :
    ∀ a ∈ activeTaskRecipients oracle w tid, a < 2 ^ 160 := by
  intro a ha
  unfold activeTaskRecipients at ha; dsimp only at ha
  split_ifs at ha
  · rcases List.mem_cons.mp ha with rfl | h1
    · exact taskWorker_lt oracle w tid
    · rcases List.mem_cons.mp h1 with rfl | h2
      · exact treasuryAddr_lt w
      · rcases List.mem_cons.mp h2 with rfl | h3
        · exact taskClient_lt oracle w tid
        · exact nomatch h3
  · rcases List.mem_cons.mp ha with rfl | h1
    · exact taskWorker_lt oracle w tid
    · rcases List.mem_cons.mp h1 with rfl | h2
      · exact treasuryAddr_lt w
      · rcases List.mem_cons.mp h2 with rfl | h3
        · exact taskClient_lt oracle w tid
        · rcases List.mem_cons.mp h3 with rfl | h4
          · exact taskChallenger_lt oracle w tid
          · exact nomatch h4
  · rcases List.mem_cons.mp ha with rfl | h1
    · exact taskClient_lt oracle w tid
    · exact nomatch h1

theorem activeTaskRecipients_length_le_four (oracle : DenoteOracle) (w : Verity.ContractState)
    (tid : Nat) :
    (activeTaskRecipients oracle w tid).length ≤ 4 := by
  unfold activeTaskRecipients; dsimp only
  split_ifs <;> simp

theorem activeTaskRecipients_dedup_length_le_four (oracle : DenoteOracle) (w : Verity.ContractState)
    (tid : Nat) :
    (activeTaskRecipients oracle w tid).dedup.length ≤ 4 :=
  Nat.le_trans (List.Sublist.length_le (List.dedup_sublist _))
    (activeTaskRecipients_length_le_four oracle w tid)

/-- Exact required deadline threshold (in seconds) past which permissionless settlement is enabled. -/
def activeTaskDeadlineBound (oracle : DenoteOracle) (w : Verity.ContractState) (tid : Nat) : Nat :=
  let st := taskState oracle w tid
  if st = 0 ∨ st = 1 then taskDeadline oracle w tid
  else if st = 2 ∨ st = 7 then
    taskSubmittedAt oracle w tid + taskVerificationTimeoutSecs oracle w tid
  else if st = 3 then taskChallengeDeadline oracle w tid
  else taskResolutionDeadline oracle w tid

theorem activeTaskDeadlineBound_lt (oracle : DenoteOracle) (w : Verity.ContractState) (tid : Nat) :
    activeTaskDeadlineBound oracle w tid + 1 < 2 ^ 256 := by
  have h1 := taskDeadline_lt oracle w tid
  have h2 := taskSubmittedAt_lt oracle w tid
  have h3 := taskVerificationTimeoutSecs_lt oracle w tid
  have h4 := taskChallengeDeadline_lt oracle w tid
  have h5 := taskResolutionDeadline_lt oracle w tid
  unfold activeTaskDeadlineBound; dsimp only
  split_ifs <;> omega

/-- Concrete monotonic permissionless settlement timestamp `max(w.blockTimestamp, deadlineBound + 1)`.
    Always `< 2^256` with ZERO extra timestamp-bound assumption on `w`! -/
def activeTaskTimeoutTimestamp (oracle : DenoteOracle) (w : Verity.ContractState) (tid : Nat) :
    Uint256 :=
  Uint256.ofNat (max w.blockTimestamp.val (activeTaskDeadlineBound oracle w tid + 1))

theorem activeTaskTimeoutTimestamp_val (oracle : DenoteOracle) (w : Verity.ContractState)
    (tid : Nat) :
    (activeTaskTimeoutTimestamp oracle w tid).val =
      max w.blockTimestamp.val (activeTaskDeadlineBound oracle w tid + 1) := by
  have hlt : max w.blockTimestamp.val (activeTaskDeadlineBound oracle w tid + 1) < 2 ^ 256 :=
    max_lt w.blockTimestamp.isLt (activeTaskDeadlineBound_lt oracle w tid)
  simp only [activeTaskTimeoutTimestamp, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
    Nat.mod_eq_of_lt hlt]

theorem activeTaskTimeoutTimestamp_ge (oracle : DenoteOracle) (w : Verity.ContractState)
    (tid : Nat) :
    w.blockTimestamp.val ≤ (activeTaskTimeoutTimestamp oracle w tid).val := by
  rw [activeTaskTimeoutTimestamp_val]; exact Nat.le_max_left _ _

theorem activeTaskTimeoutTimestamp_gt_bound (oracle : DenoteOracle) (w : Verity.ContractState)
    (tid : Nat) :
    activeTaskDeadlineBound oracle w tid < (activeTaskTimeoutTimestamp oracle w tid).val := by
  rw [activeTaskTimeoutTimestamp_val]
  exact Nat.lt_of_lt_of_le (Nat.lt_succ_self _) (Nat.le_max_right _ _)

/-- Clean-calldata proof for a single `uint64` taskId word. -/
private theorem withTxEnvelope_clean_u64 (w : Verity.ContractState) (caller : Address)
    (ts : Uint256) {tid : Nat} (htid : tid < 2 ^ 64) :
    wordNormalize ((withTxEnvelope w caller ts [tid]).calldata.getD 0 0) < 2 ^ 64 := by
  have h256 : tid < 2 ^ 256 := Nat.lt_trans htid (Nat.pow_lt_pow_right (by decide) (by decide))
  simp only [withTxEnvelope, List.getD_eq_getElem?_getD, List.getElem?_cons_zero,
    Option.getD_some, wordNormalize, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
    Nat.mod_eq_of_lt h256]
  exact htid

/-- `withTxEnvelope` preserves `EscrowLivenessState` unconditionally (all storage & `selfBalance` unchanged). -/
private theorem withTxEnvelope_preserves_livenessState {oracle : DenoteOracle}
    {w : Verity.ContractState} {tid : Nat} (caller : Address) (ts : Uint256) (cd : List Nat)
    (hlive : EscrowLivenessState oracle w tid) :
    EscrowLivenessState oracle (withTxEnvelope w caller ts cd) tid :=
  ⟨(SolvencyStateEq.of_storage_eq rfl (fun _ => rfl)).preserves_solvency hlive.solvent,
   hlive.unlocked,
   ⟨hlive.task_wf.tid_lt, hlive.task_wf.client_ne0, hlive.task_wf.active_state,
    hlive.task_wf.pre_verify_zero, hlive.task_wf.post_verify_le⟩⟩

/-! ### Universal 1-Step Permissionless Settlement Across ALL 6 Active Statuses -/

/-- **Universal Eventual Settlement Liveness (ALL 6 Active Statuses `{0, 1, 2, 3, 5, 7}`):**
    For EVERY well-formed active task `tid` in ANY solvent, unlocked `ShillbotEscrow` state
    (regardless of `_paused`, regardless of owner/worker/attester liveness, and under ARBITRARY
    recipient aliasing), ANY caller `caller : Address` can settle `tid` in **1 single
    permissionless transaction** (`expireTask`, `finalizeTask`, or `defaultResolve`) at
    `ts = activeTaskTimeoutTimestamp oracle w tid`, transitioning `tid` to a terminal state
    (`Finalized (4)`, `Resolved (6)`, or `DefaultResolved (8)`), crediting 100% of
    `taskActiveEscrow + taskActiveBond` into `withdrawable` for `activeTaskRecipients`, and
    preserving `SolvencyInvariant` and `reentrancyLockVal`! -/
theorem shillbotEscrow_universal_eventual_settlement
    (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (byteCalls : ByteCallEnvironment) (immutables : String → Uint256)
    (w : Verity.ContractState) (tid : Nat) (caller : Address)
    (hlive : EscrowLivenessState oracle w tid) :
    let recipients := activeTaskRecipients oracle w tid
    ∃ wSettled : Verity.ContractState,
      EscrowLiveStep oracle byteCalls immutables w wSettled ∧
      isTerminalTaskState (taskState oracle wSettled tid) = true ∧
      (∀ a, a < 2 ^ 160 → a ∉ recipients →
        withdrawableVal oracle wSettled a = withdrawableVal oracle w a) ∧
      (recipients.dedup.map (withdrawableVal oracle wSettled)).sum =
        (recipients.dedup.map (withdrawableVal oracle w)).sum +
          taskActiveEscrow oracle w tid + taskActiveBond oracle w tid ∧
      (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle wSettled id = taskState oracle w id) ∧
      (∀ id, id < 2 ^ 64 → taskClient oracle wSettled id = taskClient oracle w id) ∧
      (∀ id, id < 2 ^ 64 → taskEscrow oracle wSettled id = taskEscrow oracle w id) ∧
      (∀ id, id < 2 ^ 64 → taskBond oracle wSettled id = taskBond oracle w id) ∧
      nextTaskIdVal wSettled = nextTaskIdVal w ∧
      wSettled.selfBalance = w.selfBalance ∧
      wSettled.thisAddress = w.thisAddress ∧
      reentrancyLockVal wSettled = reentrancyLockVal w ∧
      totalWithdrawable oracle wSettled =
        totalWithdrawable oracle w + taskActiveEscrow oracle w tid + taskActiveBond oracle w tid ∧
      totalActiveEscrow oracle wSettled + taskActiveEscrow oracle w tid =
        totalActiveEscrow oracle w ∧
      totalActiveBond oracle wSettled + taskActiveBond oracle w tid =
        totalActiveBond oracle w ∧
      SolvencyInvariant oracle wSettled := by
  intro recipients
  let ts := activeTaskTimeoutTimestamp oracle w tid
  let wCall := withTxEnvelope w caller ts [tid]
  have hts_ge : w.blockTimestamp.val ≤ ts.val := activeTaskTimeoutTimestamp_ge oracle w tid
  have hts_gt : activeTaskDeadlineBound oracle w tid < ts.val :=
    activeTaskTimeoutTimestamp_gt_bound oracle w tid
  have htid64 : tid < 2 ^ 64 := hlive.task_wf.tid_lt
  have hclean : wordNormalize (wCall.calldata.getD 0 0) < 2 ^ 64 :=
    withTxEnvelope_clean_u64 w caller ts htid64
  have hsol_eq : SolvencyStateEq oracle w wCall :=
    SolvencyStateEq.of_storage_eq rfl (fun _ => rfl)
  have hlive_call : EscrowLivenessState oracle wCall tid :=
    withTxEnvelope_preserves_livenessState caller ts [tid] hlive
  have hlook : lookupValue [("taskId", tid)] "taskId" = tid := rfl
  have hact_cases := (isActiveEscrowState_iff (taskState oracle w tid)).mp hlive.task_wf.active_state
  have htae_val : taskActiveEscrow oracle w tid = taskEscrow oracle w tid := by
    simp only [taskActiveEscrow, hlive.task_wf.active_state, ↓reduceIte]
  -- Helper for all 4 refund states {0, 1, 2, 7} via `expireTask` (`escrowFn 35`)
  have hrefund_finish :
      (taskState oracle w tid = 0 ∨ taskState oracle w tid = 1 ∨
       taskState oracle w tid = 2 ∨ taskState oracle w tid = 7) →
      (∃ res : FrameResult,
        executeBody oracle escrowFields wCall [("taskId", tid)] (escrowFn 35).body
          shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok res ∧
        res.success = true ∧
        RefundSettlementPost oracle wCall res.world tid) →
      ∃ wSettled : Verity.ContractState,
        EscrowLiveStep oracle byteCalls immutables w wSettled ∧
        isTerminalTaskState (taskState oracle wSettled tid) = true ∧
        (∀ a, a < 2 ^ 160 → a ∉ recipients →
          withdrawableVal oracle wSettled a = withdrawableVal oracle w a) ∧
        (recipients.dedup.map (withdrawableVal oracle wSettled)).sum =
          (recipients.dedup.map (withdrawableVal oracle w)).sum +
            taskActiveEscrow oracle w tid + taskActiveBond oracle w tid ∧
        (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle wSettled id = taskState oracle w id) ∧
        (∀ id, id < 2 ^ 64 → taskClient oracle wSettled id = taskClient oracle w id) ∧
        (∀ id, id < 2 ^ 64 → taskEscrow oracle wSettled id = taskEscrow oracle w id) ∧
        (∀ id, id < 2 ^ 64 → taskBond oracle wSettled id = taskBond oracle w id) ∧
        nextTaskIdVal wSettled = nextTaskIdVal w ∧
        wSettled.selfBalance = w.selfBalance ∧
        wSettled.thisAddress = w.thisAddress ∧
        reentrancyLockVal wSettled = reentrancyLockVal w ∧
        totalWithdrawable oracle wSettled =
          totalWithdrawable oracle w + taskActiveEscrow oracle w tid + taskActiveBond oracle w tid ∧
        totalActiveEscrow oracle wSettled + taskActiveEscrow oracle w tid =
          totalActiveEscrow oracle w ∧
        totalActiveBond oracle wSettled + taskActiveBond oracle w tid =
          totalActiveBond oracle w ∧
        SolvencyInvariant oracle wSettled := by
    intro hst4 hres
    obtain ⟨res, hexec, hsuc, hpost⟩ := hres
    rcases hpost with ⟨hst6, hw_cli, hw_oth, hst_oth, hcli_eq, hesc_eq, hbond_eq, hnxt_eq,
      hbal_eq, hthis_eq, hlock_eq, htotW_eq, htotE_eq, htotB_eq, hinv_post⟩
    have hne3 : taskState oracle w tid ≠ 3 := by rcases hst4 with h | h | h | h <;> omega
    have hne5 : taskState oracle w tid ≠ 5 := by rcases hst4 with h | h | h | h <;> omega
    have hrec_eq : recipients = [taskClient oracle w tid] := by
      simp only [recipients, activeTaskRecipients, hne3, hne5, ↓reduceIte]
    have htab0 : taskActiveBond oracle w tid = 0 := by
      simp only [taskActiveBond, beq_false_of_ne hne5, Bool.false_eq_true, ↓reduceIte]
    have hfn35 : 35 < shillbotEscrowModel.functions.length := by
      rw [shillbotEscrow_function_count]; omega
    have hstep : EscrowLiveStep oracle byteCalls immutables w res.world :=
      ⟨35, hfn35, caller, ts, [tid], [("taskId", tid)], hts_ge,
       decodedCall_expireTask wCall htid64 rfl, ⟨res, hexec, hsuc, rfl⟩⟩
    have htotW' : totalWithdrawable oracle res.world =
        totalWithdrawable oracle w + taskActiveEscrow oracle w tid + taskActiveBond oracle w tid := by
      change totalWithdrawable oracle res.world = totalWithdrawable oracle wCall + taskEscrow oracle w tid at htotW_eq
      rw [htotW_eq, hsol_eq.totalWithdrawable_eq, htae_val, htab0, Nat.add_zero]
    have htotE' : totalActiveEscrow oracle res.world + taskActiveEscrow oracle w tid =
        totalActiveEscrow oracle w := by
      rw [htae_val, ← hsol_eq.totalActiveEscrow_eq]; exact htotE_eq
    have htotB' : totalActiveBond oracle res.world + taskActiveBond oracle w tid =
        totalActiveBond oracle w := by
      rw [htab0, Nat.add_zero, htotB_eq, hsol_eq.totalActiveBond_eq]
    refine ⟨res.world, hstep, by rw [hst6]; rfl, ?_, ?_, hst_oth, hcli_eq, hesc_eq, hbond_eq,
      hnxt_eq, hbal_eq, hthis_eq, hlock_eq, htotW', htotE', htotB', hinv_post⟩
    · intro a ha hnotin
      rw [hrec_eq] at hnotin
      have hne : a ≠ taskClient oracle w tid := fun h => hnotin (h ▸ List.mem_cons_self)
      exact hw_oth a ha hne
    · rw [hrec_eq]
      have hded : ([taskClient oracle w tid] : List Nat).dedup = [taskClient oracle w tid] := rfl
      rw [hded]
      simp only [List.map_cons, List.map_nil, List.sum_cons, List.sum_nil, Nat.add_zero]
      rw [htae_val, htab0, Nat.add_zero]
      exact hw_cli
  rcases hact_cases with hst0 | hst1 | hst2 | hst3 | hst5 | hst7
  · -- Status 0 (`Open`) → `expireTask` (`escrowFn 35`)
    have hdl : taskDeadline oracle wCall tid < wCall.blockTimestamp.val := by
      change taskDeadline oracle w tid < ts.val
      have hb : activeTaskDeadlineBound oracle w tid = taskDeadline oracle w tid := by
        simp only [activeTaskDeadlineBound, hst0, true_or, ↓reduceIte]
      rw [← hb]; exact hts_gt
    exact hrefund_finish (Or.inl hst0)
      (expireTask_live_open oracle hcol wCall [("taskId", tid)] hlive_call hclean hst0 hdl
        (byteCalls := byteCalls) (immutables := immutables))
  · -- Status 1 (`Claimed`) → `expireTask` (`escrowFn 35`)
    have hdl : taskDeadline oracle wCall tid < wCall.blockTimestamp.val := by
      change taskDeadline oracle w tid < ts.val
      have hb : activeTaskDeadlineBound oracle w tid = taskDeadline oracle w tid := by
        simp only [activeTaskDeadlineBound, hst1, or_true, ↓reduceIte]
      rw [← hb]; exact hts_gt
    exact hrefund_finish (Or.inr (Or.inl hst1))
      (expireTask_live_claimed oracle hcol wCall [("taskId", tid)] hlive_call hclean hst1 hdl
        (byteCalls := byteCalls) (immutables := immutables))
  · -- Status 2 (`Submitted`) → `expireTask` (`escrowFn 35`)
    have hdl : taskSubmittedAt oracle wCall tid + taskVerificationTimeoutSecs oracle wCall tid <
        wCall.blockTimestamp.val := by
      change taskSubmittedAt oracle w tid + taskVerificationTimeoutSecs oracle w tid < ts.val
      have hb : activeTaskDeadlineBound oracle w tid =
          taskSubmittedAt oracle w tid + taskVerificationTimeoutSecs oracle w tid := by
        simp only [activeTaskDeadlineBound, hst2, show ¬(2 = 0 ∨ 2 = 1) by decide,
          true_or, ↓reduceIte]
      rw [← hb]; exact hts_gt
    exact hrefund_finish (Or.inr (Or.inr (Or.inl hst2)))
      (expireTask_live_submitted oracle hcol wCall [("taskId", tid)] hlive_call hclean hst2 hdl
        (byteCalls := byteCalls) (immutables := immutables))
  · -- Status 3 (`Verified`) → `finalizeTask` (`escrowFn 34`)
    have hdl : taskChallengeDeadline oracle wCall tid < wCall.blockTimestamp.val := by
      change taskChallengeDeadline oracle w tid < ts.val
      have hb : activeTaskDeadlineBound oracle w tid = taskChallengeDeadline oracle w tid := by
        simp only [activeTaskDeadlineBound, hst3, show ¬(3 = 0 ∨ 3 = 1) by decide,
          show ¬(3 = 2 ∨ 3 = 7) by decide, ↓reduceIte]
      rw [← hb]; exact hts_gt
    obtain ⟨res, hexec, hsuc, hpost⟩ :=
      finalizeTask_live_verified oracle hcol wCall [("taskId", tid)] hlive_call hclean hst3 hdl
        (byteCalls := byteCalls) (immutables := immutables)
    rw [hlook] at hpost
    rcases hpost with ⟨hst4, hw_all, hst_oth, hcli_eq, hesc_eq, hbond_eq, hnxt_eq,
      hbal_eq, hthis_eq, hlock_eq, htotW_eq, htotE_eq, htotB_eq, hinv_post⟩
    have hrec_eq : recipients = [taskWorker oracle w tid, treasuryAddr w, taskClient oracle w tid] := by
      simp only [recipients, activeTaskRecipients, hst3, ↓reduceIte]
    have htab0 : taskActiveBond oracle w tid = 0 := by
      simp only [taskActiveBond, hst3]; rfl
    have hpf_le : taskPayment oracle w tid + taskFee oracle w tid ≤ taskEscrow oracle w tid :=
      hlive.task_wf.post_verify_le (Or.inl hst3)
    let credits : List (Nat × Nat) :=
      [(taskWorker oracle w tid, taskPayment oracle w tid),
       (treasuryAddr w, taskFee oracle w tid),
       (taskClient oracle w tid, taskEscrow oracle w tid - taskPayment oracle w tid - taskFee oracle w tid)]
    have hw_all' : ∀ a, a < 2 ^ 160 →
        withdrawableVal oracle res.world a = withdrawableVal oracle w a + creditSum a credits := hw_all
    have hcred_sub : ∀ p ∈ credits, p.1 ∈ recipients.dedup := by
      intro p hp
      rw [List.mem_dedup, hrec_eq]
      simp only [credits, List.mem_cons, List.not_mem_nil, or_false] at hp
      rcases hp with rfl | rfl | rfl <;> simp
    have hcred_sum : (credits.map Prod.snd).sum = taskEscrow oracle w tid := by
      simp only [credits, List.map_cons, List.map_nil, List.sum_cons, List.sum_nil, Nat.add_zero]; omega
    have hfn34 : 34 < shillbotEscrowModel.functions.length := by
      rw [shillbotEscrow_function_count]; omega
    have hstep : EscrowLiveStep oracle byteCalls immutables w res.world :=
      ⟨34, hfn34, caller, ts, [tid], [("taskId", tid)], hts_ge,
       decodedCall_finalizeTask wCall htid64 rfl, ⟨res, hexec, hsuc, rfl⟩⟩
    have htotW' : totalWithdrawable oracle res.world =
        totalWithdrawable oracle w + taskActiveEscrow oracle w tid + taskActiveBond oracle w tid := by
      change totalWithdrawable oracle res.world = totalWithdrawable oracle wCall + taskEscrow oracle w tid at htotW_eq
      rw [htotW_eq, hsol_eq.totalWithdrawable_eq, htae_val, htab0, Nat.add_zero]
    have htotE' : totalActiveEscrow oracle res.world + taskActiveEscrow oracle w tid =
        totalActiveEscrow oracle w := by
      rw [htae_val, ← hsol_eq.totalActiveEscrow_eq]; exact htotE_eq
    have htotB' : totalActiveBond oracle res.world + taskActiveBond oracle w tid =
        totalActiveBond oracle w := by
      rw [htab0, Nat.add_zero, htotB_eq, hsol_eq.totalActiveBond_eq]
    refine ⟨res.world, hstep, by rw [hst4]; rfl, ?_, ?_, hst_oth, hcli_eq, hesc_eq, hbond_eq,
      hnxt_eq, hbal_eq, hthis_eq, hlock_eq, htotW', htotE', htotB', hinv_post⟩
    · intro a ha hnotin
      rw [hw_all' a ha]
      have hcs0 : creditSum a credits = 0 := by
        rw [hrec_eq] at hnotin
        have hne1 : taskWorker oracle w tid ≠ a := fun h => hnotin (h ▸ by simp)
        have hne2 : treasuryAddr w ≠ a := fun h => hnotin (h ▸ by simp)
        have hne3 : taskClient oracle w tid ≠ a := fun h => hnotin (h ▸ by simp)
        simp only [credits, creditSum_cons, creditSum_nil, hne1, hne2, hne3, ↓reduceIte, Nat.add_zero]
      rw [hcs0, Nat.add_zero]
    · have hmap_eq : (recipients.dedup.map (withdrawableVal oracle res.world)).sum =
          (recipients.dedup.map (fun a => withdrawableVal oracle w a + creditSum a credits)).sum :=
        congrArg List.sum (List.map_congr_left fun a ha =>
          hw_all' a (activeTaskRecipients_lt oracle w tid a (List.mem_dedup.mp ha)))
      rw [hmap_eq, list_sum_map_add, sum_creditSum_nodup recipients.dedup credits
        (List.nodup_dedup _) hcred_sub, hcred_sum, htae_val, htab0, Nat.add_zero]
  · -- Status 5 (`Disputed`) → `defaultResolve` (`escrowFn 33`)
    have hdl : taskResolutionDeadline oracle wCall tid < wCall.blockTimestamp.val := by
      change taskResolutionDeadline oracle w tid < ts.val
      have hb : activeTaskDeadlineBound oracle w tid = taskResolutionDeadline oracle w tid := by
        simp only [activeTaskDeadlineBound, hst5, show ¬(5 = 0 ∨ 5 = 1) by decide,
          show ¬(5 = 2 ∨ 5 = 7) by decide, show (5 : Nat) ≠ 3 by decide, ↓reduceIte]
      rw [← hb]; exact hts_gt
    obtain ⟨res, hexec, hsuc, hpost⟩ :=
      defaultResolve_live_disputed oracle hcol wCall [("taskId", tid)] hlive_call hclean hst5 hdl
        (byteCalls := byteCalls) (immutables := immutables)
    rw [hlook] at hpost
    rcases hpost with ⟨hst8, hw_all, hst_oth, hcli_eq, hesc_eq, hbond_eq, hnxt_eq,
      hbal_eq, hthis_eq, hlock_eq, htotW_eq, htotE_eq, htotB_eq, hinv_post⟩
    have hrec_eq : recipients =
        [taskWorker oracle w tid, treasuryAddr w, taskClient oracle w tid, taskChallenger oracle w tid] := by
      simp only [recipients, activeTaskRecipients, hst5, show (5 : Nat) ≠ 3 by decide, ↓reduceIte]
    have htab_val : taskActiveBond oracle w tid = taskBond oracle w tid := by
      simp only [taskActiveBond, hst5]; rfl
    have hpf_le : taskPayment oracle w tid + taskFee oracle w tid ≤ taskEscrow oracle w tid :=
      hlive.task_wf.post_verify_le (Or.inr hst5)
    let credits : List (Nat × Nat) :=
      [(taskWorker oracle w tid, taskPayment oracle w tid),
       (treasuryAddr w, taskFee oracle w tid),
       (taskClient oracle w tid, taskEscrow oracle w tid - taskPayment oracle w tid - taskFee oracle w tid),
       (taskChallenger oracle w tid, taskBond oracle w tid)]
    have hw_all' : ∀ a, a < 2 ^ 160 →
        withdrawableVal oracle res.world a = withdrawableVal oracle w a + creditSum a credits := hw_all
    have hcred_sub : ∀ p ∈ credits, p.1 ∈ recipients.dedup := by
      intro p hp
      rw [List.mem_dedup, hrec_eq]
      simp only [credits, List.mem_cons, List.not_mem_nil, or_false] at hp
      rcases hp with rfl | rfl | rfl | rfl <;> simp
    have hcred_sum : (credits.map Prod.snd).sum = taskEscrow oracle w tid + taskBond oracle w tid := by
      simp only [credits, List.map_cons, List.map_nil, List.sum_cons, List.sum_nil, Nat.add_zero]; omega
    have hfn33 : 33 < shillbotEscrowModel.functions.length := by
      rw [shillbotEscrow_function_count]; omega
    have hstep : EscrowLiveStep oracle byteCalls immutables w res.world :=
      ⟨33, hfn33, caller, ts, [tid], [("taskId", tid)], hts_ge,
       decodedCall_defaultResolve wCall htid64 rfl, ⟨res, hexec, hsuc, rfl⟩⟩
    have htotW' : totalWithdrawable oracle res.world =
        totalWithdrawable oracle w + taskActiveEscrow oracle w tid + taskActiveBond oracle w tid := by
      change totalWithdrawable oracle res.world =
        totalWithdrawable oracle wCall + (taskEscrow oracle w tid + taskBond oracle w tid) at htotW_eq
      rw [htotW_eq, hsol_eq.totalWithdrawable_eq, htae_val, htab_val, Nat.add_assoc]
    have htotE' : totalActiveEscrow oracle res.world + taskActiveEscrow oracle w tid =
        totalActiveEscrow oracle w := by
      rw [htae_val, ← hsol_eq.totalActiveEscrow_eq]; exact htotE_eq
    have htotB' : totalActiveBond oracle res.world + taskActiveBond oracle w tid =
        totalActiveBond oracle w := by
      rw [htab_val, ← hsol_eq.totalActiveBond_eq]; exact htotB_eq
    refine ⟨res.world, hstep, by rw [hst8]; rfl, ?_, ?_, hst_oth, hcli_eq, hesc_eq, hbond_eq,
      hnxt_eq, hbal_eq, hthis_eq, hlock_eq, htotW', htotE', htotB', hinv_post⟩
    · intro a ha hnotin
      rw [hw_all' a ha]
      have hcs0 : creditSum a credits = 0 := by
        rw [hrec_eq] at hnotin
        have hne1 : taskWorker oracle w tid ≠ a := fun h => hnotin (h ▸ by simp)
        have hne2 : treasuryAddr w ≠ a := fun h => hnotin (h ▸ by simp)
        have hne3 : taskClient oracle w tid ≠ a := fun h => hnotin (h ▸ by simp)
        have hne4 : taskChallenger oracle w tid ≠ a := fun h => hnotin (h ▸ by simp)
        simp only [credits, creditSum_cons, creditSum_nil, hne1, hne2, hne3, hne4, ↓reduceIte, Nat.add_zero]
      rw [hcs0, Nat.add_zero]
    · have hmap_eq : (recipients.dedup.map (withdrawableVal oracle res.world)).sum =
          (recipients.dedup.map (fun a => withdrawableVal oracle w a + creditSum a credits)).sum :=
        congrArg List.sum (List.map_congr_left fun a ha =>
          hw_all' a (activeTaskRecipients_lt oracle w tid a (List.mem_dedup.mp ha)))
      rw [hmap_eq, list_sum_map_add, sum_creditSum_nodup recipients.dedup credits
        (List.nodup_dedup _) hcred_sub, hcred_sum, htae_val, htab_val, Nat.add_assoc]
  · -- Status 7 (`Approved`) → `expireTask` (`escrowFn 35`)
    have hdl : taskSubmittedAt oracle wCall tid + taskVerificationTimeoutSecs oracle wCall tid <
        wCall.blockTimestamp.val := by
      change taskSubmittedAt oracle w tid + taskVerificationTimeoutSecs oracle w tid < ts.val
      have hb : activeTaskDeadlineBound oracle w tid =
          taskSubmittedAt oracle w tid + taskVerificationTimeoutSecs oracle w tid := by
        simp only [activeTaskDeadlineBound, hst7, show ¬(7 = 0 ∨ 7 = 1) by decide,
          or_true, ↓reduceIte]
      rw [← hb]; exact hts_gt
    exact hrefund_finish (Or.inr (Or.inr (Or.inr hst7)))
      (expireTask_live_approved oracle hcol wCall [("taskId", tid)] hlive_call hclean hst7 hdl
        (byteCalls := byteCalls) (immutables := immutables))

/-! ### Exact 2-Step `[expireTask(tid), withdraw()]` Anti-Fund-Lock Theorem -/

/-- **Concrete 2-Transaction Sequence `[expireTask(tid), withdraw()]`:**
    For ANY active task `tid` in `{Open (0), Claimed (1), Submitted (2), Approved (7)}` with
    `escrowWei > 0`, external `client ≠ thisAddress`, and accepting receiver hook, the explicit
    2-transaction sequence `[expireTask(tid) by caller1, withdraw() by client]` is GUARANTEED to
    succeed (even while paused!), moves `tid` to `Resolved (6)`, extracts exact
    `withdrawable_before[client] + escrowWei` wei out of `selfBalance`, zeroes
    `withdrawable[client]`, restores `reentrancyLockVal = 1`, and preserves `SolvencyInvariant`! -/
theorem shillbotEscrow_two_step_refund_and_withdraw
    (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (byteCalls : ByteCallEnvironment) (immutables : String → Uint256)
    (w : Verity.ContractState) (tid : Nat) (caller1 : Address)
    (hlive : EscrowLivenessState oracle w tid)
    (hst4 : taskState oracle w tid = 0 ∨ taskState oracle w tid = 1 ∨
            taskState oracle w tid = 2 ∨ taskState oracle w tid = 7)
    (hesc_pos : 0 < taskEscrow oracle w tid)
    (hcli_ext : taskClient oracle w tid ≠ w.thisAddress.val)
    (hcli_hook : AcceptingReceiverHook byteCalls (taskClient oracle w tid)) :
    let client := taskClient oracle w tid
    ∃ wFinal : Verity.ContractState,
      EscrowLiveTrace oracle byteCalls immutables 2 w wFinal ∧
      taskState oracle wFinal tid = 6 ∧
      withdrawableVal oracle wFinal client = 0 ∧
      wFinal.selfBalance.val + withdrawableVal oracle w client + taskEscrow oracle w tid =
        w.selfBalance.val ∧
      reentrancyLockVal wFinal = 1 ∧
      SolvencyInvariant oracle wFinal := by
  intro client
  let ts := activeTaskTimeoutTimestamp oracle w tid
  let wCall1 := withTxEnvelope w caller1 ts [tid]
  have hts_ge : w.blockTimestamp.val ≤ ts.val := activeTaskTimeoutTimestamp_ge oracle w tid
  have hts_gt : activeTaskDeadlineBound oracle w tid < ts.val :=
    activeTaskTimeoutTimestamp_gt_bound oracle w tid
  have htid64 : tid < 2 ^ 64 := hlive.task_wf.tid_lt
  have hclean1 : wordNormalize (wCall1.calldata.getD 0 0) < 2 ^ 64 :=
    withTxEnvelope_clean_u64 w caller1 ts htid64
  have hlive1 : EscrowLivenessState oracle wCall1 tid :=
    withTxEnvelope_preserves_livenessState caller1 ts [tid] hlive
  -- Step 1: `expireTask(tid)` by arbitrary `caller1`
  have hexp : ∃ res1 : FrameResult,
      executeBody oracle escrowFields wCall1 [("taskId", tid)] (escrowFn 35).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok res1 ∧
      res1.success = true ∧
      RefundSettlementPost oracle wCall1 res1.world tid := by
    rcases hst4 with hst0 | hst1 | hst2 | hst7
    · have hdl : taskDeadline oracle wCall1 tid < wCall1.blockTimestamp.val := by
        change taskDeadline oracle w tid < ts.val
        have hb : activeTaskDeadlineBound oracle w tid = taskDeadline oracle w tid := by
          simp only [activeTaskDeadlineBound, hst0, true_or, ↓reduceIte]
        rw [← hb]; exact hts_gt
      exact expireTask_live_open oracle hcol wCall1 [("taskId", tid)] hlive1 hclean1 hst0 hdl
        (byteCalls := byteCalls) (immutables := immutables)
    · have hdl : taskDeadline oracle wCall1 tid < wCall1.blockTimestamp.val := by
        change taskDeadline oracle w tid < ts.val
        have hb : activeTaskDeadlineBound oracle w tid = taskDeadline oracle w tid := by
          simp only [activeTaskDeadlineBound, hst1, or_true, ↓reduceIte]
        rw [← hb]; exact hts_gt
      exact expireTask_live_claimed oracle hcol wCall1 [("taskId", tid)] hlive1 hclean1 hst1 hdl
        (byteCalls := byteCalls) (immutables := immutables)
    · have hdl : taskSubmittedAt oracle wCall1 tid + taskVerificationTimeoutSecs oracle wCall1 tid <
          wCall1.blockTimestamp.val := by
        change taskSubmittedAt oracle w tid + taskVerificationTimeoutSecs oracle w tid < ts.val
        have hb : activeTaskDeadlineBound oracle w tid =
            taskSubmittedAt oracle w tid + taskVerificationTimeoutSecs oracle w tid := by
          simp only [activeTaskDeadlineBound, hst2, show ¬(2 = 0 ∨ 2 = 1) by decide,
            true_or, ↓reduceIte]
        rw [← hb]; exact hts_gt
      exact expireTask_live_submitted oracle hcol wCall1 [("taskId", tid)] hlive1 hclean1 hst2 hdl
        (byteCalls := byteCalls) (immutables := immutables)
    · have hdl : taskSubmittedAt oracle wCall1 tid + taskVerificationTimeoutSecs oracle wCall1 tid <
          wCall1.blockTimestamp.val := by
        change taskSubmittedAt oracle w tid + taskVerificationTimeoutSecs oracle w tid < ts.val
        have hb : activeTaskDeadlineBound oracle w tid =
            taskSubmittedAt oracle w tid + taskVerificationTimeoutSecs oracle w tid := by
          simp only [activeTaskDeadlineBound, hst7, show ¬(7 = 0 ∨ 7 = 1) by decide,
            or_true, ↓reduceIte]
        rw [← hb]; exact hts_gt
      exact expireTask_live_approved oracle hcol wCall1 [("taskId", tid)] hlive1 hclean1 hst7 hdl
        (byteCalls := byteCalls) (immutables := immutables)
  obtain ⟨res1, hexec1, hsuc1, hpost1⟩ := hexp
  rcases hpost1 with ⟨hst1_6, hw1_cli, _, _, _, _, _, _, hbal1, hthis1, hlock1, _, _, _, hinv1⟩
  have hw1_cli' : withdrawableVal oracle res1.world client =
      withdrawableVal oracle w client + taskEscrow oracle w tid := hw1_cli
  have hfn35 : 35 < shillbotEscrowModel.functions.length := by
    rw [shillbotEscrow_function_count]; omega
  have hstep1 : EscrowLiveStep oracle byteCalls immutables w res1.world :=
    ⟨35, hfn35, caller1, ts, [tid], [("taskId", tid)], hts_ge,
     decodedCall_expireTask wCall1 htid64 rfl, ⟨res1, hexec1, hsuc1, rfl⟩⟩
  -- Step 2: `withdraw()` by `client`
  let clientAddr : Address := ⟨client, taskClient_lt oracle w tid⟩
  let wCall2 := withTxEnvelope res1.world clientAddr res1.world.blockTimestamp []
  have hsol2 : SolvencyInvariant oracle wCall2 :=
    (SolvencyStateEq.of_storage_eq rfl (fun _ => rfl)).preserves_solvency hinv1
  have hunlock2 : reentrancyLockVal wCall2 ≠ 2 := by
    change reentrancyLockVal res1.world ≠ 2; rw [hlock1]; exact hlive.unlocked
  have hpos2 : 0 < withdrawableVal oracle wCall2 wCall2.sender.val := by
    change 0 < withdrawableVal oracle res1.world client
    rw [hw1_cli']; omega
  obtain ⟨res2, hexec2, hsuc2, hpost2⟩ := withdraw_live oracle hcol wCall2 [] hsol2 hunlock2 hpos2
    hcli_hook (byteCalls := byteCalls) (immutables := immutables)
  rcases hpost2 with ⟨hw2_0, _, hst2, _, _, _, _, _, hlock2, _, _, _, hbal2_ext, _, hinv2⟩
  have hfn46 : 46 < shillbotEscrowModel.functions.length := by
    rw [shillbotEscrow_function_count]; omega
  have hstep2 : EscrowLiveStep oracle byteCalls immutables res1.world res2.world :=
    ⟨46, hfn46, clientAddr, res1.world.blockTimestamp, [], [], Nat.le_refl _,
     decodedCall_withdraw wCall2, ⟨res2, hexec2, hsuc2, rfl⟩⟩
  have hbal2 : res2.world.selfBalance.val + (withdrawableVal oracle w client + taskEscrow oracle w tid) =
      w.selfBalance.val := by
    have hne : wCall2.sender.val ≠ wCall2.thisAddress.val := by
      change client ≠ res1.world.thisAddress.val; rw [hthis1]; exact hcli_ext
    have hb := hbal2_ext hne
    change res2.world.selfBalance.val + withdrawableVal oracle res1.world client =
      res1.world.selfBalance.val at hb
    rw [hw1_cli', hbal1] at hb; exact hb
  exact ⟨res2.world,
    EscrowLiveTrace.cons hstep1 (EscrowLiveTrace.cons hstep2 (EscrowLiveTrace.nil res2.world)),
    by rw [hst2 tid htid64]; exact hst1_6,
    hw2_0,
    by rw [Nat.add_assoc]; exact hbal2,
    hlock2, hinv2⟩

/-! ### MASTER COMPOSED MULTI-TRANSACTION ANTI-FUND-LOCK THEOREM -/

/-- **MASTER COMPOSED ANTI-FUND-LOCK THEOREM (`ShillbotEscrow`):**
    For EVERY active task `tid` in EVERY non-terminal status `{Open (0), Claimed (1),
    Submitted (2), Verified (3), Disputed (5), Approved (7)}`, in ANY solvent, unlocked
    contract state (EVEN WHILE PAUSED, with ZERO owner/worker/attester cooperation, and under
    ARBITRARY 1/3/4-way recipient aliasing!), provided each settlement recipient of `tid` is an
    external address (`≠ thisAddress`) with an accepting ETH receiver hook:
    there EXISTS a concrete **fully permissionless** multi-transaction trace (`1 ≤ k ≤ 5` steps:
    1 timeout settlement step + at most 4 `withdrawFor` steps, ALL executed by ANY single
    permissionless `caller : Address`) reaching `wFinal` such that:
    1. `tid` is in a terminal state (`Finalized (4)`, `Resolved (6)`, or `DefaultResolved (8)`),
    2. EVERY settlement recipient `a ∈ activeTaskRecipients oracle w tid` has `withdrawable[a] = 0`
       (ZERO residual balance left inside the contract),
    3. **100% EXACT ETH EXTRACTION (ZERO DUST / ZERO TRAPPED WEI):**
       `wFinal.selfBalance + preExistingRecipientWithdrawable + taskActiveEscrow + taskActiveBond = w.selfBalance`,
    4. Unrelated accounts' `withdrawable` and all other tasks `id ≠ tid` are COMPLETELY untouched,
    5. `SolvencyInvariant oracle wFinal` is preserved, `reentrancyLockVal wFinal ≠ 2`, and
       whenever `taskActiveEscrow + taskActiveBond > 0`, `reentrancyLockVal wFinal = 1`! -/
theorem shillbotEscrow_master_anti_fund_lock
    (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (byteCalls : ByteCallEnvironment) (immutables : String → Uint256)
    (w : Verity.ContractState) (tid : Nat) (caller : Address)
    (hlive : EscrowLivenessState oracle w tid)
    (hrec_ext : ∀ a ∈ activeTaskRecipients oracle w tid,
      a ≠ w.thisAddress.val ∧ AcceptingReceiverHook byteCalls a) :
    let recipients := activeTaskRecipients oracle w tid
    ∃ (k : Nat) (wFinal : Verity.ContractState),
      1 ≤ k ∧ k ≤ 1 + recipients.dedup.length ∧ k ≤ 5 ∧
      EscrowLiveTrace oracle byteCalls immutables k w wFinal ∧
      isTerminalTaskState (taskState oracle wFinal tid) = true ∧
      (∀ a ∈ recipients, withdrawableVal oracle wFinal a = 0) ∧
      (∀ a, a < 2 ^ 160 → a ∉ recipients →
        withdrawableVal oracle wFinal a = withdrawableVal oracle w a) ∧
      (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle wFinal id = taskState oracle w id) ∧
      (∀ id, id < 2 ^ 64 → taskClient oracle wFinal id = taskClient oracle w id) ∧
      (∀ id, id < 2 ^ 64 → taskEscrow oracle wFinal id = taskEscrow oracle w id) ∧
      (∀ id, id < 2 ^ 64 → taskBond oracle wFinal id = taskBond oracle w id) ∧
      nextTaskIdVal wFinal = nextTaskIdVal w ∧
      wFinal.thisAddress = w.thisAddress ∧
      wFinal.selfBalance.val + (recipients.dedup.map (withdrawableVal oracle w)).sum +
        taskActiveEscrow oracle w tid + taskActiveBond oracle w tid = w.selfBalance.val ∧
      totalWithdrawable oracle wFinal + (recipients.dedup.map (withdrawableVal oracle w)).sum =
        totalWithdrawable oracle w ∧
      reentrancyLockVal wFinal ≠ 2 ∧
      (0 < taskActiveEscrow oracle w tid + taskActiveBond oracle w tid →
        reentrancyLockVal wFinal = 1) ∧
      SolvencyInvariant oracle wFinal := by
  intro recipients
  -- Phase 1: 1-step permissionless timeout settlement across ALL 6 active statuses
  obtain ⟨wSettled, hstep_settle, hterm, hwS_oth, hsumS, hstS_oth, hcliS, hescS, hbondS,
    hnxtS, hbalS, hthisS, hlockS, htotWS, _, _, hinvS⟩ :=
    shillbotEscrow_universal_eventual_settlement oracle hcol byteCalls immutables w tid caller hlive
  -- Phase 2: Permissionless multi-recipient drain via `withdrawFor` (`escrowFn 47`)
  have hreqsS : ∀ a ∈ recipients,
      a < 2 ^ 160 ∧ a ≠ wSettled.thisAddress.val ∧ AcceptingReceiverHook byteCalls a := by
    intro a ha
    have ⟨hext, hhook⟩ := hrec_ext a ha
    exact ⟨activeTaskRecipients_lt oracle w tid a ha, by rw [hthisS]; exact hext, hhook⟩
  obtain ⟨kDrain, wFinal, hkDrain_le, htrace_drain, hwF_zero, hwF_oth, hstF, hcliF, hescF, hbondF,
    hnxtF, hthisF, hbalF, htotWF, hlockF_ne, hlockF_one, hinvF⟩ :=
    drainRecipients_live oracle hcol byteCalls immutables caller recipients wSettled
      hinvS (by rw [hlockS]; exact hlive.unlocked) hreqsS
  have hlen4 : recipients.dedup.length ≤ 4 :=
    activeTaskRecipients_dedup_length_le_four oracle w tid
  have hbal_final :
      wFinal.selfBalance.val + (recipients.dedup.map (withdrawableVal oracle w)).sum +
        taskActiveEscrow oracle w tid + taskActiveBond oracle w tid = w.selfBalance.val := by
    rw [hsumS, hbalS] at hbalF
    rw [← Nat.add_assoc, ← Nat.add_assoc] at hbalF
    exact hbalF
  have htotW_final :
      totalWithdrawable oracle wFinal + (recipients.dedup.map (withdrawableVal oracle w)).sum =
        totalWithdrawable oracle w := by
    have h1 : totalWithdrawable oracle wFinal +
        ((recipients.dedup.map (withdrawableVal oracle w)).sum +
          taskActiveEscrow oracle w tid + taskActiveBond oracle w tid) =
        totalWithdrawable oracle w + taskActiveEscrow oracle w tid + taskActiveBond oracle w tid := by
      rw [← hsumS, ← htotWS]; exact htotWF
    rw [← Nat.add_assoc, ← Nat.add_assoc] at h1
    exact Nat.add_right_cancel (Nat.add_right_cancel h1)
  refine ⟨kDrain + 1, wFinal, Nat.succ_le_succ (Nat.zero_le _),
    by rw [Nat.add_comm 1]; exact Nat.add_le_add_right hkDrain_le 1,
    by omega,
    EscrowLiveTrace.cons hstep_settle htrace_drain,
    by rw [hstF tid hlive.task_wf.tid_lt]; exact hterm,
    hwF_zero,
    fun a ha hnot => by rw [hwF_oth a ha hnot, hwS_oth a ha hnot],
    fun id hid hne => by rw [hstF id hid, hstS_oth id hid hne],
    fun id hid => by rw [hcliF id hid, hcliS id hid],
    fun id hid => by rw [hescF id hid, hescS id hid],
    fun id hid => by rw [hbondF id hid, hbondS id hid],
    by rw [hnxtF, hnxtS],
    by rw [hthisF, hthisS],
    hbal_final, htotW_final, hlockF_ne,
    fun hpos => hlockF_one (by rw [hsumS]; omega),
    hinvF⟩

/-- Concrete non-vacuous instantiation of `shillbotEscrow_master_anti_fund_lock` under
    Verity's `staticAdversary` ETH receiver (ZERO abstract receiver-hook parameter!). -/
theorem shillbotEscrow_master_anti_fund_lock_static
    (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (g : Nat) (immutables : String → Uint256)
    (w : Verity.ContractState) (tid : Nat) (caller : Address)
    (hlive : EscrowLivenessState oracle w tid)
    (hrec_ext : ∀ a ∈ activeTaskRecipients oracle w tid, a ≠ w.thisAddress.val) :
    let byteCalls : ByteCallEnvironment :=
      { adversary := some (DenoteByteExternalCalls.staticAdversary (fun _ _ => (true, [], [])))
        gas := some g }
    let recipients := activeTaskRecipients oracle w tid
    ∃ (k : Nat) (wFinal : Verity.ContractState),
      1 ≤ k ∧ k ≤ 1 + recipients.dedup.length ∧ k ≤ 5 ∧
      EscrowLiveTrace oracle byteCalls immutables k w wFinal ∧
      isTerminalTaskState (taskState oracle wFinal tid) = true ∧
      (∀ a ∈ recipients, withdrawableVal oracle wFinal a = 0) ∧
      wFinal.selfBalance.val + (recipients.dedup.map (withdrawableVal oracle w)).sum +
        taskActiveEscrow oracle w tid + taskActiveBond oracle w tid = w.selfBalance.val ∧
      SolvencyInvariant oracle wFinal := by
  intro byteCalls recipients
  obtain ⟨k, wFinal, h1, h2, h3, htr, hterm, hz, _, _, _, _, _, _, _, hbal, _, _, _, hinvF⟩ :=
    shillbotEscrow_master_anti_fund_lock oracle hcol byteCalls immutables w tid caller hlive
      (fun a ha => ⟨hrec_ext a ha, staticAdversary_acceptingReceiverHook g a⟩)
  exact ⟨k, wFinal, h1, h2, h3, htr, hterm, hz, hbal, hinvF⟩

/-! =========================================================================
    SECTION 6: COMPLETE ABI-ENTRY `calldataload` DIRTY-BITS & DYNAMIC-ABI
               GUARDS COVERING ALL 25 GUARDED ENTRY POINTS + 51-FUNCTION
               EXHAUSTIVE CLASSIFICATION
    ========================================================================= -/

/-- Master lemma: any function whose `body` begins with a single scalar `calldataload`
    dirty-bits guard `.ite (.lt (.calldataload (.literal (4 + 32 * idx))) (.literal bound)) [] [.revertEmpty]`
    reverts cleanly with empty revert data (`⟨false, [], beginTransaction before⟩`) and
    zero storage mutations whenever raw calldata word `idx` carries dirty upper bits
    (`bound ≤ wordNormalize (before.calldata.getD idx 0)`). Holds for ARBITRARY `bindings`
    (even masked `DecodedCall` bindings!). -/
theorem single_head_abi_guard_dirty_reverts (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {idx bound : Nat} {rest : List Stmt}
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hoff : 4 + 32 * idx < 2 ^ 256) (hbnd : bound < 2 ^ 256)
    (hdirty : bound ≤ wordNormalize (before.calldata.getD idx 0)) :
    executeBody oracle escrowFields before bindings
      (.ite (.lt (.calldataload (.literal (4 + 32 * idx))) (.literal bound)) [] [.revertEmpty] :: rest)
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨false, [], beginTransaction before⟩ := by
  rw [executeBody_eq_finishFrame]
  have hcd : (initDenoteState (beginTransaction before) bindings byteCalls immutables).world.calldata =
      before.calldata := rfl
  rw [fwd_abi_guard_dirty_revert hoff hbnd (by rw [hcd]; exact hdirty)]
  rfl

/-- Master lemma for functions with a leading `.mstore 64 128` before a scalar guard
    (`withdrawFor`, `submitCommittedWork`, `verifyTaskAttested`). -/
theorem mstore64_then_abi_guard_dirty_reverts (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {idx bound : Nat} {rest : List Stmt}
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hoff : 4 + 32 * idx < 2 ^ 256) (hbnd : bound < 2 ^ 256)
    (hdirty : bound ≤ wordNormalize (before.calldata.getD idx 0)) :
    executeBody oracle escrowFields before bindings
      (.mstore (.literal 64) (.literal 128) ::
       .ite (.lt (.calldataload (.literal (4 + 32 * idx))) (.literal bound)) [] [.revertEmpty] :: rest)
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨false, [], beginTransaction before⟩ := by
  rw [executeBody_eq_finishFrame]
  rw [fwd_mstore (evalExpr_literal_lt _ _ _ (by decide)) (evalExpr_literal_lt _ _ _ (by decide))]
  rw [fwd_abi_guard_dirty_revert hoff hbnd (by exact hdirty)]
  rfl

/-- All 13 single-`uint64`-head entry points of `shillbotEscrowModel`:
    `rejectedArtifacts` (2), `getTask` (20), `cancelTask` (23), `claimTask` (24),
    `reclaimExpiredClaim` (25), `commitWork` (26), `submitWork` (28), `approveTask` (29),
    `challengeTask` (31), `defaultResolve` (33), `finalizeTask` (34), `expireTask` (35),
    `taskClaimedAt` (40). -/
def isHeadU64GuardedIdx (i : Nat) : Bool :=
  i == 2 || i == 20 || i == 23 || i == 24 || i == 25 || i == 26 ||
  i == 28 || i == 29 || i == 31 || i == 32 || i == 33 || i == 34 ||
  i == 35 || i == 40 || i == 41 || i == 42

/-- All 4 single-`address`-head entry points of `shillbotEscrowModel`:
    `workerLastStrikeAt` (38), `workerActiveClaims` (39), `withdrawable` (45),
    `transferOwnership` (49). -/
def isHeadAddrGuardedIdx (i : Nat) : Bool :=
  i == 38 || i == 39 || i == 45 || i == 49

private theorem head_u64_guard_check :
    (List.range 51).all (fun i =>
      if isHeadU64GuardedIdx i then
        if h : i < shillbotEscrowModel.functions.length then
          match (shillbotEscrowModel.functions[i]'h).body with
          | .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty] :: _ => true
          | _ => false
        else false
      else true) = true := by decide

private theorem head_addr_guard_check :
    (List.range 51).all (fun i =>
      if isHeadAddrGuardedIdx i then
        if h : i < shillbotEscrowModel.functions.length then
          match (shillbotEscrowModel.functions[i]'h).body with
          | .ite (.lt (.calldataload (.literal 4)) (.literal 1461501637330902918203684832716283019655932542976)) [] [.revertEmpty] :: _ => true
          | _ => false
        else false
      else true) = true := by decide

/-- Unified ABI dirty-bits theorem covering ALL 16 entry points with a leading `uint64`
    guard at calldata offset 4 (`rejectedArtifacts`, `getTask`, `cancelTask`, `claimTask`,
    `reclaimExpiredClaim`, `commitWork`, `submitWork`, `approveTask`, `challengeTask`,
    `resolveChallenge`, `defaultResolve`, `finalizeTask`, `expireTask`, `taskClaimedAt`,
    `reopenCooldownUntil`, `workCommits`): any raw word `≥ 2^64` at calldata word 0 reverts
    cleanly with empty revert data and zero storage mutations! -/
theorem all_16_head_u64_dirty_bits_revert (oracle : DenoteOracle)
    (i : Nat) (hi : i < shillbotEscrowModel.functions.length)
    (hidx : isHeadU64GuardedIdx i = true)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hdirty : 2 ^ 64 ≤ wordNormalize (before.calldata.getD 0 0)) :
    executeBody oracle escrowFields before bindings (escrowFn i hi).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨false, [], beginTransaction before⟩ := by
  have hi51 : i < 51 := by rw [← shillbotEscrow_function_count]; exact hi
  have hall := List.all_eq_true.mp head_u64_guard_check i (List.mem_range.mpr hi51)
  simp only [hidx, ↓reduceIte, hi, dite_true] at hall
  change executeBody oracle escrowFields before bindings (shillbotEscrowModel.functions[i]'hi).body
    shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = _
  generalize (shillbotEscrowModel.functions[i]'hi).body = body at hall ⊢
  split at hall
  · exact single_head_abi_guard_dirty_reverts oracle before bindings (idx := 0)
      (bound := 18446744073709551616) (by decide) (by decide) hdirty
  · cases hall

/-- Unified ABI dirty-bits theorem covering ALL 4 entry points with a leading `address`
    guard at calldata offset 4 (`workerLastStrikeAt`, `workerActiveClaims`, `withdrawable`,
    `transferOwnership`): any raw word `≥ 2^160` at calldata word 0 reverts cleanly with
    empty revert data and zero storage mutations! -/
theorem all_4_head_addr_dirty_bits_revert (oracle : DenoteOracle)
    (i : Nat) (hi : i < shillbotEscrowModel.functions.length)
    (hidx : isHeadAddrGuardedIdx i = true)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hdirty : 2 ^ 160 ≤ wordNormalize (before.calldata.getD 0 0)) :
    executeBody oracle escrowFields before bindings (escrowFn i hi).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨false, [], beginTransaction before⟩ := by
  have hi51 : i < 51 := by rw [← shillbotEscrow_function_count]; exact hi
  have hall := List.all_eq_true.mp head_addr_guard_check i (List.mem_range.mpr hi51)
  simp only [hidx, ↓reduceIte, hi, dite_true] at hall
  change executeBody oracle escrowFields before bindings (shillbotEscrowModel.functions[i]'hi).body
    shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = _
  generalize (shillbotEscrowModel.functions[i]'hi).body = body at hall ⊢
  split at hall
  · exact single_head_abi_guard_dirty_reverts oracle before bindings (idx := 0)
      (bound := 1461501637330902918203684832716283019655932542976) (by decide) (by decide) hdirty
  · cases hall

/-- `withdrawFor(to)` (`escrowFn 47`): dirty `address` (`word0 ≥ 2^160`) reverts cleanly
    with empty revert data before mutating storage or touching the reentrancy lock! -/
theorem withdrawFor_dirty_address_reverts (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hdirty : 2 ^ 160 ≤ wordNormalize (before.calldata.getD 0 0)) :
    executeBody oracle escrowFields before bindings (escrowFn 47).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨false, [], beginTransaction before⟩ := by
  have hpre : (escrowFn 47).body =
      .mstore (.literal 64) (.literal 128) ::
      .ite (.lt (.calldataload (.literal 4)) (.literal 1461501637330902918203684832716283019655932542976)) [] [.revertEmpty] ::
      (escrowFn 47).body.drop 2 := rfl
  rw [hpre]
  exact mstore64_then_abi_guard_dirty_reverts oracle before bindings (idx := 0)
    (bound := 1461501637330902918203684832716283019655932542976) (by decide) (by decide) hdirty

/-- `resolveChallenge(taskId, challengerWon)` (`escrowFn 32`): dirty `uint64 taskId` (`word0 ≥ 2^64`)
    OR dirty `bool challengerWon` (`word1 ≥ 2`) reverts cleanly with empty revert data before
    checking ownership or mutating storage! -/
theorem resolveChallenge_dirty_bits_reverts (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hdirty : 2 ^ 64 ≤ wordNormalize (before.calldata.getD 0 0) ∨
              2 ≤ wordNormalize (before.calldata.getD 1 0)) :
    executeBody oracle escrowFields before bindings (escrowFn 32).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨false, [], beginTransaction before⟩ := by
  have hpre : (escrowFn 32).body =
      .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty] ::
      .ite (.lt (.calldataload (.literal 36)) (.literal 2)) [] [.revertEmpty] ::
      (escrowFn 32).body.drop 2 := rfl
  rw [hpre, executeBody_eq_finishFrame]
  by_cases h0 : 2 ^ 64 ≤ wordNormalize (before.calldata.getD 0 0)
  · rw [fwd_abi_guard_dirty_revert (idx := 0) (bound := 18446744073709551616) (by decide) (by decide) h0]; rfl
  · have h1 : 2 ≤ wordNormalize (before.calldata.getD 1 0) := hdirty.resolve_left h0
    rw [fwd_abi_guard_pass (idx := 0) (bound := 18446744073709551616) (by decide) (by decide)
      (show wordNormalize (before.calldata.getD 0 0) < 18446744073709551616 by omega)]
    rw [fwd_abi_guard_dirty_revert (idx := 1) (bound := 2) (by decide) (by decide) h1]; rfl

/-- `reopenCooldownUntil(taskId, worker)` (`escrowFn 41`): dirty `uint64` OR dirty `address` reverts cleanly! -/
theorem reopenCooldownUntil_dirty_bits_reverts (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hdirty : 2 ^ 64 ≤ wordNormalize (before.calldata.getD 0 0) ∨
              2 ^ 160 ≤ wordNormalize (before.calldata.getD 1 0)) :
    executeBody oracle escrowFields before bindings (escrowFn 41).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨false, [], beginTransaction before⟩ := by
  have hpre : (escrowFn 41).body =
      .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty] ::
      .ite (.lt (.calldataload (.literal 36)) (.literal 1461501637330902918203684832716283019655932542976)) [] [.revertEmpty] ::
      (escrowFn 41).body.drop 2 := rfl
  rw [hpre, executeBody_eq_finishFrame]
  by_cases h0 : 2 ^ 64 ≤ wordNormalize (before.calldata.getD 0 0)
  · rw [fwd_abi_guard_dirty_revert (idx := 0) (bound := 18446744073709551616) (by decide) (by decide) h0]; rfl
  · have h1 : 2 ^ 160 ≤ wordNormalize (before.calldata.getD 1 0) := hdirty.resolve_left h0
    rw [fwd_abi_guard_pass (idx := 0) (bound := 18446744073709551616) (by decide) (by decide)
      (show wordNormalize (before.calldata.getD 0 0) < 18446744073709551616 by omega)]
    rw [fwd_abi_guard_dirty_revert (idx := 1) (bound := 1461501637330902918203684832716283019655932542976) (by decide) (by decide) h1]; rfl

/-- `workCommits(taskId, worker)` (`escrowFn 42`): dirty `uint64` OR dirty `address` reverts cleanly! -/
theorem workCommits_dirty_bits_reverts (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hdirty : 2 ^ 64 ≤ wordNormalize (before.calldata.getD 0 0) ∨
              2 ^ 160 ≤ wordNormalize (before.calldata.getD 1 0)) :
    executeBody oracle escrowFields before bindings (escrowFn 42).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨false, [], beginTransaction before⟩ := by
  have hpre : (escrowFn 42).body =
      .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty] ::
      .ite (.lt (.calldataload (.literal 36)) (.literal 1461501637330902918203684832716283019655932542976)) [] [.revertEmpty] ::
      (escrowFn 42).body.drop 2 := rfl
  rw [hpre, executeBody_eq_finishFrame]
  by_cases h0 : 2 ^ 64 ≤ wordNormalize (before.calldata.getD 0 0)
  · rw [fwd_abi_guard_dirty_revert (idx := 0) (bound := 18446744073709551616) (by decide) (by decide) h0]; rfl
  · have h1 : 2 ^ 160 ≤ wordNormalize (before.calldata.getD 1 0) := hdirty.resolve_left h0
    rw [fwd_abi_guard_pass (idx := 0) (bound := 18446744073709551616) (by decide) (by decide)
      (show wordNormalize (before.calldata.getD 0 0) < 18446744073709551616 by omega)]
    rw [fwd_abi_guard_dirty_revert (idx := 1) (bound := 1461501637330902918203684832716283019655932542976) (by decide) (by decide) h1]; rfl

/-- `createTask(statementCommitment, policyId, verificationKind, deadline, requiresApproval)`
    (`escrowFn 22`): ANY dirty scalar among `uint8 verificationKind` (word 2 ≥ 2^8),
    `uint64 deadline` (word 3 ≥ 2^64), or `bool requiresApproval` (word 4 ≥ 2) reverts cleanly
    with empty revert data BEFORE checking pause or mutating storage! -/
theorem createTask_dirty_bits_reverts (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hdirty : 2 ^ 8 ≤ wordNormalize (before.calldata.getD 2 0) ∨
              2 ^ 64 ≤ wordNormalize (before.calldata.getD 3 0) ∨
              2 ≤ wordNormalize (before.calldata.getD 4 0)) :
    executeBody oracle escrowFields before bindings (escrowFn 22).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨false, [], beginTransaction before⟩ := by
  have hpre : (escrowFn 22).body =
      .ite (.lt (.calldataload (.literal 68)) (.literal 256)) [] [.revertEmpty] ::
      .ite (.lt (.calldataload (.literal 100)) (.literal 18446744073709551616)) [] [.revertEmpty] ::
      .ite (.lt (.calldataload (.literal 132)) (.literal 2)) [] [.revertEmpty] ::
      (escrowFn 22).body.drop 3 := rfl
  rw [hpre, executeBody_eq_finishFrame]
  by_cases h2 : 2 ^ 8 ≤ wordNormalize (before.calldata.getD 2 0)
  · rw [fwd_abi_guard_dirty_revert (idx := 2) (bound := 256) (by decide) (by decide) h2]; rfl
  · rw [fwd_abi_guard_pass (idx := 2) (bound := 256) (by decide) (by decide)
      (show wordNormalize (before.calldata.getD 2 0) < 256 by omega)]
    by_cases h3 : 2 ^ 64 ≤ wordNormalize (before.calldata.getD 3 0)
    · rw [fwd_abi_guard_dirty_revert (idx := 3) (bound := 18446744073709551616) (by decide) (by decide) h3]; rfl
    · have h4 : 2 ≤ wordNormalize (before.calldata.getD 4 0) := by rcases hdirty with h | h | h <;> omega
      rw [fwd_abi_guard_pass (idx := 3) (bound := 18446744073709551616) (by decide) (by decide)
        (show wordNormalize (before.calldata.getD 3 0) < 18446744073709551616 by omega)]
      rw [fwd_abi_guard_dirty_revert (idx := 4) (bound := 2) (by decide) (by decide) h4]; rfl

/-- `verifyTaskAttested(taskId, score, sig)` (`escrowFn 30`, `.explicitPrelude`):
    dirty `uint64 taskId` (word 0 ≥ 2^64) OR dirty `uint64 score` (word 1 ≥ 2^64) reverts
    cleanly with empty revert data before any storage reads, ecrecover calls, or mutations! -/
theorem verifyTaskAttested_dirty_bits_reverts (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hdirty : 2 ^ 64 ≤ wordNormalize (before.calldata.getD 0 0) ∨
              2 ^ 64 ≤ wordNormalize (before.calldata.getD 1 0)) :
    executeBody oracle escrowFields before bindings (escrowFn 30).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨false, [], beginTransaction before⟩ := by
  have hpre : (escrowFn 30).body =
      .mstore (.literal 64) (.literal 128) ::
      .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty] ::
      .letVar "_verity_slice_tmp_4" (.calldataload (.literal 4)) ::
      .ite (.lt (.calldataload (.literal 36)) (.literal 18446744073709551616)) [] [.revertEmpty] ::
      (escrowFn 30).body.drop 4 := rfl
  rw [hpre, executeBody_eq_finishFrame]
  rw [fwd_mstore (evalExpr_literal_lt _ _ _ (by decide)) (evalExpr_literal_lt _ _ _ (by decide))]
  by_cases h0 : 2 ^ 64 ≤ wordNormalize (before.calldata.getD 0 0)
  · rw [fwd_abi_guard_dirty_revert (idx := 0) (bound := 18446744073709551616) (by decide) (by decide) h0]; rfl
  · have h1 : 2 ^ 64 ≤ wordNormalize (before.calldata.getD 1 0) := hdirty.resolve_left h0
    rw [fwd_abi_guard_pass (idx := 0) (bound := 18446744073709551616) (by decide) (by decide)
      (show wordNormalize (before.calldata.getD 0 0) < 18446744073709551616 by omega)]
    rw [step_letVar (evalExpr_calldataload (evalExpr_literal_lt _ _ _ (by decide)))]
    rw [fwd_abi_guard_dirty_revert (idx := 1) (bound := 18446744073709551616) (by decide) (by decide) h1]; rfl

/-- `submitCommittedWork(taskId, contentIdHash, artifactHash, salt, score, sig)`
    (`escrowFn 27`, `.explicitPrelude`): dirty `uint64 taskId` (word 0 ≥ 2^64) OR dirty
    `uint64 score` (word 4 ≥ 2^64) reverts cleanly with empty revert data before any storage
    reads, keccak256/ecrecover calls, or mutations! -/
theorem submitCommittedWork_dirty_bits_reverts (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hdirty : 2 ^ 64 ≤ wordNormalize (before.calldata.getD 0 0) ∨
              2 ^ 64 ≤ wordNormalize (before.calldata.getD 4 0)) :
    executeBody oracle escrowFields before bindings (escrowFn 27).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨false, [], beginTransaction before⟩ := by
  have hpre : (escrowFn 27).body =
      .mstore (.literal 64) (.literal 128) ::
      .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty] ::
      .letVar "_verity_slice_tmp_4" (.calldataload (.literal 4)) ::
      .letVar "_verity_slice_tmp_5" (.calldataload (.literal 36)) ::
      .letVar "_verity_slice_tmp_6" (.calldataload (.literal 68)) ::
      .letVar "_verity_slice_tmp_7" (.calldataload (.literal 100)) ::
      .ite (.lt (.calldataload (.literal 132)) (.literal 18446744073709551616)) [] [.revertEmpty] ::
      (escrowFn 27).body.drop 7 := rfl
  rw [hpre, executeBody_eq_finishFrame]
  rw [fwd_mstore (evalExpr_literal_lt _ _ _ (by decide)) (evalExpr_literal_lt _ _ _ (by decide))]
  by_cases h0 : 2 ^ 64 ≤ wordNormalize (before.calldata.getD 0 0)
  · rw [fwd_abi_guard_dirty_revert (idx := 0) (bound := 18446744073709551616) (by decide) (by decide) h0]; rfl
  · have h4 : 2 ^ 64 ≤ wordNormalize (before.calldata.getD 4 0) := hdirty.resolve_left h0
    rw [fwd_abi_guard_pass (idx := 0) (bound := 18446744073709551616) (by decide) (by decide)
      (show wordNormalize (before.calldata.getD 0 0) < 18446744073709551616 by omega)]
    rw [step_letVar (evalExpr_calldataload (evalExpr_literal_lt _ _ _ (by decide)))]
    rw [step_letVar (evalExpr_calldataload (evalExpr_literal_lt _ _ _ (by decide)))]
    rw [step_letVar (evalExpr_calldataload (evalExpr_literal_lt _ _ _ (by decide)))]
    rw [step_letVar (evalExpr_calldataload (evalExpr_literal_lt _ _ _ (by decide)))]
    rw [fwd_abi_guard_dirty_revert (idx := 4) (bound := 18446744073709551616) (by decide) (by decide) h4]; rfl

/-- Upper bounds for the 12 scalar fields of `Config calldata cfg` in `setConfig` (`escrowFn 21`):
    `(attesterSigner: addr, treasury: addr, protocolFeeBps: u16, qualityThreshold: u64,
      challengeWindowSecs: u32, disputeWindowSecs: u32, verificationTimeoutSecs: u32,
      challengeBondMultiplier: u8, bondSlashTreasuryBps: u16, minEscrowWei: u128,
      maxEscrowWei: u128, maxConcurrentClaims: u8)`. -/
def configFieldBounds : List Nat :=
  [2 ^ 160, 2 ^ 160, 2 ^ 16, 2 ^ 64, 2 ^ 32, 2 ^ 32, 2 ^ 32, 2 ^ 8, 2 ^ 16, 2 ^ 128, 2 ^ 128, 2 ^ 8]

private theorem step_cfg_guard_pass {oracle : DenoteOracle} {s : DenoteState}
    {idx bound : Nat} {rest : List Stmt}
    (hbase : lookupValue s.bindings "_verity_slice_tmp_0" = 4)
    (hoff : 32 * idx < 2 ^ 256) (hsum : 4 + 32 * idx < 2 ^ 256) (hbnd : bound < 2 ^ 256)
    (hclean : wordNormalize (s.world.calldata.getD idx 0) < bound) :
    execStmtList oracle escrowFields s
      (.ite (.lt (.calldataload (.add (.localVar "_verity_slice_tmp_0") (.literal (32 * idx))))
        (.literal bound)) [] [.revertEmpty] :: rest) =
      execStmtList oracle escrowFields s rest := by
  have hadd : evalExpr oracle escrowFields s
      (.add (.localVar "_verity_slice_tmp_0") (.literal (32 * idx))) = some (4 + 32 * idx) := by
    rw [evalExpr_add (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ hoff),
        hbase, uint256_add_val_of_lt hsum]
  have hc : evalExpr oracle escrowFields s
      (.lt (.calldataload (.add (.localVar "_verity_slice_tmp_0") (.literal (32 * idx)))) (.literal bound)) =
      some 1 := by
    rw [evalExpr_lt (evalExpr_calldataload hadd) (evalExpr_literal_lt _ _ _ hbnd),
        calldataloadWord_aligned]
    simp only [decide_eq_true hclean, boolWord, ↓reduceIte]
  exact fwd_ite_empty_then_true hc one_ne_zero

private theorem step_cfg_guard_dirty {oracle : DenoteOracle} {s : DenoteState}
    {idx bound : Nat} {rest : List Stmt}
    (hbase : lookupValue s.bindings "_verity_slice_tmp_0" = 4)
    (hoff : 32 * idx < 2 ^ 256) (hsum : 4 + 32 * idx < 2 ^ 256) (hbnd : bound < 2 ^ 256)
    (hdirty : bound ≤ wordNormalize (s.world.calldata.getD idx 0)) :
    execStmtList oracle escrowFields s
      (.ite (.lt (.calldataload (.add (.localVar "_verity_slice_tmp_0") (.literal (32 * idx))))
        (.literal bound)) [] [.revertEmpty] :: rest) =
      .revertWithData [] := by
  have hadd : evalExpr oracle escrowFields s
      (.add (.localVar "_verity_slice_tmp_0") (.literal (32 * idx))) = some (4 + 32 * idx) := by
    rw [evalExpr_add (evalExpr_localVar _ _ _ _) (evalExpr_literal_lt _ _ _ hoff),
        hbase, uint256_add_val_of_lt hsum]
  have hnotlt : ¬(wordNormalize (s.world.calldata.getD idx 0) < bound) := by omega
  have hc : evalExpr oracle escrowFields s
      (.lt (.calldataload (.add (.localVar "_verity_slice_tmp_0") (.literal (32 * idx)))) (.literal bound)) =
      some 0 := by
    rw [evalExpr_lt (evalExpr_calldataload hadd) (evalExpr_literal_lt _ _ _ hbnd),
        calldataloadWord_aligned]
    simp only [decide_eq_false hnotlt, boolWord, Bool.false_eq_true, ↓reduceIte]
  exact fwd_ite_revertEmpty_fail hc

/-- `setConfig(Config calldata cfg)` (`escrowFn 21`) dirty-bits guard when called by `owner`:
    solc 0.8.30 checks `onlyOwner` first (lines 1–2), then validates ALL 12 scalar struct
    fields at offsets `4 + 0 .. 4 + 352` BEFORE `_validateConfig` or any storage write.
    If ANY of the 12 `Config` calldata words carries dirty upper bits (`word_j ≥ bound_j`),
    `setConfig` deterministically reverts with empty revert data (`⟨false, [], beginTransaction before⟩`)! -/
theorem setConfig_owner_dirty_bits_reverts_empty (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (howner : before.sender.val = ownerAddr before)
    (hdirty : ∃ j : Fin 12,
      configFieldBounds.getD j.val 0 ≤ wordNormalize (before.calldata.getD j.val 0)) :
    executeBody oracle escrowFields before bindings (escrowFn 21).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨false, [], beginTransaction before⟩ := by
  have hpre : (escrowFn 21).body =
      [ .letVar "_verity_slice_tmp_0" (.literal 4),
        .letVar "_verity_slice_tmp_1" (.logicalNot (.eq (.bitAnd (.storage "_owner") (.literal addrMask))
          (.bitAnd .caller (.literal addrMask)))),
        .ite (.localVar "_verity_slice_tmp_1")
          [.letVar "_verity_slice_tmp_2" (.bitAnd .caller (.literal addrMask)),
           .requireError (.literal 0) "OwnableUnauthorizedAccount" [.localVar "_verity_slice_tmp_2"]] [],
        .letVar "_verity_slice_tmp_3" (.storage "_owner"),
        .ite (.lt (.calldataload (.add (.localVar "_verity_slice_tmp_0") (.literal 0))) (.literal 1461501637330902918203684832716283019655932542976)) [] [.revertEmpty],
        .ite (.lt (.calldataload (.add (.localVar "_verity_slice_tmp_0") (.literal 32))) (.literal 1461501637330902918203684832716283019655932542976)) [] [.revertEmpty],
        .ite (.lt (.calldataload (.add (.localVar "_verity_slice_tmp_0") (.literal 64))) (.literal 65536)) [] [.revertEmpty],
        .ite (.lt (.calldataload (.add (.localVar "_verity_slice_tmp_0") (.literal 96))) (.literal 18446744073709551616)) [] [.revertEmpty],
        .ite (.lt (.calldataload (.add (.localVar "_verity_slice_tmp_0") (.literal 128))) (.literal 4294967296)) [] [.revertEmpty],
        .ite (.lt (.calldataload (.add (.localVar "_verity_slice_tmp_0") (.literal 160))) (.literal 4294967296)) [] [.revertEmpty],
        .ite (.lt (.calldataload (.add (.localVar "_verity_slice_tmp_0") (.literal 192))) (.literal 4294967296)) [] [.revertEmpty],
        .ite (.lt (.calldataload (.add (.localVar "_verity_slice_tmp_0") (.literal 224))) (.literal 256)) [] [.revertEmpty],
        .ite (.lt (.calldataload (.add (.localVar "_verity_slice_tmp_0") (.literal 256))) (.literal 65536)) [] [.revertEmpty],
        .ite (.lt (.calldataload (.add (.localVar "_verity_slice_tmp_0") (.literal 288))) (.literal 340282366920938463463374607431768211456)) [] [.revertEmpty],
        .ite (.lt (.calldataload (.add (.localVar "_verity_slice_tmp_0") (.literal 320))) (.literal 340282366920938463463374607431768211456)) [] [.revertEmpty],
        .ite (.lt (.calldataload (.add (.localVar "_verity_slice_tmp_0") (.literal 352))) (.literal 256)) [] [.revertEmpty] ] ++
      (escrowFn 21).body.drop 16 := rfl
  rw [hpre, executeBody_eq_finishFrame]
  simp only [List.cons_append, List.nil_append]
  let s0 := initDenoteState (beginTransaction before) bindings byteCalls immutables
  change finishFrame (beginTransaction before) (execStmtList oracle escrowFields s0 _) = _
  rw [step_letVar (evalExpr_literal_lt oracle escrowFields s0 (n := 4) (by decide))]
  let s1 := { s0 with bindings := bindValue s0.bindings "_verity_slice_tmp_0" 4 }
  have ho_mask : (Uint256.and (Uint256.ofNat (ownerAddr before)) (Uint256.ofNat addrMask)).val =
      ownerAddr before := bitAnd_addrMask_eq (ownerAddr_lt before)
  have hev1 : evalExpr oracle escrowFields s1
      (.logicalNot (.eq (.bitAnd (.storage "_owner") (.literal addrMask))
        (.bitAnd .caller (.literal addrMask)))) = some 0 := by
    rw [evalExpr_logicalNot (evalExpr_eq
      (evalExpr_bitAnd (evalExpr_storage_owner oracle s1) (evalExpr_literal_lt _ _ _ (by decide)))
      (evalExpr_bitAnd (evalExpr_caller _ _ _) (evalExpr_literal_lt _ _ _ (by decide))))]
    change some (boolWord (decide (boolWord (decide (
      (Uint256.and (Uint256.ofNat (ownerAddr before)) (Uint256.ofNat addrMask)).val =
      (Uint256.and (Uint256.ofNat before.sender.val) (Uint256.ofNat addrMask)).val)) = 0))) = some 0
    simp only [howner, ho_mask, decide_true, boolWord]; rfl
  rw [step_letVar hev1]
  let s2 := { s1 with bindings := bindValue s1.bindings "_verity_slice_tmp_1" 0 }
  rw [fwd_ite_empty_else_false (s := s2) (by simp only [evalExpr_localVar, s2, lookup_bind_same'])]
  rw [step_letVar (evalExpr_storage_owner oracle s2)]
  let s3 := { s2 with bindings := bindValue s2.bindings "_verity_slice_tmp_3" (ownerAddr s2.world) }
  have hbase : lookupValue s3.bindings "_verity_slice_tmp_0" = 4 := by
    dsimp only [s3, s2, s1]
    rw [lookup_bind_other' _ _ _ _ (by decide), lookup_bind_other' _ _ _ _ (by decide), lookup_bind_same']
  have hcd3 : s3.world.calldata = before.calldata := rfl
  by_cases h0 : 1461501637330902918203684832716283019655932542976 ≤ wordNormalize (before.calldata.getD 0 0)
  · rw [step_cfg_guard_dirty (s := s3) (idx := 0) (bound := 1461501637330902918203684832716283019655932542976) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; exact h0)]; rfl
  rw [step_cfg_guard_pass (s := s3) (idx := 0) (bound := 1461501637330902918203684832716283019655932542976) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; omega)]
  by_cases h1 : 1461501637330902918203684832716283019655932542976 ≤ wordNormalize (before.calldata.getD 1 0)
  · rw [step_cfg_guard_dirty (s := s3) (idx := 1) (bound := 1461501637330902918203684832716283019655932542976) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; exact h1)]; rfl
  rw [step_cfg_guard_pass (s := s3) (idx := 1) (bound := 1461501637330902918203684832716283019655932542976) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; omega)]
  by_cases h2 : 65536 ≤ wordNormalize (before.calldata.getD 2 0)
  · rw [step_cfg_guard_dirty (s := s3) (idx := 2) (bound := 65536) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; exact h2)]; rfl
  rw [step_cfg_guard_pass (s := s3) (idx := 2) (bound := 65536) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; omega)]
  by_cases h3 : 18446744073709551616 ≤ wordNormalize (before.calldata.getD 3 0)
  · rw [step_cfg_guard_dirty (s := s3) (idx := 3) (bound := 18446744073709551616) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; exact h3)]; rfl
  rw [step_cfg_guard_pass (s := s3) (idx := 3) (bound := 18446744073709551616) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; omega)]
  by_cases h4 : 4294967296 ≤ wordNormalize (before.calldata.getD 4 0)
  · rw [step_cfg_guard_dirty (s := s3) (idx := 4) (bound := 4294967296) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; exact h4)]; rfl
  rw [step_cfg_guard_pass (s := s3) (idx := 4) (bound := 4294967296) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; omega)]
  by_cases h5 : 4294967296 ≤ wordNormalize (before.calldata.getD 5 0)
  · rw [step_cfg_guard_dirty (s := s3) (idx := 5) (bound := 4294967296) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; exact h5)]; rfl
  rw [step_cfg_guard_pass (s := s3) (idx := 5) (bound := 4294967296) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; omega)]
  by_cases h6 : 4294967296 ≤ wordNormalize (before.calldata.getD 6 0)
  · rw [step_cfg_guard_dirty (s := s3) (idx := 6) (bound := 4294967296) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; exact h6)]; rfl
  rw [step_cfg_guard_pass (s := s3) (idx := 6) (bound := 4294967296) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; omega)]
  by_cases h7 : 256 ≤ wordNormalize (before.calldata.getD 7 0)
  · rw [step_cfg_guard_dirty (s := s3) (idx := 7) (bound := 256) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; exact h7)]; rfl
  rw [step_cfg_guard_pass (s := s3) (idx := 7) (bound := 256) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; omega)]
  by_cases h8 : 65536 ≤ wordNormalize (before.calldata.getD 8 0)
  · rw [step_cfg_guard_dirty (s := s3) (idx := 8) (bound := 65536) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; exact h8)]; rfl
  rw [step_cfg_guard_pass (s := s3) (idx := 8) (bound := 65536) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; omega)]
  by_cases h9 : 340282366920938463463374607431768211456 ≤ wordNormalize (before.calldata.getD 9 0)
  · rw [step_cfg_guard_dirty (s := s3) (idx := 9) (bound := 340282366920938463463374607431768211456) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; exact h9)]; rfl
  rw [step_cfg_guard_pass (s := s3) (idx := 9) (bound := 340282366920938463463374607431768211456) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; omega)]
  by_cases h10 : 340282366920938463463374607431768211456 ≤ wordNormalize (before.calldata.getD 10 0)
  · rw [step_cfg_guard_dirty (s := s3) (idx := 10) (bound := 340282366920938463463374607431768211456) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; exact h10)]; rfl
  rw [step_cfg_guard_pass (s := s3) (idx := 10) (bound := 340282366920938463463374607431768211456) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; omega)]
  have h11 : 256 ≤ wordNormalize (before.calldata.getD 11 0) := by
    rcases hdirty with ⟨⟨j, hj⟩, hdj⟩
    have hj_cases : j = 0 ∨ j = 1 ∨ j = 2 ∨ j = 3 ∨ j = 4 ∨ j = 5 ∨
                    j = 6 ∨ j = 7 ∨ j = 8 ∨ j = 9 ∨ j = 10 ∨ j = 11 := by omega
    rcases hj_cases with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl
    · exact absurd hdj (by change ¬(2 ^ 160 ≤ _); omega)
    · exact absurd hdj (by change ¬(2 ^ 160 ≤ _); omega)
    · exact absurd hdj (by change ¬(2 ^ 16 ≤ _); omega)
    · exact absurd hdj (by change ¬(2 ^ 64 ≤ _); omega)
    · exact absurd hdj (by change ¬(2 ^ 32 ≤ _); omega)
    · exact absurd hdj (by change ¬(2 ^ 32 ≤ _); omega)
    · exact absurd hdj (by change ¬(2 ^ 32 ≤ _); omega)
    · exact absurd hdj (by change ¬(2 ^ 8 ≤ _); omega)
    · exact absurd hdj (by change ¬(2 ^ 16 ≤ _); omega)
    · exact absurd hdj (by change ¬(2 ^ 128 ≤ _); omega)
    · exact absurd hdj (by change ¬(2 ^ 128 ≤ _); omega)
    · exact hdj
  rw [step_cfg_guard_dirty (s := s3) (idx := 11) (bound := 256) hbase (by decide) (by decide) (by decide) (by rw [hcd3]; exact h11)]; rfl

/-- `setConfig(Config calldata cfg)` (`escrowFn 21`) UNCONDITIONAL dirty-bits revert for ANY
    caller (owner OR non-owner): non-owners revert with `OwnableUnauthorizedAccount` before
    reading calldata; owners revert with empty revert data at the dirty field check. In both
    cases `result.success = false` and `result.world = beginTransaction before`! -/
theorem setConfig_any_caller_dirty_bits_reverts (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hdirty : ∃ j : Fin 12,
      configFieldBounds.getD j.val 0 ≤ wordNormalize (before.calldata.getD j.val 0))
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 21).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  by_cases hown : before.sender.val = ownerAddr before
  · have h := setConfig_owner_dirty_bits_reverts_empty oracle before bindings hown hdirty
      (byteCalls := byteCalls) (immutables := immutables)
    rw [h, Except.ok.injEq] at hexec
    cases hexec; exact ⟨rfl, rfl⟩
  · exact setConfig_reverts_if_not_owner oracle before bindings result hown hexec

/-- Complete 51-function ABI classification: ALL 25 functions with narrow scalar inputs are
    covered by our dirty-bits revert theorems above (`16 head-u64 + 4 head-addr + withdrawFor +
    createTask + verifyTaskAttested + submitCommittedWork + setConfig`, where `resolveChallenge`,
    `reopenCooldownUntil`, and `workCommits` are included in the 16 head-u64 and ALSO proved for
    their 2nd scalar word, totaling 25 distinct guarded functions), and ALL 26 remaining functions
    take ONLY zero parameters or full 256-bit `bytes32` parameters (no narrow scalars exist!). -/
def isGuardedNarrowScalarFn (i : Nat) : Bool :=
  isHeadU64GuardedIdx i || isHeadAddrGuardedIdx i ||
  i == 21 || i == 22 || i == 27 || i == 30 || i == 47

def hasOnlyFullWidthOrNoParams (fn : FunctionSpec) : Bool :=
  fn.params.all (fun p => match p.ty with | .bytes32 | .uint256 => true | _ => false)

theorem shillbotEscrow_all_51_functions_abi_classification :
    (List.range 51).countP isGuardedNarrowScalarFn = 25 ∧
    (List.range 51).all (fun i =>
      if isGuardedNarrowScalarFn i then true
      else if h : i < shillbotEscrowModel.functions.length then
        hasOnlyFullWidthOrNoParams (shillbotEscrowModel.functions[i]'h)
      else false) = true := by decide

end ShillbotEscrowLiveness
