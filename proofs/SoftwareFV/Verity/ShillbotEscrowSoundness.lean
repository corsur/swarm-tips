/-
  ShillbotEscrowSoundness.lean — Formal verification of `ShillbotEscrow.sol`
  against its extracted Verity `CompilationModel` (`shillbotEscrowModel`).

  Policy v8 compliant: zero `sorry`, zero `admit`, zero custom axioms,
  zero `unsafe`/`opaque`/`native_decide`; imports restricted to Policy v8
  allowlist + local `ShillbotEscrow`.
-/

import ShillbotEscrow
import Compiler.CompilationModel
import Compiler.SolidityImport.EntryPointInvariants
import Compiler.SolidityImport.Transactions
import Compiler.SolidityImport.Access
import Compiler.SolidityImport.Coverage
import Mathlib.Algebra.BigOperators.Group.Finset.Basic
import Mathlib.Data.Fintype.BigOperators

namespace ShillbotEscrowSoundness

open Compiler.CompilationModel
open Compiler.CompilationModel.Denote
open Compiler.CompilationModel.SolidityImport
open Compiler.CompilationModel.SolidityImport.Transactions
open Verity.Core

/-! =========================================================================
    SECTION 1: Storage Layout, Structural Soundness & Slot Disjointness
    ========================================================================= -/

/-- Canonical raw ERC-7201 OpenZeppelin `ReentrancyGuard` storage slot used by
    `withdraw` and `withdrawFor`. -/
def rawReentrancyLockSlot : Nat :=
  70319816728846589445362000750570655803700195216363692647688146666176345628416

/-- 160-bit address mask (`2^160 - 1`). -/
def addrMask : Nat := 1461501637330902918203684832716283019655932542975

/-- 128-bit mask (`2^128 - 1`). -/
def u128Mask : Nat := 340282366920938463463374607431768211455

/-- 64-bit mask (`2^64 - 1`). -/
def u64Mask : Nat := 18446744073709551615

/-- Canonical effective field list of `shillbotEscrowModel`. -/
abbrev escrowFields : List Field := effectiveFields shillbotEscrowModel

theorem shillbotEscrow_model_name :
    shillbotEscrowModel.name = "ShillbotEscrow" := rfl

theorem shillbotEscrow_effectiveFields_eq :
    escrowFields = shillbotEscrowModel.fields := rfl

theorem shillbotEscrow_function_count :
    shillbotEscrowModel.functions.length = 51 := rfl

theorem shillbotEscrow_field_count :
    shillbotEscrowModel.fields.length = 26 := rfl

/-- Zero write-slot or packed-bit-range conflicts across all 26 storage fields
    (`_owner`, `_pendingOwner`, `withdrawable`, `_authorizedSigner`, `_paused`,
    `_tasks`, `nextTaskId`, `usedAttestations`, `rejectedArtifacts`, config slots,
    claim/cooldown/commit mappings, and `_verity_raw_storage`). -/
theorem shillbotEscrow_no_write_slot_conflict :
    firstFieldWriteSlotConflict shillbotEscrowModel.fields = none := by
  decide

/-- Every packed scalar field has a valid `(offset, width)` within 256 bits. -/
theorem shillbotEscrow_valid_packed_bits :
    firstInvalidPackedBits shillbotEscrowModel.fields = none := by
  decide

/-- No mapping field carries an illegal field-level `packedBits` annotation. -/
theorem shillbotEscrow_no_mapping_packed_bits :
    firstMappingPackedBits shillbotEscrowModel.fields = none := by
  decide

/-- Every `mappingStruct` / `mappingStruct2` field (including all 26 packed
    members of `_tasks` across word offsets 0..11 and `workCommits`) has valid,
    non-overlapping bit ranges and unique member names. -/
theorem shillbotEscrow_valid_struct_fields :
    firstInvalidStructField shillbotEscrowModel.fields = .ok () := by
  decide

/-- All field names in `shillbotEscrowModel` are pairwise distinct. -/
theorem shillbotEscrow_no_duplicate_field_names :
    firstDuplicateName (shillbotEscrowModel.fields.map (·.name)) = none := by
  decide

/-- All function names in `shillbotEscrowModel` are pairwise distinct. -/
theorem shillbotEscrow_no_duplicate_function_names :
    firstDuplicateName (shillbotEscrowModel.functions.map (·.name)) = none := by
  decide

/-- All functions in `shillbotEscrowModel` are external/public (`isInternal = false`). -/
theorem shillbotEscrow_all_functions_public :
    shillbotEscrowModel.functions.all (fun fn => fn.isInternal == false) = true := by
  decide

/-- All 26 fields are persistent (non-transient). -/
theorem shillbotEscrow_all_fields_persistent :
    shillbotEscrowModel.fields.all (fun f => f.isTransient == false) = true := by
  decide

/-! ### Physical Storage Slot Addressing & Collision-Freeness -/

/-- Scalar physical slots used by `ShillbotEscrow`, including the ERC-7201
    reentrancy lock slot. -/
def isScalarSlot (s : Nat) : Prop :=
  s = 0 ∨ s = 1 ∨ s = 3 ∨ s = 5 ∨ s = 8 ∨ s = 9 ∨ s = 10 ∨ s = rawReentrancyLockSlot

/-- Physical slot of `withdrawable[addr]` (base slot 2, word offset 0). -/
def withdrawableSlot (oracle : DenoteOracle) (addr : Nat) : Nat :=
  wordNormalize (oracle.mappingSlot 2 addr)

/-- Physical slot of `_tasks[taskId]` at struct `wordOffset` (base slot 4). -/
def taskSlot (oracle : DenoteOracle) (taskId wordOffset : Nat) : Nat :=
  wordNormalize (oracle.mappingSlot 4 taskId + wordOffset)

/-- Non-financial 1-key mapping base slots:
    6 (`usedAttestations`), 11 (`workerLastStrikeAt`),
    12 (`workerActiveClaims`), 13 (`taskClaimedAt`). -/
def isAuxMap1Base (b : Nat) : Prop :=
  b = 6 ∨ b = 11 ∨ b = 12 ∨ b = 13

/-- Non-financial 2-key mapping base slots:
    7 (`rejectedArtifacts`), 14 (`reopenCooldownUntil`), 15 (`workCommits`). -/
def isAuxMap2Base (b : Nat) : Prop :=
  b = 7 ∨ b = 14 ∨ b = 15

/-- Standard Keccak-256 storage-slot separation assumption for `ShillbotEscrow`:
    the physical slots of `withdrawable` (base 2), `_tasks` (base 4, 12 struct
    words), scalar slots `{0,1,3,5,8,9,10,lock}`, and auxiliary mappings
    `{6,7,11,12,13,14,15}` do not collide modulo `2^256`. -/
structure NoSlotCollision (oracle : DenoteOracle) : Prop where
  withdrawable_inj :
    ∀ a1 a2, withdrawableSlot oracle a1 = withdrawableSlot oracle a2 →
      a1 % 2 ^ 160 = a2 % 2 ^ 160
  task_inj :
    ∀ id1 id2 off1 off2, off1 < 12 → off2 < 12 →
      taskSlot oracle id1 off1 = taskSlot oracle id2 off2 →
      id1 % 2 ^ 64 = id2 % 2 ^ 64 ∧ off1 = off2
  withdrawable_ne_task :
    ∀ a id off, off < 12 → withdrawableSlot oracle a ≠ taskSlot oracle id off
  scalar_ne_withdrawable :
    ∀ s a, isScalarSlot s → s ≠ withdrawableSlot oracle a
  scalar_ne_task :
    ∀ s id off, isScalarSlot s → off < 12 → s ≠ taskSlot oracle id off
  aux1_ne_withdrawable :
    ∀ b k a, isAuxMap1Base b →
      wordNormalize (oracle.mappingSlot b k) ≠ withdrawableSlot oracle a
  aux1_ne_task :
    ∀ b k id off, isAuxMap1Base b → off < 12 →
      wordNormalize (oracle.mappingSlot b k) ≠ taskSlot oracle id off
  aux1_ne_scalar :
    ∀ b k s, isAuxMap1Base b → isScalarSlot s →
      wordNormalize (oracle.mappingSlot b k) ≠ s
  aux2_ne_withdrawable :
    ∀ b k1 k2 off a, isAuxMap2Base b → off < 2 →
      wordNormalize (oracle.mappingSlot (oracle.mappingSlot b k1) k2 + off) ≠
        withdrawableSlot oracle a
  aux2_ne_task :
    ∀ b k1 k2 off id toff, isAuxMap2Base b → off < 2 → toff < 12 →
      wordNormalize (oracle.mappingSlot (oracle.mappingSlot b k1) k2 + off) ≠
        taskSlot oracle id toff
  aux2_ne_scalar :
    ∀ b k1 k2 off s, isAuxMap2Base b → off < 2 → isScalarSlot s →
      wordNormalize (oracle.mappingSlot (oracle.mappingSlot b k1) k2 + off) ≠ s

private theorem rawReentrancyLockSlot_gt : 2 ^ 203 < rawReentrancyLockSlot := by decide

/-- Constructive proof that `NoSlotCollision` is non-vacuous (satisfiable by an
    explicit injective partition of `[0, 2^256)` with zero axioms). -/
theorem noSlotCollision_satisfiable : ∃ oracle : DenoteOracle, NoSlotCollision oracle := by
  let oracle : DenoteOracle :=
    { mappingSlot := fun base key =>
        if base = 2 then 2 ^ 200 + key % 2 ^ 160
        else if base = 4 then 2 ^ 201 + 16 * (key % 2 ^ 64)
        else 2 ^ 202
      keccakMemorySlice := fun _ _ _ => 0 }
  have hlock := rawReentrancyLockSlot_gt
  have hnorm_w : ∀ a, withdrawableSlot oracle a = 2 ^ 200 + a % 2 ^ 160 := by
    intro a
    have hm : a % 2 ^ 160 < 2 ^ 160 := Nat.mod_lt _ (by decide)
    have hlt : 2 ^ 200 + a % 2 ^ 160 < 2 ^ 256 := by omega
    simp only [withdrawableSlot, wordNormalize, Uint256.val_ofNat, Uint256.modulus,
      UINT256_MODULUS, oracle, ↓reduceIte, Nat.mod_eq_of_lt hlt]
  have hnorm_t : ∀ id off, off < 12 →
      taskSlot oracle id off = 2 ^ 201 + 16 * (id % 2 ^ 64) + off := by
    intro id off hoff
    have hm : id % 2 ^ 64 < 2 ^ 64 := Nat.mod_lt _ (by decide)
    have hlt : 2 ^ 201 + 16 * (id % 2 ^ 64) + off < 2 ^ 256 := by omega
    have h42 : (4 : Nat) ≠ 2 := by decide
    simp only [taskSlot, wordNormalize, Uint256.val_ofNat, Uint256.modulus,
      UINT256_MODULUS, oracle, h42, ↓reduceIte, Nat.mod_eq_of_lt hlt]
  have hnorm_aux1 : ∀ b k, isAuxMap1Base b →
      wordNormalize (oracle.mappingSlot b k) = 2 ^ 202 := by
    intro b k hb
    have hne2 : b ≠ 2 := by rcases hb with rfl | rfl | rfl | rfl <;> decide
    have hne4 : b ≠ 4 := by rcases hb with rfl | rfl | rfl | rfl <;> decide
    have hlt : 2 ^ 202 < 2 ^ 256 := by decide
    simp only [wordNormalize, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
      oracle, hne2, hne4, ↓reduceIte, Nat.mod_eq_of_lt hlt]
  have hnorm_aux2 : ∀ b k1 k2 off, isAuxMap2Base b → off < 2 →
      wordNormalize (oracle.mappingSlot (oracle.mappingSlot b k1) k2 + off) = 2 ^ 202 + off := by
    intro b k1 k2 off hb hoff
    have hne2 : b ≠ 2 := by rcases hb with rfl | rfl | rfl <;> decide
    have hne4 : b ≠ 4 := by rcases hb with rfl | rfl | rfl <;> decide
    have h202_ne2 : (2 ^ 202 : Nat) ≠ 2 := by decide
    have h202_ne4 : (2 ^ 202 : Nat) ≠ 4 := by decide
    have hlt : 2 ^ 202 + off < 2 ^ 256 := by omega
    simp only [wordNormalize, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
      oracle, hne2, hne4, h202_ne2, h202_ne4, ↓reduceIte, Nat.mod_eq_of_lt hlt]
  refine ⟨oracle, ?_⟩
  refine
    { withdrawable_inj := fun a1 a2 heq => by
        rw [hnorm_w a1, hnorm_w a2] at heq; omega
      task_inj := fun id1 id2 o1 o2 ho1 ho2 heq => by
        rw [hnorm_t id1 o1 ho1, hnorm_t id2 o2 ho2] at heq
        constructor <;> omega
      withdrawable_ne_task := fun a id off hoff heq => by
        have hm1 : a % 2 ^ 160 < 2 ^ 160 := Nat.mod_lt _ (by decide)
        rw [hnorm_w a, hnorm_t id off hoff] at heq; omega
      scalar_ne_withdrawable := fun s a hs heq => by
        have hm : a % 2 ^ 160 < 2 ^ 160 := Nat.mod_lt _ (by decide)
        rw [hnorm_w a] at heq
        rcases hs with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;> omega
      scalar_ne_task := fun s id off hs hoff heq => by
        have hm : id % 2 ^ 64 < 2 ^ 64 := Nat.mod_lt _ (by decide)
        rw [hnorm_t id off hoff] at heq
        rcases hs with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;> omega
      aux1_ne_withdrawable := fun b k a hb heq => by
        have hm : a % 2 ^ 160 < 2 ^ 160 := Nat.mod_lt _ (by decide)
        rw [hnorm_aux1 b k hb, hnorm_w a] at heq; omega
      aux1_ne_task := fun b k id off hb hoff heq => by
        have hm : id % 2 ^ 64 < 2 ^ 64 := Nat.mod_lt _ (by decide)
        rw [hnorm_aux1 b k hb, hnorm_t id off hoff] at heq; omega
      aux1_ne_scalar := fun b k s hb hs heq => by
        rw [hnorm_aux1 b k hb] at heq
        rcases hs with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;> omega
      aux2_ne_withdrawable := fun b k1 k2 off a hb hoff heq => by
        have hm : a % 2 ^ 160 < 2 ^ 160 := Nat.mod_lt _ (by decide)
        rw [hnorm_aux2 b k1 k2 off hb hoff, hnorm_w a] at heq; omega
      aux2_ne_task := fun b k1 k2 off id toff hb hoff htoff heq => by
        have hm : id % 2 ^ 64 < 2 ^ 64 := Nat.mod_lt _ (by decide)
        rw [hnorm_aux2 b k1 k2 off hb hoff, hnorm_t id toff htoff] at heq; omega
      aux2_ne_scalar := fun b k1 k2 off s hb hoff hs heq => by
        rw [hnorm_aux2 b k1 k2 off hb hoff] at heq
        rcases hs with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;> omega }

/-! =========================================================================
    SECTION 2: Revert Atomicity, Packed-Bit Framing & Semantic Accessors
    ========================================================================= -/

/-- Revert atomicity for every function of `shillbotEscrowModel`: any reverting
    `executeBody` frame rolls back persistent world state (all physical storage
    slots and `selfBalance`) identically to the pre-call world. -/
theorem shillbotEscrow_revert_atomicity (oracle : DenoteOracle)
    (fn : FunctionSpec) (_hfn : fn ∈ shillbotEscrowModel.functions)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hexec : executeBody oracle escrowFields before bindings fn.body shillbotEscrowModel.errors
      (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hfail : result.success = false) :
    result.world = beginTransaction before ∧
    (∀ slot : Nat, result.world.storage slot = before.storage slot) ∧
    result.world.selfBalance = before.selfBalance := by
  have hw := executeBody_failed_world oracle escrowFields before bindings fn.body
    shillbotEscrowModel.errors result hexec hfail
  refine ⟨hw, ?_, ?_⟩
  · intro slot; rw [hw]; rfl
  · rw [hw]; rfl

/-! ### Bit-level Packed Word Read/Write Laws -/

/-- Read a packed bitfield `p` from a 256-bit word `w`, matching `Denote.evalExpr`. -/
def readPacked (w : Nat) (p : PackedBits) : Nat :=
  (Uint256.and (Uint256.shr p.offset w) (Denote.packedMaskNat p)).val

theorem readPacked_lt (w : Nat) (p : PackedBits) :
    readPacked w p < 2 ^ p.width := by
  unfold readPacked
  have hle : (Uint256.and (Uint256.shr p.offset w) (Denote.packedMaskNat p)).val ≤
      Denote.packedMaskNat p :=
    Nat.le_trans (Nat.mod_le _ _) (Nat.le_trans Nat.and_le_right (Nat.mod_le _ _))
  have hlt : (Uint256.and (Uint256.shr p.offset w) (Denote.packedMaskNat p)).val < 2 ^ 256 :=
    (Uint256.and _ _).isLt
  generalize (Uint256.and (Uint256.shr p.offset w) (Denote.packedMaskNat p)).val = v at hle hlt ⊢
  unfold Denote.packedMaskNat at hle
  split at hle
  · exact Nat.lt_of_lt_of_le hlt (Nat.pow_le_pow_right (by decide) (by omega))
  · have hpos : 0 < 2 ^ p.width := Nat.pow_pos (by decide)
    omega

private theorem testBit_uint256_not (a : Uint256) (i : Nat) (hi : i < 256) :
    (Uint256.not a).val.testBit i = !a.val.testBit i := by
  have ha : a.val < 2 ^ 256 := a.isLt
  have hsub : 2 ^ 256 - 1 - a.val < 2 ^ 256 := by omega
  have hnot : (Uint256.not a).val = 2 ^ 256 - 1 - a.val := by
    simp only [Uint256.not, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, MAX_UINT256]
    exact Nat.mod_eq_of_lt hsub
  rw [hnot]
  have hbv : (~~~ BitVec.ofNat 256 a.val).toNat = 2 ^ 256 - 1 - a.val := by
    rw [BitVec.toNat_not, BitVec.toNat_ofNat, Nat.mod_eq_of_lt ha]
  rw [← hbv]
  show (~~~ BitVec.ofNat 256 a.val).getLsbD i = !a.val.testBit i
  rw [BitVec.getLsbD_not, decide_eq_true hi, Bool.true_and,
      BitVec.getLsbD_ofNat, decide_eq_true hi, Bool.true_and]

private theorem testBit_packedMaskNat (p : PackedBits) (hp : p.width ≤ 256) (i : Nat) :
    (Denote.packedMaskNat p).testBit i = decide (i < p.width) := by
  unfold Denote.packedMaskNat
  split
  · have hw : p.width = 256 := by omega
    rw [hw]
    change (2 ^ 256 - 1).testBit i = decide (i < 256)
    exact Nat.testBit_two_pow_sub_one 256 i
  · exact Nat.testBit_two_pow_sub_one p.width i

private theorem packedMaskNat_lt (p : PackedBits) (hp : p.width ≤ 256) :
    Denote.packedMaskNat p < 2 ^ 256 := by
  unfold Denote.packedMaskNat
  split
  · change 2 ^ 256 - 1 < 2 ^ 256; decide
  · have : 2 ^ p.width ≤ 2 ^ 256 := Nat.pow_le_pow_right (by decide) hp
    have : 0 < 2 ^ p.width := Nat.pow_pos (by decide)
    omega

private theorem testBit_packedWordWrite (cur val : Nat) (p : PackedBits)
    (hp : p.offset + p.width ≤ 256) (i : Nat) (hi : i < 256) :
    (packedWordWrite cur val p).testBit i =
      if p.offset ≤ i ∧ i < p.offset + p.width then
        val.testBit (i - p.offset)
      else
        cur.testBit i := by
  have hw : p.width ≤ 256 := by omega
  have hmask_lt : Denote.packedMaskNat p < 2 ^ 256 := packedMaskNat_lt p hw
  have hshift_lt : Denote.packedMaskNat p * 2 ^ p.offset < 2 ^ 256 := by
    have h1 : Denote.packedMaskNat p < 2 ^ p.width := by
      unfold Denote.packedMaskNat
      split
      · have : p.width = 256 := by omega
        rw [this]; change 2 ^ 256 - 1 < 2 ^ 256; decide
      · have : 0 < 2 ^ p.width := Nat.pow_pos (by decide); omega
    calc Denote.packedMaskNat p * 2 ^ p.offset
        < 2 ^ p.width * 2 ^ p.offset := Nat.mul_lt_mul_of_pos_right h1 (Nat.pow_pos (by decide))
      _ = 2 ^ (p.width + p.offset) := (Nat.pow_add 2 p.width p.offset).symm
      _ ≤ 2 ^ 256 := Nat.pow_le_pow_right (by decide) (by omega)
  have hshift_mod : (Uint256.ofNat (Denote.packedMaskNat p * 2 ^ p.offset)).val =
      Denote.packedMaskNat p * 2 ^ p.offset :=
    Nat.mod_eq_of_lt hshift_lt
  have hnot_bit :
      (Uint256.not (Uint256.ofNat (Denote.packedMaskNat p * 2 ^ p.offset))).val.testBit i =
      !(decide (p.offset ≤ i) && decide (i < p.offset + p.width)) := by
    rw [testBit_uint256_not _ i hi, hshift_mod,
        ← Nat.shiftLeft_eq, Nat.testBit_shiftLeft]
    by_cases hge : p.offset ≤ i
    · rw [decide_eq_true hge, Bool.true_and, testBit_packedMaskNat p hw]
      have : (i - p.offset < p.width) ↔ (i < p.offset + p.width) := by omega
      simp [this]
    · simp [hge]
  have hshl_bit :
      ((Nat.land (val % 2 ^ 256) (Denote.packedMaskNat p % 2 ^ 256) % 2 ^ 256) <<<
        (p.offset % 2 ^ 256)).testBit i =
      (decide (p.offset ≤ i) && decide (i < p.offset + p.width) && val.testBit (i - p.offset)) := by
    rw [Nat.mod_eq_of_lt (show p.offset < 2 ^ 256 by omega),
        Nat.testBit_shiftLeft]
    by_cases hge : p.offset ≤ i
    · have hsub_lt : i - p.offset < 256 := by omega
      rw [decide_eq_true hge, Bool.true_and,
          Nat.testBit_mod_two_pow, decide_eq_true hsub_lt, Bool.true_and,
          Nat.land_eq, Nat.testBit_and,
          Nat.testBit_mod_two_pow, decide_eq_true hsub_lt, Bool.true_and,
          Nat.mod_eq_of_lt hmask_lt, testBit_packedMaskNat p hw]
      have : (i - p.offset < p.width) ↔ (i < p.offset + p.width) := by omega
      by_cases hlt : i < p.offset + p.width
      · have hlt' : i - p.offset < p.width := this.mpr hlt
        simp [hlt, hlt']
      · have hlt' : ¬(i - p.offset < p.width) := fun h => hlt (this.mp h)
        simp [hlt, hlt']
    · simp [hge]
  have hclr_bit :
      (Uint256.and (Uint256.ofNat cur)
        (Uint256.not (Uint256.ofNat (Denote.packedMaskNat p * 2 ^ p.offset)))).val.testBit i =
      (cur.testBit i && !(decide (p.offset ≤ i) && decide (i < p.offset + p.width))) := by
    simp only [Uint256.and, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
    rw [Nat.testBit_mod_two_pow, decide_eq_true hi, Bool.true_and,
        Nat.land_eq, Nat.testBit_and,
        Nat.testBit_mod_two_pow, decide_eq_true hi, Bool.true_and, hnot_bit]
  have hval_bit :
      (Uint256.shl (Uint256.ofNat p.offset)
        (Uint256.and (Uint256.ofNat val) (Uint256.ofNat (Denote.packedMaskNat p)))).val.testBit i =
      (decide (p.offset ≤ i) && decide (i < p.offset + p.width) && val.testBit (i - p.offset)) := by
    simp only [Uint256.shl, Uint256.and, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
    rw [Nat.testBit_mod_two_pow, decide_eq_true hi, Bool.true_and, hshl_bit]
  have hmain : (packedWordWrite cur val p).testBit i =
      ((Uint256.and (Uint256.ofNat cur)
          (Uint256.not (Uint256.ofNat (Denote.packedMaskNat p * 2 ^ p.offset)))).val.testBit i ||
       (Uint256.shl (Uint256.ofNat p.offset)
          (Uint256.and (Uint256.ofNat val) (Uint256.ofNat (Denote.packedMaskNat p)))).val.testBit i) := by
    unfold packedWordWrite
    simp only [Uint256.or, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
    rw [Nat.testBit_mod_two_pow, decide_eq_true hi, Bool.true_and, Nat.lor_eq, Nat.testBit_or]
  rw [hmain, hclr_bit, hval_bit]
  by_cases h1 : p.offset ≤ i <;> by_cases h2 : i < p.offset + p.width <;> simp [h1, h2]

/-- Reading back the same packed bitfield after `packedWordWrite` returns `val % 2 ^ p.width`. -/
theorem readPacked_packedWordWrite_same (cur val : Nat) (p : PackedBits)
    (hp : p.offset + p.width ≤ 256) :
    readPacked (packedWordWrite cur val p) p = val % 2 ^ p.width := by
  have hw : p.width ≤ 256 := by omega
  have hmask_lt : Denote.packedMaskNat p < 2 ^ 256 := packedMaskNat_lt p hw
  apply Nat.eq_of_testBit_eq
  intro j
  rw [Nat.testBit_mod_two_pow]
  unfold readPacked
  simp only [Uint256.and, Uint256.shr, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
  rw [Nat.mod_eq_of_lt hmask_lt, Nat.mod_eq_of_lt (show p.offset < 2 ^ 256 by omega)]
  by_cases hj : j < p.width
  · have hj256 : j < 256 := by omega
    have hjo : p.offset + j < 256 := by omega
    rw [decide_eq_true hj, Bool.true_and,
        Nat.testBit_mod_two_pow, decide_eq_true hj256, Bool.true_and,
        Nat.land_eq, Nat.testBit_and, testBit_packedMaskNat p hw,
        decide_eq_true hj, Bool.and_true,
        Nat.testBit_mod_two_pow, decide_eq_true hj256, Bool.true_and,
        Nat.testBit_shiftRight,
        Nat.testBit_mod_two_pow, decide_eq_true hjo, Bool.true_and,
        testBit_packedWordWrite cur val p hp (p.offset + j) hjo]
    have hrange : p.offset ≤ p.offset + j ∧ p.offset + j < p.offset + p.width := by omega
    simp [hrange]
  · rw [decide_eq_false hj, Bool.false_and]
    by_cases hj256 : j < 256
    · rw [Nat.testBit_mod_two_pow, decide_eq_true hj256, Bool.true_and,
          Nat.land_eq, Nat.testBit_and, testBit_packedMaskNat p hw,
          decide_eq_false hj, Bool.and_false]
    · rw [Nat.testBit_mod_two_pow, decide_eq_false hj256, Bool.false_and]

/-- Writing packed bitfield `p1` preserves any disjoint packed bitfield `p2` in the same word. -/
theorem readPacked_packedWordWrite_disjoint (cur val : Nat) (p1 p2 : PackedBits)
    (hp1 : p1.offset + p1.width ≤ 256) (hp2 : p2.offset + p2.width ≤ 256)
    (hdisj : p1.offset + p1.width ≤ p2.offset ∨ p2.offset + p2.width ≤ p1.offset) :
    readPacked (packedWordWrite cur val p1) p2 = readPacked cur p2 := by
  have hw2 : p2.width ≤ 256 := by omega
  have hmask2_lt : Denote.packedMaskNat p2 < 2 ^ 256 := packedMaskNat_lt p2 hw2
  apply Nat.eq_of_testBit_eq
  intro j
  unfold readPacked
  simp only [Uint256.and, Uint256.shr, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
  rw [Nat.mod_eq_of_lt hmask2_lt, Nat.mod_eq_of_lt (show p2.offset < 2 ^ 256 by omega)]
  by_cases hj : j < p2.width
  · have hj256 : j < 256 := by omega
    have hjo : p2.offset + j < 256 := by omega
    rw [Nat.testBit_mod_two_pow, decide_eq_true hj256, Bool.true_and,
        Nat.testBit_mod_two_pow, decide_eq_true hj256, Bool.true_and,
        Nat.land_eq, Nat.land_eq, Nat.testBit_and, Nat.testBit_and,
        testBit_packedMaskNat p2 hw2, decide_eq_true hj, Bool.and_true, Bool.and_true,
        Nat.testBit_mod_two_pow, decide_eq_true hj256, Bool.true_and,
        Nat.testBit_mod_two_pow, decide_eq_true hj256, Bool.true_and,
        Nat.testBit_shiftRight, Nat.testBit_shiftRight,
        Nat.testBit_mod_two_pow, decide_eq_true hjo, Bool.true_and,
        Nat.testBit_mod_two_pow, decide_eq_true hjo, Bool.true_and,
        testBit_packedWordWrite cur val p1 hp1 (p2.offset + j) hjo]
    have hnot : ¬(p1.offset ≤ p2.offset + j ∧ p2.offset + j < p1.offset + p1.width) := by omega
    simp [hnot]
  · by_cases hj256 : j < 256
    · rw [Nat.testBit_mod_two_pow, decide_eq_true hj256, Bool.true_and,
          Nat.testBit_mod_two_pow, decide_eq_true hj256, Bool.true_and,
          Nat.land_eq, Nat.land_eq, Nat.testBit_and, Nat.testBit_and,
          testBit_packedMaskNat p2 hw2, decide_eq_false hj, Bool.and_false, Bool.and_false]
    · rw [Nat.testBit_mod_two_pow, decide_eq_false hj256, Bool.false_and,
          Nat.testBit_mod_two_pow, decide_eq_false hj256, Bool.false_and]

/-! ### Semantic State Accessors for `ShillbotEscrow` -/

def ownerAddr (world : Verity.ContractState) : Nat :=
  readPacked (world.storage 0).val { offset := 0, width := 160 }

def pendingOwnerAddr (world : Verity.ContractState) : Nat :=
  readPacked (world.storage 1).val { offset := 0, width := 160 }

def pausedVal (world : Verity.ContractState) : Nat :=
  readPacked (world.storage 3).val { offset := 0, width := 8 }

def authorizedSignerAddr (world : Verity.ContractState) : Nat :=
  readPacked (world.storage 3).val { offset := 8, width := 160 }

def nextTaskIdVal (world : Verity.ContractState) : Nat :=
  readPacked (world.storage 5).val { offset := 0, width := 64 }

def treasuryAddr (world : Verity.ContractState) : Nat :=
  readPacked (world.storage 8).val { offset := 0, width := 160 }

def maxEscrowVal (world : Verity.ContractState) : Nat :=
  readPacked (world.storage 10).val { offset := 0, width := 128 }

def reentrancyLockVal (world : Verity.ContractState) : Nat :=
  (world.storage rawReentrancyLockSlot).val

def withdrawableVal (oracle : DenoteOracle) (world : Verity.ContractState) (addr : Nat) : Nat :=
  (world.storage (withdrawableSlot oracle addr)).val

def taskClient (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (taskSlot oracle id 0)).val { offset := 0, width := 160 }

def taskWorker (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (taskSlot oracle id 1)).val { offset := 0, width := 160 }

def taskState (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (taskSlot oracle id 1)).val { offset := 160, width := 8 }

def taskVerificationKind (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (taskSlot oracle id 1)).val { offset := 168, width := 8 }

def taskRequiresApproval (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (taskSlot oracle id 1)).val { offset := 176, width := 8 }

def taskEscrow (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (taskSlot oracle id 2)).val { offset := 0, width := 128 }

def taskDeadline (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (taskSlot oracle id 7)).val { offset := 0, width := 64 }

def taskChallengeDeadline (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (taskSlot oracle id 7)).val { offset := 192, width := 64 }

def taskResolutionDeadline (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (taskSlot oracle id 8)).val { offset := 0, width := 64 }

def taskPayment (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (taskSlot oracle id 9)).val { offset := 0, width := 128 }

def taskFee (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (taskSlot oracle id 9)).val { offset := 128, width := 128 }

def taskChallenger (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (taskSlot oracle id 10)).val { offset := 0, width := 160 }

def taskBond (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (taskSlot oracle id 11)).val { offset := 0, width := 128 }

theorem nextTaskIdVal_lt (world : Verity.ContractState) : nextTaskIdVal world < 2 ^ 64 :=
  readPacked_lt _ _

theorem ownerAddr_lt (world : Verity.ContractState) : ownerAddr world < 2 ^ 160 :=
  readPacked_lt _ _

theorem pendingOwnerAddr_lt (world : Verity.ContractState) : pendingOwnerAddr world < 2 ^ 160 :=
  readPacked_lt _ _

theorem authorizedSignerAddr_lt (world : Verity.ContractState) :
    authorizedSignerAddr world < 2 ^ 160 :=
  readPacked_lt _ _

theorem taskClient_lt (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) :
    taskClient oracle world id < 2 ^ 160 :=
  readPacked_lt _ _

theorem taskEscrow_lt (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) :
    taskEscrow oracle world id < 2 ^ 128 :=
  readPacked_lt _ _

theorem taskBond_lt (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) :
    taskBond oracle world id < 2 ^ 128 :=
  readPacked_lt _ _

theorem taskState_lt (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) :
    taskState oracle world id < 2 ^ 8 :=
  readPacked_lt _ _

theorem taskVerificationKind_lt (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) :
    taskVerificationKind oracle world id < 2 ^ 8 :=
  readPacked_lt _ _

theorem taskRequiresApproval_lt (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) :
    taskRequiresApproval oracle world id < 2 ^ 8 :=
  readPacked_lt _ _

/-! ### Solvency-Relevant World Equivalence & Inert-Statement Reflection Engine -/

/-- Two worlds agree on every state component that enters the global ETH
    solvency invariant (`selfBalance`, `nextTaskId`, `withdrawable[a]` for all
    160-bit addresses, and `_tasks[id].{client, state, escrowWei, bondWei}`
    for all 64-bit task IDs). -/
structure SolvencyStateEq (oracle : DenoteOracle) (w1 w2 : Verity.ContractState) : Prop where
  selfBalance_eq : w1.selfBalance = w2.selfBalance
  nextTaskId_eq : nextTaskIdVal w1 = nextTaskIdVal w2
  withdrawable_eq : ∀ a, a < 2 ^ 160 → withdrawableVal oracle w1 a = withdrawableVal oracle w2 a
  client_eq : ∀ id, id < 2 ^ 64 → taskClient oracle w1 id = taskClient oracle w2 id
  state_eq : ∀ id, id < 2 ^ 64 → taskState oracle w1 id = taskState oracle w2 id
  escrow_eq : ∀ id, id < 2 ^ 64 → taskEscrow oracle w1 id = taskEscrow oracle w2 id
  bond_eq : ∀ id, id < 2 ^ 64 → taskBond oracle w1 id = taskBond oracle w2 id

theorem SolvencyStateEq.refl (oracle : DenoteOracle) (w : Verity.ContractState) :
    SolvencyStateEq oracle w w :=
  ⟨rfl, rfl, fun _ _ => rfl, fun _ _ => rfl, fun _ _ => rfl, fun _ _ => rfl, fun _ _ => rfl⟩

theorem SolvencyStateEq.trans {oracle : DenoteOracle} {w1 w2 w3 : Verity.ContractState}
    (h12 : SolvencyStateEq oracle w1 w2) (h23 : SolvencyStateEq oracle w2 w3) :
    SolvencyStateEq oracle w1 w3 :=
  ⟨h12.selfBalance_eq.trans h23.selfBalance_eq,
   h12.nextTaskId_eq.trans h23.nextTaskId_eq,
   fun a ha => (h12.withdrawable_eq a ha).trans (h23.withdrawable_eq a ha),
   fun id hid => (h12.client_eq id hid).trans (h23.client_eq id hid),
   fun id hid => (h12.state_eq id hid).trans (h23.state_eq id hid),
   fun id hid => (h12.escrow_eq id hid).trans (h23.escrow_eq id hid),
   fun id hid => (h12.bond_eq id hid).trans (h23.bond_eq id hid)⟩

theorem SolvencyStateEq.of_storage_eq {oracle : DenoteOracle} {w1 w2 : Verity.ContractState}
    (hbal : w1.selfBalance = w2.selfBalance)
    (hsto : ∀ s, w1.storage s = w2.storage s) :
    SolvencyStateEq oracle w1 w2 :=
  ⟨hbal,
   by simp [nextTaskIdVal, hsto],
   fun a _ => by simp [withdrawableVal, hsto],
   fun id _ => by simp [taskClient, hsto],
   fun id _ => by simp [taskState, hsto],
   fun id _ => by simp [taskEscrow, hsto],
   fun id _ => by simp [taskBond, hsto]⟩

/- Decidable syntactic check for statements that cannot alter any solvency-relevant
   storage field (`nextTaskId`, `withdrawable`, `_tasks.{client,state,escrowWei,bondWei}`)
   or `selfBalance`. Includes `STATICCALL` ECM nodes (such as `ecrecover`), memory
   writes, local bindings, event emissions, reverts, loops over inert bodies, and writes
   to non-financial storage fields/struct members. -/
mutual
  def isSolvencyInertStmt : Stmt → Bool
    | .letVar _ _ | .assignVar _ _ | .mstore _ _ | .emit _ _
    | .require _ _ | .requireError _ _ _ | .revertError _ _
    | .revertEmpty | .revertReturndata | .panic _ | .panicCode _
    | .stop | .return _ | .returnValues _ => true
    | .ite _ t e => isSolvencyInertList t && isSolvencyInertList e
    | .forEach _ _ b => isSolvencyInertList b
    | .setStorage name _ =>
        name == "_owner" || name == "_pendingOwner" || name == "_authorizedSigner" ||
        name == "_paused" || name == "treasury" || name == "qualityThreshold" ||
        name == "protocolFeeBps" || name == "challengeBondMultiplier" ||
        name == "challengeWindowSecs" || name == "disputeWindowSecs" ||
        name == "verificationTimeoutSecs" || name == "bondSlashTreasuryBps" ||
        name == "minEscrowWei" || name == "maxEscrowWei" || name == "maxConcurrentClaims"
    | .setStructMember name _ member _ =>
        if (name == "usedAttestations" || name == "workerLastStrikeAt" ||
            name == "workerActiveClaims" || name == "taskClaimedAt") &&
           member == "__solidity_value" then true
        else if name == "_tasks" then
          member == "worker" || member == "verificationKind" || member == "requiresApproval" ||
          member == "statementCommitment" || member == "policyId" || member == "contentIdHash" ||
          member == "artifactHash" || member == "deadline" || member == "submittedAt" ||
          member == "verifiedAt" || member == "challengeDeadline" || member == "resolutionDeadline" ||
          member == "challengeWindowSecs" || member == "disputeWindowSecs" ||
          member == "verificationTimeoutSecs" || member == "paymentWei" || member == "feeWei" ||
          member == "challenger" || member == "qualityThreshold" || member == "protocolFeeBps" ||
          member == "bondSlashTreasuryBps" || member == "challengeBondMultiplier"
        else false
    | .setStructMember2 name _ _ member _ =>
        ((name == "rejectedArtifacts" || name == "reopenCooldownUntil") &&
          member == "__solidity_value") ||
        (name == "workCommits" && (member == "hash" || member == "blockNumber"))
    | .ecm mod _ =>
        match mod.byteTransport with
        | some (.yulMemoryCall true _) => true
        | _ => false
    | _ => false

  def isSolvencyInertList : List Stmt → Bool
    | [] => true
    | s :: ss => isSolvencyInertStmt s && isSolvencyInertList ss
end

/-- Outcome predicate: any non-reverting outcome preserves `SolvencyStateEq`. -/
def preservesSolvencyState (oracle : DenoteOracle) (before : Verity.ContractState) :
    StmtOutcome → Prop
  | .continue next | .stop next | .return _ next => SolvencyStateEq oracle before next.world
  | .revert | .revertWithData _ => True

private theorem modifyPhysicalSlots_single_preserves_other (w : Verity.ContractState)
    (target s : Nat) (f : Uint256 → Uint256) (hne : target ≠ s) :
    (w.modifyPhysicalSlots [target] f).storage s = w.storage s := by
  apply Verity.ContractState.storage_modifyPhysicalSlots_not_mem
  simp [Ne.symm hne]

private theorem writePhysicalSlots_single_preserves_other (w : Verity.ContractState)
    (target s : Nat) (v : Uint256) (hne : target ≠ s) :
    (w.writePhysicalSlots [target] v).storage s = w.storage s := by
  apply Verity.ContractState.storage_writePhysicalSlots_not_mem
  simp [Ne.symm hne]

private theorem modifyPhysicalSlots_single_same (w : Verity.ContractState)
    (target : Nat) (f : Uint256 → Uint256) :
    (w.modifyPhysicalSlots [target] f).storage target = f (w.storage target) :=
  Verity.ContractState.storage_modifyPhysicalSlots_mem w [target] f (by simp)

private theorem writePhysicalSlots_single_same (w : Verity.ContractState)
    (target : Nat) (v : Uint256) :
    (w.writePhysicalSlots [target] v).storage target = v :=
  Verity.ContractState.storage_writePhysicalSlots_mem w [target] v (by simp)

private theorem scalar_write_solvency_eq (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (w : Verity.ContractState) (slot : Nat) (hs : isScalarSlot slot) (hne5 : slot ≠ 5)
    (f : Uint256 → Uint256) :
    SolvencyStateEq oracle w (w.modifyPhysicalSlots [slot] f) := by
  refine ⟨rfl, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · simp only [nextTaskIdVal, modifyPhysicalSlots_single_preserves_other w slot 5 f hne5]
  · intro a _
    have hne : slot ≠ withdrawableSlot oracle a := hcol.scalar_ne_withdrawable slot a hs
    simp only [withdrawableVal, modifyPhysicalSlots_single_preserves_other w slot _ f hne]
  · intro id _
    have hne : slot ≠ taskSlot oracle id 0 := hcol.scalar_ne_task slot id 0 hs (by decide)
    simp only [taskClient, modifyPhysicalSlots_single_preserves_other w slot _ f hne]
  · intro id _
    have hne : slot ≠ taskSlot oracle id 1 := hcol.scalar_ne_task slot id 1 hs (by decide)
    simp only [taskState, modifyPhysicalSlots_single_preserves_other w slot _ f hne]
  · intro id _
    have hne : slot ≠ taskSlot oracle id 2 := hcol.scalar_ne_task slot id 2 hs (by decide)
    simp only [taskEscrow, modifyPhysicalSlots_single_preserves_other w slot _ f hne]
  · intro id _
    have hne : slot ≠ taskSlot oracle id 11 := hcol.scalar_ne_task slot id 11 hs (by decide)
    simp only [taskBond, modifyPhysicalSlots_single_preserves_other w slot _ f hne]

private theorem other_slot_write_solvency_eq (oracle : DenoteOracle)
    (w : Verity.ContractState) (target : Nat)
    (hne5 : target ≠ 5)
    (hnew : ∀ a, target ≠ withdrawableSlot oracle a)
    (hnet : ∀ id off, off < 12 → target ≠ taskSlot oracle id off)
    (v : Uint256) :
    SolvencyStateEq oracle w (w.writePhysicalSlots [target] v) := by
  refine ⟨rfl, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · simp only [nextTaskIdVal, writePhysicalSlots_single_preserves_other w target 5 v hne5]
  · intro a _
    simp only [withdrawableVal, writePhysicalSlots_single_preserves_other w target _ v (hnew a)]
  · intro id _
    simp only [taskClient, writePhysicalSlots_single_preserves_other w target _ v (hnet id 0 (by decide))]
  · intro id _
    simp only [taskState, writePhysicalSlots_single_preserves_other w target _ v (hnet id 1 (by decide))]
  · intro id _
    simp only [taskEscrow, writePhysicalSlots_single_preserves_other w target _ v (hnet id 2 (by decide))]
  · intro id _
    simp only [taskBond, writePhysicalSlots_single_preserves_other w target _ v (hnet id 11 (by decide))]

private theorem other_slot_modify_solvency_eq (oracle : DenoteOracle)
    (w : Verity.ContractState) (target : Nat)
    (hne5 : target ≠ 5)
    (hnew : ∀ a, target ≠ withdrawableSlot oracle a)
    (hnet : ∀ id off, off < 12 → target ≠ taskSlot oracle id off)
    (f : Uint256 → Uint256) :
    SolvencyStateEq oracle w (w.modifyPhysicalSlots [target] f) := by
  refine ⟨rfl, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · simp only [nextTaskIdVal, modifyPhysicalSlots_single_preserves_other w target 5 f hne5]
  · intro a _
    simp only [withdrawableVal, modifyPhysicalSlots_single_preserves_other w target _ f (hnew a)]
  · intro id _
    simp only [taskClient, modifyPhysicalSlots_single_preserves_other w target _ f (hnet id 0 (by decide))]
  · intro id _
    simp only [taskState, modifyPhysicalSlots_single_preserves_other w target _ f (hnet id 1 (by decide))]
  · intro id _
    simp only [taskEscrow, modifyPhysicalSlots_single_preserves_other w target _ f (hnet id 2 (by decide))]
  · intro id _
    simp only [taskBond, modifyPhysicalSlots_single_preserves_other w target _ f (hnet id 11 (by decide))]

private theorem task_fullword_nonfinancial_write_solvency_eq (oracle : DenoteOracle)
    (hcol : NoSlotCollision oracle) (w : Verity.ContractState)
    (k wordOffset val : Nat)
    (hwo : wordOffset < 12)
    (hwo_ne0 : wordOffset ≠ 0) (hwo_ne1 : wordOffset ≠ 1)
    (hwo_ne2 : wordOffset ≠ 2) (hwo_ne11 : wordOffset ≠ 11) :
    SolvencyStateEq oracle w
      (w.writePhysicalSlots [taskSlot oracle k wordOffset] (Uint256.ofNat val)) := by
  refine ⟨rfl, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · have hne : taskSlot oracle k wordOffset ≠ 5 :=
      (hcol.scalar_ne_task 5 k wordOffset (by simp [isScalarSlot]) hwo).symm
    simp only [nextTaskIdVal,
      writePhysicalSlots_single_preserves_other w (taskSlot oracle k wordOffset) 5 _ hne]
  · intro a _
    have hne : taskSlot oracle k wordOffset ≠ withdrawableSlot oracle a :=
      (hcol.withdrawable_ne_task a k wordOffset hwo).symm
    simp only [withdrawableVal,
      writePhysicalSlots_single_preserves_other w (taskSlot oracle k wordOffset) _ _ hne]
  · intro id _
    have hne : taskSlot oracle k wordOffset ≠ taskSlot oracle id 0 := fun h =>
      hwo_ne0 (hcol.task_inj k id wordOffset 0 hwo (by decide) h).2
    simp only [taskClient,
      writePhysicalSlots_single_preserves_other w (taskSlot oracle k wordOffset) _ _ hne]
  · intro id _
    have hne : taskSlot oracle k wordOffset ≠ taskSlot oracle id 1 := fun h =>
      hwo_ne1 (hcol.task_inj k id wordOffset 1 hwo (by decide) h).2
    simp only [taskState,
      writePhysicalSlots_single_preserves_other w (taskSlot oracle k wordOffset) _ _ hne]
  · intro id _
    have hne : taskSlot oracle k wordOffset ≠ taskSlot oracle id 2 := fun h =>
      hwo_ne2 (hcol.task_inj k id wordOffset 2 hwo (by decide) h).2
    simp only [taskEscrow,
      writePhysicalSlots_single_preserves_other w (taskSlot oracle k wordOffset) _ _ hne]
  · intro id _
    have hne : taskSlot oracle k wordOffset ≠ taskSlot oracle id 11 := fun h =>
      hwo_ne11 (hcol.task_inj k id wordOffset 11 hwo (by decide) h).2
    simp only [taskBond,
      writePhysicalSlots_single_preserves_other w (taskSlot oracle k wordOffset) _ _ hne]

private theorem task_packed_nonfinancial_modify_solvency_eq (oracle : DenoteOracle)
    (hcol : NoSlotCollision oracle) (w : Verity.ContractState)
    (k wordOffset val : Nat) (p : PackedBits)
    (hp : p.offset + p.width ≤ 256)
    (hwo : wordOffset < 12)
    (hwo_ne0 : wordOffset ≠ 0) (hwo_ne2 : wordOffset ≠ 2)
    (hwo1 : wordOffset = 1 → p.offset + p.width ≤ 160 ∨ 168 ≤ p.offset)
    (hwo11 : wordOffset = 11 → 128 ≤ p.offset) :
    SolvencyStateEq oracle w
      (w.modifyPhysicalSlots [taskSlot oracle k wordOffset]
        (fun current => packedWordWrite current.val val p)) := by
  refine ⟨rfl, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · have hne : taskSlot oracle k wordOffset ≠ 5 :=
      (hcol.scalar_ne_task 5 k wordOffset (by simp [isScalarSlot]) hwo).symm
    simp only [nextTaskIdVal,
      modifyPhysicalSlots_single_preserves_other w (taskSlot oracle k wordOffset) 5 _ hne]
  · intro a _
    have hne : taskSlot oracle k wordOffset ≠ withdrawableSlot oracle a :=
      (hcol.withdrawable_ne_task a k wordOffset hwo).symm
    simp only [withdrawableVal,
      modifyPhysicalSlots_single_preserves_other w (taskSlot oracle k wordOffset) _ _ hne]
  · intro id _
    have hne : taskSlot oracle k wordOffset ≠ taskSlot oracle id 0 := fun h =>
      hwo_ne0 (hcol.task_inj k id wordOffset 0 hwo (by decide) h).2
    simp only [taskClient,
      modifyPhysicalSlots_single_preserves_other w (taskSlot oracle k wordOffset) _ _ hne]
  · intro id _
    by_cases hEq : taskSlot oracle k wordOffset = taskSlot oracle id 1
    · have h1 : wordOffset = 1 := (hcol.task_inj k id wordOffset 1 hwo (by decide) hEq).2
      have hdisj : p.offset + p.width ≤ 160 ∨ 168 ≤ p.offset := hwo1 h1
      simp only [taskState, hEq, modifyPhysicalSlots_single_same,
        Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
      have hlt : packedWordWrite (w.storage (taskSlot oracle id 1)).val val p < 2 ^ 256 :=
        (Uint256.or _ _).isLt
      rw [Nat.mod_eq_of_lt hlt]
      exact (readPacked_packedWordWrite_disjoint _ val p { offset := 160, width := 8 }
        hp (by decide) hdisj).symm
    · simp only [taskState,
        modifyPhysicalSlots_single_preserves_other w (taskSlot oracle k wordOffset) _ _ hEq]
  · intro id _
    have hne : taskSlot oracle k wordOffset ≠ taskSlot oracle id 2 := fun h =>
      hwo_ne2 (hcol.task_inj k id wordOffset 2 hwo (by decide) h).2
    simp only [taskEscrow,
      modifyPhysicalSlots_single_preserves_other w (taskSlot oracle k wordOffset) _ _ hne]
  · intro id _
    by_cases hEq : taskSlot oracle k wordOffset = taskSlot oracle id 11
    · have h11 : wordOffset = 11 := (hcol.task_inj k id wordOffset 11 hwo (by decide) hEq).2
      have hdisj : p.offset + p.width ≤ 0 ∨ 128 ≤ p.offset := Or.inr (hwo11 h11)
      simp only [taskBond, hEq, modifyPhysicalSlots_single_same,
        Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
      have hlt : packedWordWrite (w.storage (taskSlot oracle id 11)).val val p < 2 ^ 256 :=
        (Uint256.or _ _).isLt
      rw [Nat.mod_eq_of_lt hlt]
      exact (readPacked_packedWordWrite_disjoint _ val p { offset := 0, width := 128 }
        hp (by decide) hdisj).symm
    · simp only [taskBond,
        modifyPhysicalSlots_single_preserves_other w (taskSlot oracle k wordOffset) _ _ hEq]

/-! ### Pre-computed Field Resolution Lemmas -/

theorem wordNormalize_idem (n : Nat) : wordNormalize (wordNormalize n) = wordNormalize n :=
  Nat.mod_mod _ _

section FieldLookups

theorem findFieldWriteSlots_owner : findFieldWriteSlots escrowFields "_owner" = some [0] := rfl
theorem findFieldWriteSlots_pendingOwner : findFieldWriteSlots escrowFields "_pendingOwner" = some [1] := rfl
theorem findFieldWriteSlots_withdrawable : findFieldWriteSlots escrowFields "withdrawable" = some [2] := rfl
theorem findFieldWriteSlots_authorizedSigner : findFieldWriteSlots escrowFields "_authorizedSigner" = some [3] := rfl
theorem findFieldWriteSlots_paused : findFieldWriteSlots escrowFields "_paused" = some [3] := rfl
theorem findFieldWriteSlots_tasks : findFieldWriteSlots escrowFields "_tasks" = some [4] := rfl
theorem findFieldWriteSlots_nextTaskId : findFieldWriteSlots escrowFields "nextTaskId" = some [5] := rfl
theorem findFieldWriteSlots_usedAttestations : findFieldWriteSlots escrowFields "usedAttestations" = some [6] := rfl
theorem findFieldWriteSlots_rejectedArtifacts : findFieldWriteSlots escrowFields "rejectedArtifacts" = some [7] := rfl
theorem findFieldWriteSlots_treasury : findFieldWriteSlots escrowFields "treasury" = some [8] := rfl
theorem findFieldWriteSlots_qualityThreshold : findFieldWriteSlots escrowFields "qualityThreshold" = some [8] := rfl
theorem findFieldWriteSlots_protocolFeeBps : findFieldWriteSlots escrowFields "protocolFeeBps" = some [8] := rfl
theorem findFieldWriteSlots_challengeBondMultiplier : findFieldWriteSlots escrowFields "challengeBondMultiplier" = some [9] := rfl
theorem findFieldWriteSlots_challengeWindowSecs : findFieldWriteSlots escrowFields "challengeWindowSecs" = some [9] := rfl
theorem findFieldWriteSlots_disputeWindowSecs : findFieldWriteSlots escrowFields "disputeWindowSecs" = some [9] := rfl
theorem findFieldWriteSlots_verificationTimeoutSecs : findFieldWriteSlots escrowFields "verificationTimeoutSecs" = some [9] := rfl
theorem findFieldWriteSlots_bondSlashTreasuryBps : findFieldWriteSlots escrowFields "bondSlashTreasuryBps" = some [9] := rfl
theorem findFieldWriteSlots_minEscrowWei : findFieldWriteSlots escrowFields "minEscrowWei" = some [9] := rfl
theorem findFieldWriteSlots_maxEscrowWei : findFieldWriteSlots escrowFields "maxEscrowWei" = some [10] := rfl
theorem findFieldWriteSlots_maxConcurrentClaims : findFieldWriteSlots escrowFields "maxConcurrentClaims" = some [10] := rfl
theorem findFieldWriteSlots_workerLastStrikeAt : findFieldWriteSlots escrowFields "workerLastStrikeAt" = some [11] := rfl
theorem findFieldWriteSlots_workerActiveClaims : findFieldWriteSlots escrowFields "workerActiveClaims" = some [12] := rfl
theorem findFieldWriteSlots_taskClaimedAt : findFieldWriteSlots escrowFields "taskClaimedAt" = some [13] := rfl
theorem findFieldWriteSlots_reopenCooldownUntil : findFieldWriteSlots escrowFields "reopenCooldownUntil" = some [14] := rfl
theorem findFieldWriteSlots_workCommits : findFieldWriteSlots escrowFields "workCommits" = some [15] := rfl

theorem fieldIsTransient_withdrawable : fieldIsTransient escrowFields "withdrawable" = false := rfl
theorem fieldIsTransient_tasks : fieldIsTransient escrowFields "_tasks" = false := rfl
theorem fieldIsTransient_usedAttestations : fieldIsTransient escrowFields "usedAttestations" = false := rfl
theorem fieldIsTransient_rejectedArtifacts : fieldIsTransient escrowFields "rejectedArtifacts" = false := rfl
theorem fieldIsTransient_workerLastStrikeAt : fieldIsTransient escrowFields "workerLastStrikeAt" = false := rfl
theorem fieldIsTransient_workerActiveClaims : fieldIsTransient escrowFields "workerActiveClaims" = false := rfl
theorem fieldIsTransient_taskClaimedAt : fieldIsTransient escrowFields "taskClaimedAt" = false := rfl
theorem fieldIsTransient_reopenCooldownUntil : fieldIsTransient escrowFields "reopenCooldownUntil" = false := rfl
theorem fieldIsTransient_workCommits : fieldIsTransient escrowFields "workCommits" = false := rfl

theorem findFieldWithResolvedSlot_owner :
    findFieldWithResolvedSlot escrowFields "_owner" =
      some ({ name := "_owner", ty := .uint256, slot := some 0, isTransient := false,
              packedBits := some { offset := 0, width := 160 } }, 0) := rfl
theorem findFieldWithResolvedSlot_pendingOwner :
    findFieldWithResolvedSlot escrowFields "_pendingOwner" =
      some ({ name := "_pendingOwner", ty := .uint256, slot := some 1, isTransient := false,
              packedBits := some { offset := 0, width := 160 } }, 1) := rfl
theorem findFieldWithResolvedSlot_authorizedSigner :
    findFieldWithResolvedSlot escrowFields "_authorizedSigner" =
      some ({ name := "_authorizedSigner", ty := .uint256, slot := some 3, isTransient := false,
              packedBits := some { offset := 8, width := 160 } }, 3) := rfl
theorem findFieldWithResolvedSlot_paused :
    findFieldWithResolvedSlot escrowFields "_paused" =
      some ({ name := "_paused", ty := .uint256, slot := some 3, isTransient := false,
              packedBits := some { offset := 0, width := 8 } }, 3) := rfl
theorem findFieldWithResolvedSlot_nextTaskId :
    findFieldWithResolvedSlot escrowFields "nextTaskId" =
      some ({ name := "nextTaskId", ty := .uint256, slot := some 5, isTransient := false,
              packedBits := some { offset := 0, width := 64 } }, 5) := rfl
theorem findFieldWithResolvedSlot_treasury :
    findFieldWithResolvedSlot escrowFields "treasury" =
      some ({ name := "treasury", ty := .uint256, slot := some 8, isTransient := false,
              packedBits := some { offset := 0, width := 160 } }, 8) := rfl
theorem findFieldWithResolvedSlot_qualityThreshold :
    findFieldWithResolvedSlot escrowFields "qualityThreshold" =
      some ({ name := "qualityThreshold", ty := .uint256, slot := some 8, isTransient := false,
              packedBits := some { offset := 176, width := 64 } }, 8) := rfl
theorem findFieldWithResolvedSlot_protocolFeeBps :
    findFieldWithResolvedSlot escrowFields "protocolFeeBps" =
      some ({ name := "protocolFeeBps", ty := .uint256, slot := some 8, isTransient := false,
              packedBits := some { offset := 160, width := 16 } }, 8) := rfl
theorem findFieldWithResolvedSlot_challengeBondMultiplier :
    findFieldWithResolvedSlot escrowFields "challengeBondMultiplier" =
      some ({ name := "challengeBondMultiplier", ty := .uint256, slot := some 9, isTransient := false,
              packedBits := some { offset := 96, width := 8 } }, 9) := rfl
theorem findFieldWithResolvedSlot_challengeWindowSecs :
    findFieldWithResolvedSlot escrowFields "challengeWindowSecs" =
      some ({ name := "challengeWindowSecs", ty := .uint256, slot := some 9, isTransient := false,
              packedBits := some { offset := 0, width := 32 } }, 9) := rfl
theorem findFieldWithResolvedSlot_disputeWindowSecs :
    findFieldWithResolvedSlot escrowFields "disputeWindowSecs" =
      some ({ name := "disputeWindowSecs", ty := .uint256, slot := some 9, isTransient := false,
              packedBits := some { offset := 32, width := 32 } }, 9) := rfl
theorem findFieldWithResolvedSlot_verificationTimeoutSecs :
    findFieldWithResolvedSlot escrowFields "verificationTimeoutSecs" =
      some ({ name := "verificationTimeoutSecs", ty := .uint256, slot := some 9, isTransient := false,
              packedBits := some { offset := 64, width := 32 } }, 9) := rfl
theorem findFieldWithResolvedSlot_bondSlashTreasuryBps :
    findFieldWithResolvedSlot escrowFields "bondSlashTreasuryBps" =
      some ({ name := "bondSlashTreasuryBps", ty := .uint256, slot := some 9, isTransient := false,
              packedBits := some { offset := 104, width := 16 } }, 9) := rfl
theorem findFieldWithResolvedSlot_minEscrowWei :
    findFieldWithResolvedSlot escrowFields "minEscrowWei" =
      some ({ name := "minEscrowWei", ty := .uint256, slot := some 9, isTransient := false,
              packedBits := some { offset := 120, width := 128 } }, 9) := rfl
theorem findFieldWithResolvedSlot_maxEscrowWei :
    findFieldWithResolvedSlot escrowFields "maxEscrowWei" =
      some ({ name := "maxEscrowWei", ty := .uint256, slot := some 10, isTransient := false,
              packedBits := some { offset := 0, width := 128 } }, 10) := rfl
theorem findFieldWithResolvedSlot_maxConcurrentClaims :
    findFieldWithResolvedSlot escrowFields "maxConcurrentClaims" =
      some ({ name := "maxConcurrentClaims", ty := .uint256, slot := some 10, isTransient := false,
              packedBits := some { offset := 128, width := 8 } }, 10) := rfl
theorem findFieldWithResolvedSlot_rawStorage :
    findFieldWithResolvedSlot escrowFields "_verity_raw_storage" =
      some ({ name := "_verity_raw_storage", ty := .uint256, slot := some 1015,
              isTransient := false, packedBits := none }, 1015) := rfl

theorem findStructMembers_withdrawable :
    findStructMembers escrowFields "withdrawable" =
      some [{ name := "__solidity_value", ty := .uint256, wordOffset := 0, packed := none }] := rfl
theorem findStructMembers_usedAttestations :
    findStructMembers escrowFields "usedAttestations" =
      some [{ name := "__solidity_value", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 8 } }] := rfl
theorem findStructMembers_rejectedArtifacts :
    findStructMembers escrowFields "rejectedArtifacts" =
      some [{ name := "__solidity_value", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 8 } }] := rfl
theorem findStructMembers_workerLastStrikeAt :
    findStructMembers escrowFields "workerLastStrikeAt" =
      some [{ name := "__solidity_value", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } }] := rfl
theorem findStructMembers_workerActiveClaims :
    findStructMembers escrowFields "workerActiveClaims" =
      some [{ name := "__solidity_value", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 8 } }] := rfl
theorem findStructMembers_taskClaimedAt :
    findStructMembers escrowFields "taskClaimedAt" =
      some [{ name := "__solidity_value", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } }] := rfl
theorem findStructMembers_reopenCooldownUntil :
    findStructMembers escrowFields "reopenCooldownUntil" =
      some [{ name := "__solidity_value", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } }] := rfl
theorem findStructMembers_workCommits :
    findStructMembers escrowFields "workCommits" =
      some [{ name := "hash", ty := .uint256, wordOffset := 0, packed := none },
            { name := "blockNumber", ty := .uint256, wordOffset := 1, packed := some { offset := 0, width := 64 } }] := rfl

def taskMembers : List StructMember :=
  [ { name := "client", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 160 } },
    { name := "worker", ty := .uint256, wordOffset := 1, packed := some { offset := 0, width := 160 } },
    { name := "state", ty := .uint256, wordOffset := 1, packed := some { offset := 160, width := 8 } },
    { name := "verificationKind", ty := .uint256, wordOffset := 1, packed := some { offset := 168, width := 8 } },
    { name := "requiresApproval", ty := .uint256, wordOffset := 1, packed := some { offset := 176, width := 8 } },
    { name := "escrowWei", ty := .uint256, wordOffset := 2, packed := some { offset := 0, width := 128 } },
    { name := "statementCommitment", ty := .uint256, wordOffset := 3, packed := none },
    { name := "policyId", ty := .uint256, wordOffset := 4, packed := none },
    { name := "contentIdHash", ty := .uint256, wordOffset := 5, packed := none },
    { name := "artifactHash", ty := .uint256, wordOffset := 6, packed := none },
    { name := "deadline", ty := .uint256, wordOffset := 7, packed := some { offset := 0, width := 64 } },
    { name := "submittedAt", ty := .uint256, wordOffset := 7, packed := some { offset := 64, width := 64 } },
    { name := "verifiedAt", ty := .uint256, wordOffset := 7, packed := some { offset := 128, width := 64 } },
    { name := "challengeDeadline", ty := .uint256, wordOffset := 7, packed := some { offset := 192, width := 64 } },
    { name := "resolutionDeadline", ty := .uint256, wordOffset := 8, packed := some { offset := 0, width := 64 } },
    { name := "challengeWindowSecs", ty := .uint256, wordOffset := 8, packed := some { offset := 64, width := 32 } },
    { name := "disputeWindowSecs", ty := .uint256, wordOffset := 8, packed := some { offset := 96, width := 32 } },
    { name := "verificationTimeoutSecs", ty := .uint256, wordOffset := 8, packed := some { offset := 128, width := 32 } },
    { name := "paymentWei", ty := .uint256, wordOffset := 9, packed := some { offset := 0, width := 128 } },
    { name := "feeWei", ty := .uint256, wordOffset := 9, packed := some { offset := 128, width := 128 } },
    { name := "challenger", ty := .uint256, wordOffset := 10, packed := some { offset := 0, width := 160 } },
    { name := "bondWei", ty := .uint256, wordOffset := 11, packed := some { offset := 0, width := 128 } },
    { name := "qualityThreshold", ty := .uint256, wordOffset := 11, packed := some { offset := 128, width := 64 } },
    { name := "protocolFeeBps", ty := .uint16, wordOffset := 11, packed := some { offset := 192, width := 16 } },
    { name := "bondSlashTreasuryBps", ty := .uint16, wordOffset := 11, packed := some { offset := 208, width := 16 } },
    { name := "challengeBondMultiplier", ty := .uint256, wordOffset := 11, packed := some { offset := 224, width := 8 } } ]

theorem findStructMembers_tasks :
    findStructMembers escrowFields "_tasks" = some taskMembers := rfl

end FieldLookups

/-- A `STATICCALL` (`YulMemoryCall true`) preserves every storage word and `selfBalance`
    for ANY valid `ByteExternalCall.Adversary` (zero assumptions on the precompile/callee!). -/
private theorem executeByteYulMemoryCall_static_solvency_eq (oracle : DenoteOracle)
    (state : DenoteState) (mod : Compiler.ECM.ExternalCallModule)
    (resultVar : String) (args : List Expr)
    (outcome : StmtOutcome) (touched : List Verity.StorageKey)
    (hexec : executeByteYulMemoryCall oracle escrowFields state mod true resultVar args =
      .ok (outcome, touched)) :
    preservesSolvencyState oracle state.world outcome := by
  by_cases hmod : (mod == Compiler.ECM.YulMemoryCall.module true resultVar) = true
  · rcases state with ⟨world, imm, bindings, sel, s1, s2, s3, s4, s5,
      byteCallAdversary, byteCallGas, selfDel, accesses, retW, retB, obsStop, errs⟩
    let st : DenoteState :=
      { world := world, immutable := imm, bindings := bindings, selector := sel,
        externalCallSucceeded := s1, externalCallReturnValues := s2,
        externalCallPostWorld := s3, externalCallRevertData := s4,
        externalCallIndex := s5, byteCallAdversary := byteCallAdversary,
        byteCallGas := byteCallGas, selfDelegate := selfDel, byteCallAccesses := accesses,
        observedReturnWords := retW, observedReturnBytes := retB,
        observedStop := obsStop, errors := errs }
    have hbody : executeByteYulMemoryCall oracle escrowFields st mod true resultVar args =
        (do
          unless mod == Compiler.ECM.YulMemoryCall.module true resultVar do
            throw "closed Yul memory call metadata differs"
          let some adversary := st.byteCallAdversary | throw "Yul memory call adversary missing"
          let some gas := st.byteCallGas | throw "byte call gas environment missing"
          let some [target, inOffset, inSize, outOffset, outSize] :=
              evalExprList oracle escrowFields st args
            | throw "Yul memory call argument evaluation unsupported"
          if (inSize != 0 && yulMemoryCallRangeLimit < inOffset + inSize) ||
              (outSize != 0 && yulMemoryCallRangeLimit < outOffset + outSize) then
            return (.revertWithData [], [])
          let request : ByteExternalCall.Request :=
            { kind := ByteExternalCall.Kind.staticcall,
              caller := if ByteExternalCall.Kind.staticcall == .delegatecall
                then st.world.sender.val else st.world.thisAddress.val,
              target := target % 2 ^ 160,
              value := if ByteExternalCall.Kind.staticcall == .delegatecall
                then st.world.msgValue.val else 0,
              gas,
              calldata := (List.range inSize).map fun index =>
                UInt8.ofNat (st.world.physicalByte (inOffset + index)).val }
          let observed ← ByteExternalCall.executeChecked adversary request st.world
          let copied := Nat.min outSize observed.returndata.length
          let world' := observed.world.copyPhysicalMemory (rawPhysicalByte observed.returndata)
            outOffset 0 copied
          return (.continue { st with
            world := { world' with rawReturndata := Option.some observed.returndata }
            bindings := bindValue st.bindings resultVar (if observed.success then 1 else 0)
            byteCallAccesses := st.byteCallAccesses ++ observed.touched }, observed.touched)) := rfl
    change executeByteYulMemoryCall oracle escrowFields st mod true resultVar args =
      .ok (outcome, touched) at hexec
    rw [hbody] at hexec
    simp only [hmod, ↓reduceIte, Bind.bind, Except.bind, Pure.pure, Except.pure] at hexec
    cases byteCallAdversary with
    | none => simp [st] at hexec
    | some adversary =>
      cases byteCallGas with
      | none => simp [st] at hexec
      | some gas =>
        dsimp only [st] at hexec
        cases hargs : evalExprList oracle escrowFields st args with
        | none =>
          change (match evalExprList oracle escrowFields st args with
            | some [_, _, _, _, _] => _ | _ => Except.error _) = _ at hexec
          rw [hargs] at hexec; cases hexec
        | some vals =>
          change (match evalExprList oracle escrowFields st args with
            | some [_, _, _, _, _] => _ | _ => Except.error _) = _ at hexec
          rw [hargs] at hexec
          match vals with
          | [target, inOffset, inSize, outOffset, outSize] =>
            dsimp only at hexec
            let req : ByteExternalCall.Request :=
              { kind := ByteExternalCall.Kind.staticcall,
                caller := world.thisAddress.val,
                target := target % 2 ^ 160,
                value := 0,
                gas := gas,
                calldata := (List.range inSize).map fun index =>
                  UInt8.ofNat (world.physicalByte (inOffset + index)).val }
            split at hexec
            · injection hexec with hpair
              have hout : outcome = .revertWithData [] := (congrArg Prod.fst hpair).symm
              rw [hout]; trivial
            · have hsd : (ByteExternalCall.Kind.staticcall == ByteExternalCall.Kind.delegatecall) = false := rfl
              simp only [hsd, Bool.false_eq_true, ↓reduceIte] at hexec
              cases hchk : ByteExternalCall.executeChecked adversary req world with
              | error e => rw [hchk] at hexec; cases hexec
              | ok observed =>
                rw [hchk] at hexec
                injection hexec with hpair
                have hout : outcome = .continue _ := (congrArg Prod.fst hpair).symm
                have hacc : adversary.accepts req world = true := by
                  cases h : adversary.accepts req world
                  · rw [ByteExternalCall.executeChecked_rejects _ _ _ h] at hchk; cases hchk
                  · rfl
                rw [ByteExternalCall.executeChecked_agrees _ _ _ hacc] at hchk
                injection hchk with hobs
                have hworld : observed.world = world := by
                  rw [← hobs]
                  exact ByteExternalCall.execute_static_world adversary req world rfl
                rw [hout]
                simp only [preservesSolvencyState]
                apply SolvencyStateEq.of_storage_eq
                · simp [hworld, Verity.ContractState.copyPhysicalMemory,
                    Verity.ContractState.installPhysicalMemory]
                · intro s
                  simp [hworld, Verity.ContractState.copyPhysicalMemory,
                    Verity.ContractState.installPhysicalMemory, Verity.ContractState.storage]
          | [] | [_] | [_, _] | [_, _, _] | [_, _, _, _] | _ :: _ :: _ :: _ :: _ :: _ :: _ =>
            cases hexec
  · simp only [executeByteYulMemoryCall, hmod, ↓reduceIte,
      Bind.bind, Except.bind, throw, throwThe, MonadExceptOf.throw] at hexec
    cases hexec

private theorem execForEachLoop_solvency_eq (oracle : DenoteOracle)
    (name : String) (runBody : DenoteState → StmtOutcome)
    (hbody : ∀ s, preservesSolvencyState oracle s.world (runBody s))
    (rem idx : Nat) (s : DenoteState) :
    preservesSolvencyState oracle s.world (execForEachLoop name runBody s idx rem) := by
  induction rem generalizing idx s with
  | zero => exact SolvencyStateEq.refl oracle s.world
  | succ rem ih =>
    simp only [execForEachLoop]
    have hstep := hbody { s with bindings := bindValue s.bindings name (wordNormalize idx) }
    cases hr : runBody { s with bindings := bindValue s.bindings name (wordNormalize idx) } with
    | «continue» next =>
      dsimp only
      have h1 : SolvencyStateEq oracle s.world next.world := by
        simpa [preservesSolvencyState, hr] using hstep
      have h2 := ih (idx + 1) next
      cases hloop : execForEachLoop name runBody next (idx + 1) rem with
      | «continue» t =>
        rw [hloop] at h2
        exact h1.trans h2
      | stop t =>
        rw [hloop] at h2
        exact h1.trans h2
      | «return» v t =>
        rw [hloop] at h2
        exact h1.trans h2
      | revert => trivial
      | revertWithData _ => trivial
    | stop next => simpa [preservesSolvencyState, hr] using hstep
    | «return» v next => simpa [preservesSolvencyState, hr] using hstep
    | revert => trivial
    | revertWithData _ => trivial

mutual
  theorem isSolvencyInertStmt_sound (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
      (s : DenoteState) (stmt : Stmt) (h : isSolvencyInertStmt stmt = true) :
      preservesSolvencyState oracle s.world (execStmt oracle escrowFields s stmt) := by
    cases stmt with
    | letVar n e =>
      cases he : evalExpr oracle escrowFields s e
      · simp [execStmt, he, preservesSolvencyState]
      · simp only [execStmt, he, preservesSolvencyState]; exact SolvencyStateEq.refl oracle s.world
    | assignVar n e =>
      cases he : evalExpr oracle escrowFields s e
      · simp [execStmt, he, preservesSolvencyState]
      · simp only [execStmt, he, preservesSolvencyState]; exact SolvencyStateEq.refl oracle s.world
    | mstore off val =>
      cases ho : evalExpr oracle escrowFields s off <;>
        cases hv : evalExpr oracle escrowFields s val
      all_goals try (simp [execStmt, ho, hv, preservesSolvencyState]; done)
      simp only [execStmt, ho, hv, preservesSolvencyState]
      exact SolvencyStateEq.of_storage_eq rfl (fun _ => rfl)
    | emit name args =>
      cases ha : evalExprList oracle escrowFields s args
      · simp [execStmt, ha, preservesSolvencyState]
      · simp only [execStmt, ha, preservesSolvencyState]
        exact SolvencyStateEq.of_storage_eq rfl (fun _ => rfl)
    | require cond msg =>
      cases hc : evalExpr oracle escrowFields s cond
      · simp [execStmt, hc, preservesSolvencyState]
      · rename_i v
        by_cases hv : v != 0
        · simp only [execStmt, hc, hv, ↓reduceIte, preservesSolvencyState]
          exact SolvencyStateEq.refl oracle s.world
        · simp [execStmt, hc, hv, preservesSolvencyState]
    | requireError cond name args =>
      cases hc : evalExpr oracle escrowFields s cond
      · simp [execStmt, hc, preservesSolvencyState]
      · rename_i v
        by_cases hv : v != 0
        · simp only [execStmt, hc, hv, ↓reduceIte, preservesSolvencyState]
          exact SolvencyStateEq.refl oracle s.world
        · cases ha : evalExprList oracle escrowFields s args
          · simp [execStmt, hc, hv, ha, preservesSolvencyState]
          · rename_i vs
            cases hb : customErrorBytes oracle s.errors name vs <;>
              simp [execStmt, hc, hv, ha, hb, preservesSolvencyState]
    | revertError name args =>
      cases ha : evalExprList oracle escrowFields s args
      · simp [execStmt, ha, preservesSolvencyState]
      · rename_i vs
        cases hb : customErrorBytes oracle s.errors name vs <;>
          simp [execStmt, ha, hb, preservesSolvencyState]
    | revertEmpty => simp [execStmt, preservesSolvencyState]
    | revertReturndata => simp [execStmt, preservesSolvencyState]
    | panic code => simp [execStmt, preservesSolvencyState]
    | panicCode code =>
      cases hc : evalExpr oracle escrowFields s code <;>
        simp [execStmt, hc, preservesSolvencyState]
    | stop => exact SolvencyStateEq.refl oracle s.world
    | «return» e =>
      cases he : evalExpr oracle escrowFields s e
      · simp [execStmt, he, preservesSolvencyState]
      · simp only [execStmt, he, preservesSolvencyState]
        exact SolvencyStateEq.of_storage_eq rfl (fun _ => rfl)
    | returnValues args =>
      cases ha : evalExprList oracle escrowFields s args
      · simp [execStmt, ha, preservesSolvencyState]
      · simp only [execStmt, ha, preservesSolvencyState]; exact SolvencyStateEq.refl oracle s.world
    | ite cond t e =>
      simp only [isSolvencyInertStmt, Bool.and_eq_true] at h
      cases hc : evalExpr oracle escrowFields s cond
      · simp [execStmt, hc, preservesSolvencyState]
      · rename_i v
        by_cases hv : v != 0
        · simp only [execStmt, hc, hv, ↓reduceIte]
          exact isSolvencyInertList_sound oracle hcol s t h.1
        · simp only [execStmt, hc, hv, Bool.false_eq_true, ↓reduceIte]
          exact isSolvencyInertList_sound oracle hcol s e h.2
    | forEach var count body =>
      simp only [isSolvencyInertStmt] at h
      cases hc : evalExpr oracle escrowFields s count
      · simp [execStmt, hc, preservesSolvencyState]
      · rename_i bound
        simp only [execStmt, hc]
        exact execForEachLoop_solvency_eq oracle var
          (fun ls => execStmtList oracle escrowFields ls body)
          (fun ls => isSolvencyInertList_sound oracle hcol ls body h) bound 0 _
    | setStorage name expr =>
      simp only [isSolvencyInertStmt, Bool.or_eq_true, beq_iff_eq] at h
      cases hev : evalExpr oracle escrowFields s expr
      · simp [execStmt, hev, preservesSolvencyState]
      · rename_i val
        rcases h with (((((((((((((rfl | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl
        all_goals
          simp only [execStmt, hev, preservesSolvencyState, writeUintFieldSlots,
            findFieldWriteSlots_owner, findFieldWriteSlots_pendingOwner,
            findFieldWriteSlots_authorizedSigner, findFieldWriteSlots_paused,
            findFieldWriteSlots_treasury, findFieldWriteSlots_qualityThreshold,
            findFieldWriteSlots_protocolFeeBps, findFieldWriteSlots_challengeBondMultiplier,
            findFieldWriteSlots_challengeWindowSecs, findFieldWriteSlots_disputeWindowSecs,
            findFieldWriteSlots_verificationTimeoutSecs, findFieldWriteSlots_bondSlashTreasuryBps,
            findFieldWriteSlots_minEscrowWei, findFieldWriteSlots_maxEscrowWei,
            findFieldWriteSlots_maxConcurrentClaims,
            findFieldWithResolvedSlot_owner, findFieldWithResolvedSlot_pendingOwner,
            findFieldWithResolvedSlot_authorizedSigner, findFieldWithResolvedSlot_paused,
            findFieldWithResolvedSlot_treasury, findFieldWithResolvedSlot_qualityThreshold,
            findFieldWithResolvedSlot_protocolFeeBps, findFieldWithResolvedSlot_challengeBondMultiplier,
            findFieldWithResolvedSlot_challengeWindowSecs, findFieldWithResolvedSlot_disputeWindowSecs,
            findFieldWithResolvedSlot_verificationTimeoutSecs, findFieldWithResolvedSlot_bondSlashTreasuryBps,
            findFieldWithResolvedSlot_minEscrowWei, findFieldWithResolvedSlot_maxEscrowWei,
            findFieldWithResolvedSlot_maxConcurrentClaims,
            List.map_cons, List.map_nil, Bool.false_eq_true, ↓reduceIte]
          exact scalar_write_solvency_eq oracle hcol s.world _ (by unfold isScalarSlot; decide) (by decide) _
    | setStructMember name key member expr =>
      simp only [isSolvencyInertStmt] at h
      split at h
      · rename_i haux
        simp only [Bool.and_eq_true, Bool.or_eq_true, beq_iff_eq] at haux
        rcases haux with ⟨hname, rfl⟩
        cases hk : evalExpr oracle escrowFields s key <;>
          cases hv : evalExpr oracle escrowFields s expr
        all_goals try (simp [execStmt, hk, hv, preservesSolvencyState]; done)
        rename_i kval val
        rcases hname with ((rfl | rfl) | rfl) | rfl
        all_goals
          simp only [execStmt, hk, hv, preservesSolvencyState,
            findFieldWriteSlots_usedAttestations, findFieldWriteSlots_workerLastStrikeAt,
            findFieldWriteSlots_workerActiveClaims, findFieldWriteSlots_taskClaimedAt,
            findStructMembers_usedAttestations, findStructMembers_workerLastStrikeAt,
            findStructMembers_workerActiveClaims, findStructMembers_taskClaimedAt,
            fieldIsTransient_usedAttestations, fieldIsTransient_workerLastStrikeAt,
            fieldIsTransient_workerActiveClaims, fieldIsTransient_taskClaimedAt,
            findStructMember, List.find?, beq_self_eq_true,
            writeAddressKeyedMappingPackedWordFieldSlots, writeAddressKeyedMappingPackedWordSlots,
            List.map_cons, List.map_nil, Nat.add_zero, Bool.false_eq_true, ↓reduceIte]
          rw [if_pos (by decide)]; dsimp only
          refine other_slot_modify_solvency_eq oracle s.world _ ?_ ?_ ?_ _
          · exact hcol.aux1_ne_scalar _ kval 5 (by simp [isAuxMap1Base]) (by simp [isScalarSlot])
          · exact fun a => hcol.aux1_ne_withdrawable _ kval a (by simp [isAuxMap1Base])
          · exact fun id off hoff => hcol.aux1_ne_task _ kval id off (by simp [isAuxMap1Base]) hoff
      · split at h
        · rename_i htasks
          simp only [beq_iff_eq] at htasks
          subst htasks
          simp only [Bool.or_eq_true, beq_iff_eq] at h
          cases hk : evalExpr oracle escrowFields s key <;>
            cases hv : evalExpr oracle escrowFields s expr
          all_goals try (simp [execStmt, hk, hv, preservesSolvencyState]; done)
          rename_i kval val
          rcases h with (((((((((((((((((((((rfl | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl) | rfl
          all_goals
            simp only [execStmt, hk, hv, preservesSolvencyState,
              findFieldWriteSlots_tasks, findStructMembers_tasks]
            dsimp only [taskMembers, findStructMember, List.find?]
            simp only [Denote.packedBitsValid, writeAddressKeyedMappingWordFieldSlots,
              writeAddressKeyedMappingPackedWordFieldSlots, writeAddressKeyedMappingPackedWordSlots,
              writeMappingTargets, fieldIsTransient_tasks, List.map_cons, List.map_nil,
              wordNormalize_idem, Bool.false_eq_true, ↓reduceIte]
            first
            | (change SolvencyStateEq oracle s.world
                (s.world.writePhysicalSlots [taskSlot oracle kval _] (Uint256.ofNat val));
               exact task_fullword_nonfinancial_write_solvency_eq oracle hcol s.world kval _ val
                 (by decide) (by decide) (by decide) (by decide) (by decide))
            | (change SolvencyStateEq oracle s.world
                (s.world.modifyPhysicalSlots [taskSlot oracle kval _]
                  (fun current => packedWordWrite current.val val _));
               exact task_packed_nonfinancial_modify_solvency_eq oracle hcol s.world kval _ val _
                 (by decide) (by decide) (by decide) (by decide) (by intro h; cases h <;> decide)
                 (by intro h; cases h <;> decide))
        · cases h
    | setStructMember2 name k1 k2 member expr =>
      simp only [isSolvencyInertStmt, Bool.or_eq_true, Bool.and_eq_true, beq_iff_eq] at h
      cases hk1 : evalExpr oracle escrowFields s k1 <;>
        cases hk2 : evalExpr oracle escrowFields s k2 <;>
        cases hv : evalExpr oracle escrowFields s expr
      all_goals try (simp [execStmt, hk1, hk2, hv, preservesSolvencyState]; done)
      rename_i kv1 kv2 val
      rcases h with ⟨hname, rfl⟩ | ⟨rfl, rfl | rfl⟩
      · rcases hname with rfl | rfl
        all_goals
          simp only [execStmt, hk1, hk2, hv, preservesSolvencyState,
            findFieldWriteSlots_rejectedArtifacts, findFieldWriteSlots_reopenCooldownUntil,
            findStructMembers_rejectedArtifacts, findStructMembers_reopenCooldownUntil,
            fieldIsTransient_rejectedArtifacts, fieldIsTransient_reopenCooldownUntil,
            findStructMember, List.find?, beq_self_eq_true,
            writeAddressKeyedMapping2PackedWordFieldSlots, writeAddressKeyedMapping2PackedWordSlots,
            List.map_cons, List.map_nil, Bool.false_eq_true, ↓reduceIte]
          rw [if_pos (by decide)]; dsimp only
          refine other_slot_modify_solvency_eq oracle s.world _ ?_ ?_ ?_ _
          · exact hcol.aux2_ne_scalar _ kv1 kv2 0 5 (by simp [isAuxMap2Base]) (by decide) (by simp [isScalarSlot])
          · exact fun a => hcol.aux2_ne_withdrawable _ kv1 kv2 0 a (by simp [isAuxMap2Base]) (by decide)
          · exact fun id off hoff => hcol.aux2_ne_task _ kv1 kv2 0 id off (by simp [isAuxMap2Base]) (by decide) hoff
      · have hhh : ("hash" == "hash") = true := rfl
        simp only [execStmt, hk1, hk2, hv, preservesSolvencyState,
          findFieldWriteSlots_workCommits, findStructMembers_workCommits,
          fieldIsTransient_workCommits, writeAddressKeyedMapping2WordFieldSlots,
          writeMappingTargets, findStructMember, List.find?, hhh, List.map_cons, List.map_nil,
          wordNormalize_idem, Bool.false_eq_true, ↓reduceIte]
        exact other_slot_write_solvency_eq oracle s.world _
          (hcol.aux2_ne_scalar 15 kv1 kv2 0 5 (by simp [isAuxMap2Base]) (by decide) (by simp [isScalarSlot]))
          (fun a => hcol.aux2_ne_withdrawable 15 kv1 kv2 0 a (by simp [isAuxMap2Base]) (by decide))
          (fun id off hoff => hcol.aux2_ne_task 15 kv1 kv2 0 id off (by simp [isAuxMap2Base]) (by decide) hoff) _
      · have hhb : ("hash" == "blockNumber") = false := rfl
        have hbb : ("blockNumber" == "blockNumber") = true := rfl
        simp only [execStmt, hk1, hk2, hv, preservesSolvencyState,
          findFieldWriteSlots_workCommits, findStructMembers_workCommits,
          fieldIsTransient_workCommits, writeAddressKeyedMapping2PackedWordFieldSlots,
          writeAddressKeyedMapping2PackedWordSlots, findStructMember, List.find?, hhb, hbb,
          List.map_cons, List.map_nil, Bool.false_eq_true, ↓reduceIte]
        rw [if_pos (by decide)]; dsimp only
        exact other_slot_modify_solvency_eq oracle s.world _
          (hcol.aux2_ne_scalar 15 kv1 kv2 1 5 (by simp [isAuxMap2Base]) (by decide) (by simp [isScalarSlot]))
          (fun a => hcol.aux2_ne_withdrawable 15 kv1 kv2 1 a (by simp [isAuxMap2Base]) (by decide))
          (fun id off hoff => hcol.aux2_ne_task 15 kv1 kv2 1 id off (by simp [isAuxMap2Base]) (by decide) hoff) _
    | ecm mod args =>
      simp only [isSolvencyInertStmt] at h
      cases ht : mod.byteTransport with
      | none => simp [ht] at h
      | some tr =>
        cases tr with
        | yulMemoryCall isStatic resultVar =>
          cases isStatic
          · simp [ht] at h
          · simp only [execStmt, ht]
            cases hex : executeByteYulMemoryCall oracle escrowFields s mod true resultVar args with
            | error _ => simp [preservesSolvencyState]
            | ok res =>
              rcases res with ⟨out, touched⟩
              exact executeByteYulMemoryCall_static_solvency_eq oracle s mod resultVar args out touched hex
        | _ => simp [ht] at h
    | _ => simp [isSolvencyInertStmt] at h

  theorem isSolvencyInertList_sound (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
      (s : DenoteState) (stmts : List Stmt) (h : isSolvencyInertList stmts = true) :
      preservesSolvencyState oracle s.world (execStmtList oracle escrowFields s stmts) := by
    cases stmts with
    | nil => exact SolvencyStateEq.refl oracle s.world
    | cons stmt rest =>
      simp only [isSolvencyInertList, Bool.and_eq_true] at h
      have h1 := isSolvencyInertStmt_sound oracle hcol s stmt h.1
      simp only [execStmtList]
      cases hs : execStmt oracle escrowFields s stmt with
      | «continue» next =>
        dsimp only
        have heq1 : SolvencyStateEq oracle s.world next.world := by
          simpa [preservesSolvencyState, hs] using h1
        have h2 := isSolvencyInertList_sound oracle hcol next rest h.2
        cases hrest : execStmtList oracle escrowFields next rest with
        | «continue» t =>
          rw [hrest] at h2
          exact heq1.trans h2
        | stop t =>
          rw [hrest] at h2
          exact heq1.trans h2
        | «return» v t =>
          rw [hrest] at h2
          exact heq1.trans h2
        | revert => trivial
        | revertWithData _ => trivial
      | stop next => simpa [preservesSolvencyState, hs] using h1
      | «return» v next => simpa [preservesSolvencyState, hs] using h1
      | revert => trivial
      | revertWithData _ => trivial
end


/-! =========================================================================
    SECTION 2B: Fast Linear Symbolic-Execution & Arithmetic Helpers
    ========================================================================= -/

/-- Access the `i`-th function of `shillbotEscrowModel` with static bounds check. -/
def escrowFn (i : Nat) (h : i < shillbotEscrowModel.functions.length := by decide) :
    FunctionSpec :=
  shillbotEscrowModel.functions[i]

theorem escrowFn_mem (i : Nat) (h : i < shillbotEscrowModel.functions.length) :
    escrowFn i h ∈ shillbotEscrowModel.functions :=
  List.getElem_mem h

/-- Non-reverting statement outcome (either `.continue`, `.stop`, or `.return`).
    Declared `inductive` so `whnf` / `isDefEq` can NEVER unfold `NonRevertingOutcome` into
    an eager reduction of `execStmtList` during tactic unification! -/
inductive NonRevertingOutcome : StmtOutcome → Prop where
  | mk_continue (s : DenoteState) : NonRevertingOutcome (.continue s)
  | mk_stop (s : DenoteState) : NonRevertingOutcome (.stop s)
  | mk_return (v : Nat) (s : DenoteState) : NonRevertingOutcome (.return v s)

@[simp] theorem nonRevertingOutcome_continue (s : DenoteState) :
    NonRevertingOutcome (.continue s) ↔ True := ⟨fun _ => trivial, fun _ => .mk_continue s⟩
@[simp] theorem nonRevertingOutcome_stop (s : DenoteState) :
    NonRevertingOutcome (.stop s) ↔ True := ⟨fun _ => trivial, fun _ => .mk_stop s⟩
@[simp] theorem nonRevertingOutcome_return (v : Nat) (s : DenoteState) :
    NonRevertingOutcome (.return v s) ↔ True := ⟨fun _ => trivial, fun _ => .mk_return v s⟩
@[simp] theorem nonRevertingOutcome_revert :
    NonRevertingOutcome .revert ↔ False := by
  constructor
  · intro h; cases h
  · exact False.elim
@[simp] theorem nonRevertingOutcome_revertWithData (bs : List UInt8) :
    NonRevertingOutcome (.revertWithData bs) ↔ False := by
  constructor
  · intro h; cases h
  · exact False.elim

theorem nonReverting_of_finishFrame_success {init : Verity.ContractState}
    {out : StmtOutcome} {res : FrameResult}
    (hobs : finishFrame init out = .ok res) (hsuc : res.success = true) :
    NonRevertingOutcome out := by
  cases out with
  | «continue» s => exact .mk_continue s
  | stop s => exact .mk_stop s
  | «return» v s => exact .mk_return v s
  | revert => simp [finishFrame] at hobs
  | revertWithData _ => simp [finishFrame] at hobs; cases hobs; cases hsuc

/-- Canonical initial `DenoteState` for a `shillbotEscrowModel` frame (both top-level
    `executeBody` with `beginTransaction before` and reentrant frames directly on `world`). -/
def initDenoteState (world : Verity.ContractState) (bindings : Env)
    (byteCalls : ByteCallEnvironment) (immutables : String → Uint256) : DenoteState :=
  { world := world, bindings := bindings, errors := shillbotEscrowModel.errors,
    immutable := immutables, selector := world.selector,
    byteCallAdversary := byteCalls.adversary, byteCallGas := byteCalls.gas,
    selfDelegate := byteCalls.selfDelegate }

theorem executeBody_eq_finishFrame (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env) (body : List Stmt)
    (byteCalls : ByteCallEnvironment) (immutables : String → Uint256) :
    executeBody oracle escrowFields before bindings body shillbotEscrowModel.errors
      (byteCalls := byteCalls) (immutables := immutables) =
    finishFrame (beginTransaction before)
      (execStmtList oracle escrowFields
        (initDenoteState (beginTransaction before) bindings byteCalls immutables) body) := rfl

theorem finishFrame_revert_not_success (init : Verity.ContractState)
    (out : StmtOutcome) (res : FrameResult)
    (hobs : finishFrame init out = .ok res)
    (hrev : ¬ NonRevertingOutcome out) :
    res.success = false := by
  cases hs : res.success with
  | false => rfl
  | true => exact False.elim (hrev (nonReverting_of_finishFrame_success hobs hs))

theorem executeBody_revert_not_success (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env) (body : List Stmt) (res : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hexec : executeBody oracle escrowFields before bindings body shillbotEscrowModel.errors
      (byteCalls := byteCalls) (immutables := immutables) = .ok res)
    (hrev : ¬ NonRevertingOutcome (execStmtList oracle escrowFields
      (initDenoteState (beginTransaction before) bindings byteCalls immutables) body)) :
    res.success = false :=
  finishFrame_revert_not_success (beginTransaction before) _ res hexec hrev

theorem execStmtList_append (oracle : DenoteOracle) (fields : List Field)
    (s : DenoteState) (a b : List Stmt) :
    execStmtList oracle fields s (a ++ b) =
      match execStmtList oracle fields s a with
      | .continue next => execStmtList oracle fields next b
      | out => out := by
  induction a generalizing s with
  | nil => rfl
  | cons stmt rest ih =>
    simp only [List.cons_append, execStmtList]
    cases execStmt oracle fields s stmt <;> simp_all

theorem execStmtList_take_drop (oracle : DenoteOracle) (fields : List Field)
    (s : DenoteState) (body : List Stmt) (k : Nat) :
    execStmtList oracle fields s body =
      match execStmtList oracle fields s (body.take k) with
      | .continue next => execStmtList oracle fields next (body.drop k)
      | out => out := by
  conv_lhs => rw [← List.take_append_drop k body]
  exact execStmtList_append oracle fields s (body.take k) (body.drop k)

theorem execStmtList_requireError_zero_not_nr (oracle : DenoteOracle) (fields : List Field)
    (s : DenoteState) (errName : String) (args : List Expr) (rest : List Stmt) :
    ¬ NonRevertingOutcome
      (execStmtList oracle fields s (.requireError (.literal 0) errName args :: rest)) := by
  simp only [execStmtList, execStmt, evalExpr, wordNormalize, Uint256.val_ofNat,
    Uint256.modulus, UINT256_MODULUS, Nat.zero_mod, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte]
  cases evalExprList oracle fields s args with
  | none => simp
  | some vals =>
    cases hc : customErrorBytes oracle s.errors errName vals <;> simp [hc]

theorem execStmtList_revertEmpty_not_nr (oracle : DenoteOracle) (fields : List Field)
    (s : DenoteState) (rest : List Stmt) :
    ¬ NonRevertingOutcome (execStmtList oracle fields s (.revertEmpty :: rest)) := by
  simp [execStmtList, execStmt]

theorem execStmtList_panicCode_not_nr (oracle : DenoteOracle) (fields : List Field)
    (s : DenoteState) (code : Expr) (rest : List Stmt) :
    ¬ NonRevertingOutcome (execStmtList oracle fields s (.panicCode code :: rest)) := by
  simp only [execStmtList, execStmt]
  cases evalExpr oracle fields s code <;> simp

theorem execStmtList_panic_not_nr (oracle : DenoteOracle) (fields : List Field)
    (s : DenoteState) (code : PanicCode) (rest : List Stmt) :
    ¬ NonRevertingOutcome (execStmtList oracle fields s (.panic code :: rest)) := by
  simp [execStmtList, execStmt]

/-- Forward-stepping lemma for `.letVar`. -/
theorem step_letVar {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {name : String} {e : Expr} {rest : List Stmt} {v : Nat}
    (hv : evalExpr oracle fields s e = some v) :
    execStmtList oracle fields s (.letVar name e :: rest) =
      execStmtList oracle fields { s with bindings := bindValue s.bindings name v } rest := by
  simp only [execStmtList, execStmt, hv]

/-- Forward-stepping lemma for `.assignVar`. -/
theorem step_assignVar {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {name : String} {e : Expr} {rest : List Stmt} {v : Nat}
    (hv : evalExpr oracle fields s e = some v) :
    execStmtList oracle fields s (.assignVar name e :: rest) =
      execStmtList oracle fields { s with bindings := bindValue s.bindings name v } rest := by
  simp only [execStmtList, execStmt, hv]

/-- Forward-stepping lemma for `.ite c [.requireError (.literal 0) err args] [] :: rest`. -/
theorem step_ite_requireError {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {c : Expr} {err : String} {args : List Expr} {rest : List Stmt} {v : Nat}
    (hv : evalExpr oracle fields s c = some v)
    (hnr : NonRevertingOutcome
      (execStmtList oracle fields s (.ite c [.requireError (.literal 0) err args] [] :: rest))) :
    v = 0 ∧
    execStmtList oracle fields s (.ite c [.requireError (.literal 0) err args] [] :: rest) =
      execStmtList oracle fields s rest := by
  by_cases hv0 : v = 0
  · subst hv0
    refine ⟨rfl, ?_⟩
    simp only [execStmtList, execStmt, hv, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte]
  · exfalso
    have hbne : (v != 0) = true := bne_iff_ne.mpr hv0
    simp only [execStmtList, execStmt, hv, hbne, ↓reduceIte, evalExpr, wordNormalize,
      Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.zero_mod,
      bne_self_eq_false, Bool.false_eq_true] at hnr
    cases hargs : evalExprList oracle fields s args with
    | none => simp [hargs] at hnr
    | some vals =>
      cases hc : customErrorBytes oracle s.errors err vals <;>
        simp [hargs, hc] at hnr

theorem lookup_bind_same' (env : Env) (name : String) (v : Nat) :
    lookupValue (bindValue env name v) name = v := by
  simp [lookupValue, bindValue]

theorem lookup_bind_other' (env : Env) (name key : String) (v : Nat) (h : name ≠ key) :
    lookupValue (bindValue env name v) key = lookupValue env key := by
  induction env with
  | nil => simp [lookupValue, bindValue, h]
  | cons e es ih =>
    rcases e with ⟨n, x⟩
    by_cases hn : n = name
    · subst n; simpa [lookupValue, bindValue, h] using ih
    · by_cases hk : n = key
      · subst n; simp [lookupValue, bindValue, h, Ne.symm h]
      · simpa [lookupValue, bindValue, h, hn, hk] using ih

/-- Forward-stepping lemma for `.ite c [] [.revertEmpty] :: rest` (ABI scalar guard). -/
theorem step_ite_revertEmpty {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {c : Expr} {rest : List Stmt} {v : Nat}
    (hv : evalExpr oracle fields s c = some v)
    (hnr : NonRevertingOutcome (execStmtList oracle fields s (.ite c [] [.revertEmpty] :: rest))) :
    v ≠ 0 ∧
    execStmtList oracle fields s (.ite c [] [.revertEmpty] :: rest) =
      execStmtList oracle fields s rest := by
  by_cases hv0 : v = 0
  · subst hv0
    exfalso
    simp only [execStmtList, execStmt, hv, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte] at hnr
    cases hnr
  · refine ⟨hv0, ?_⟩
    have hbne : (v != 0) = true := bne_iff_ne.mpr hv0
    simp only [execStmtList, execStmt, hv, hbne, ↓reduceIte]

/-- Forward-stepping lemma for `.ite c [] [.panicCode code] :: rest` (enum/assert guard). -/
theorem step_ite_panicCode {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {c code : Expr} {rest : List Stmt} {v : Nat}
    (hv : evalExpr oracle fields s c = some v)
    (hnr : NonRevertingOutcome (execStmtList oracle fields s (.ite c [] [.panicCode code] :: rest))) :
    v ≠ 0 ∧
    execStmtList oracle fields s (.ite c [] [.panicCode code] :: rest) =
      execStmtList oracle fields s rest := by
  by_cases hv0 : v = 0
  · subst hv0
    exfalso
    simp only [execStmtList, execStmt, hv, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte] at hnr
    cases hc : evalExpr oracle fields s code <;> simp [hc] at hnr
  · refine ⟨hv0, ?_⟩
    have hbne : (v != 0) = true := bne_iff_ne.mpr hv0
    simp only [execStmtList, execStmt, hv, hbne, ↓reduceIte]

/-- Forward-stepping lemma for `.ite c [.panic code] [.assignVar out expr] :: rest`. -/
theorem step_ite_checked_assign {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {c expr : Expr} {code : PanicCode} {out : String} {rest : List Stmt} {v : Nat}
    (hv : evalExpr oracle fields s c = some v)
    (hnr : NonRevertingOutcome
      (execStmtList oracle fields s (.ite c [.panic code] [.assignVar out expr] :: rest))) :
    v = 0 ∧
    execStmtList oracle fields s (.ite c [.panic code] [.assignVar out expr] :: rest) =
      execStmtList oracle fields s (.assignVar out expr :: rest) := by
  by_cases hv0 : v = 0
  · subst hv0
    refine ⟨rfl, ?_⟩
    simp only [execStmtList, execStmt, hv, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte]
    cases evalExpr oracle fields s expr <;> rfl
  · exfalso
    have hbne : (v != 0) = true := bne_iff_ne.mpr hv0
    simp only [execStmtList, execStmt, hv, hbne, ↓reduceIte] at hnr
    cases hnr

/-- Opaque-depth-1 `DenoteState` wrapper preventing nested `{ { s with ... } with ... }` term blowup. -/
def setWB (s : DenoteState) (w : Verity.ContractState) (b : Env) : DenoteState :=
  { s with world := w, bindings := b }

@[simp] theorem setWB_world (s : DenoteState) (w : Verity.ContractState) (b : Env) :
    (setWB s w b).world = w := rfl
@[simp] theorem setWB_bindings (s : DenoteState) (w : Verity.ContractState) (b : Env) :
    (setWB s w b).bindings = b := rfl
@[simp] theorem setWB_selector (s : DenoteState) (w : Verity.ContractState) (b : Env) :
    (setWB s w b).selector = s.selector := rfl
@[simp] theorem setWB_byteCallAdversary (s : DenoteState) (w : Verity.ContractState) (b : Env) :
    (setWB s w b).byteCallAdversary = s.byteCallAdversary := rfl
@[simp] theorem setWB_byteCallGas (s : DenoteState) (w : Verity.ContractState) (b : Env) :
    (setWB s w b).byteCallGas = s.byteCallGas := rfl
@[simp] theorem setWB_errors (s : DenoteState) (w : Verity.ContractState) (b : Env) :
    (setWB s w b).errors = s.errors := rfl

@[simp] theorem storage_writePhysicalMemoryValue (w : Verity.ContractState) (off : Nat) (v : Uint256) (slot : Nat) :
    (w.writePhysicalMemoryValue off v).storage slot = w.storage slot := rfl
@[simp] theorem sender_writePhysicalMemoryValue (w : Verity.ContractState) (off : Nat) (v : Uint256) :
    (w.writePhysicalMemoryValue off v).sender = w.sender := rfl
@[simp] theorem selfBalance_writePhysicalMemoryValue (w : Verity.ContractState) (off : Nat) (v : Uint256) :
    (w.writePhysicalMemoryValue off v).selfBalance = w.selfBalance := rfl

theorem setWB_self (s : DenoteState) : setWB s s.world s.bindings = s := by
  cases s; rfl

/-! ### Compositional `evalExpr` Combinators (no premature `evalExpr` unfolding) -/

theorem evalExpr_literal (o : DenoteOracle) (f : List Field) (s : DenoteState) (n : Nat) :
    evalExpr o f s (.literal n) = some (wordNormalize n) := rfl
theorem evalExpr_literal_lt (o : DenoteOracle) (f : List Field) (s : DenoteState) {n : Nat}
    (h : n < 2 ^ 256 := by decide) :
    evalExpr o f s (.literal n) = some n := by
  simp only [evalExpr, wordNormalize, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
    Nat.mod_eq_of_lt h]
theorem evalExpr_localVar (o : DenoteOracle) (f : List Field) (s : DenoteState) (x : String) :
    evalExpr o f s (.localVar x) = some (lookupValue s.bindings x) := rfl
theorem evalExpr_param (o : DenoteOracle) (f : List Field) (s : DenoteState) (x : String) :
    evalExpr o f s (.param x) = some (lookupValue s.bindings x) := rfl
theorem evalExpr_caller (o : DenoteOracle) (f : List Field) (s : DenoteState) :
    evalExpr o f s .caller = some s.world.sender.val := rfl
theorem evalExpr_msgValue (o : DenoteOracle) (f : List Field) (s : DenoteState) :
    evalExpr o f s .msgValue = some s.world.msgValue.val := rfl
theorem evalExpr_blockTimestamp (o : DenoteOracle) (f : List Field) (s : DenoteState) :
    evalExpr o f s .blockTimestamp = some s.world.blockTimestamp.val := rfl
theorem evalExpr_calldataload {o f s a va} (ha : evalExpr o f s a = some va) :
    evalExpr o f s (.calldataload a) = some (calldataloadWord s.selector s.world.calldata va) := by
  simp only [evalExpr, ha, Bind.bind, Option.bind]
theorem evalExpr_mload {o f s a va} (ha : evalExpr o f s a = some va) :
    evalExpr o f s (.mload a) = some (s.world.memory va).val := by
  simp only [evalExpr, ha, Bind.bind, Option.bind]

/-- Step past an `ite` whose condition is nonzero and whose `then`-branch reverts. -/
theorem step_ite_true_not_nr {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {c : Expr} {t e rest : List Stmt} {v : Nat}
    (hc : evalExpr oracle fields s c = some v) (hv : v ≠ 0)
    (hrev : ¬ NonRevertingOutcome (execStmtList oracle fields s t)) :
    ¬ NonRevertingOutcome (execStmtList oracle fields s (.ite c t e :: rest)) := by
  have hbne : (v != 0) = true := bne_iff_ne.mpr hv
  simp only [execStmtList, execStmt, hc, hbne, ↓reduceIte]
  cases ht : execStmtList oracle fields s t with
  | «continue» _ => exact False.elim (hrev (by rw [ht]; exact .mk_continue _))
  | stop _ => exact False.elim (hrev (by rw [ht]; exact .mk_stop _))
  | «return» _ _ => exact False.elim (hrev (by rw [ht]; exact .mk_return _ _))
  | revert => simp
  | revertWithData _ => simp
theorem evalExpr_bitAnd {o f s a b va vb} (ha : evalExpr o f s a = some va) (hb : evalExpr o f s b = some vb) :
    evalExpr o f s (.bitAnd a b) = some (Uint256.and (Uint256.ofNat va) (Uint256.ofNat vb)).val := by
  simp only [evalExpr, ha, hb, Bind.bind, Option.bind]; rfl
theorem evalExpr_eq {o f s a b va vb} (ha : evalExpr o f s a = some va) (hb : evalExpr o f s b = some vb) :
    evalExpr o f s (.eq a b) = some (boolWord (decide (va = vb))) := by
  simp only [evalExpr, ha, hb, Bind.bind, Option.bind]; rfl
theorem evalExpr_logicalNot {o f s a va} (ha : evalExpr o f s a = some va) :
    evalExpr o f s (.logicalNot a) = some (boolWord (decide (va = 0))) := by
  simp only [evalExpr, ha, Bind.bind, Option.bind]; rfl
theorem evalExpr_lt {o f s a b va vb} (ha : evalExpr o f s a = some va) (hb : evalExpr o f s b = some vb) :
    evalExpr o f s (.lt a b) = some (boolWord (decide (va < vb))) := by
  simp only [evalExpr, ha, hb, Bind.bind, Option.bind]; rfl
theorem evalExpr_le {o f s a b va vb} (ha : evalExpr o f s a = some va) (hb : evalExpr o f s b = some vb) :
    evalExpr o f s (.le a b) = some (boolWord (decide (va ≤ vb))) := by
  simp only [evalExpr, ha, hb, Bind.bind, Option.bind]; rfl
theorem evalExpr_gt {o f s a b va vb} (ha : evalExpr o f s a = some va) (hb : evalExpr o f s b = some vb) :
    evalExpr o f s (.gt a b) = some (boolWord (decide (va > vb))) := by
  simp only [evalExpr, ha, hb, Bind.bind, Option.bind]; rfl
theorem evalExpr_ge {o f s a b va vb} (ha : evalExpr o f s a = some va) (hb : evalExpr o f s b = some vb) :
    evalExpr o f s (.ge a b) = some (boolWord (decide (va ≥ vb))) := by
  simp only [evalExpr, ha, hb, Bind.bind, Option.bind]; rfl
theorem evalExpr_add {o f s a b va vb} (ha : evalExpr o f s a = some va) (hb : evalExpr o f s b = some vb) :
    evalExpr o f s (.add a b) = some (Uint256.ofNat va + Uint256.ofNat vb).val := by
  simp only [evalExpr, ha, hb, Bind.bind, Option.bind]; rfl
theorem evalExpr_sub {o f s a b va vb} (ha : evalExpr o f s a = some va) (hb : evalExpr o f s b = some vb) :
    evalExpr o f s (.sub a b) = some (Uint256.ofNat va - Uint256.ofNat vb).val := by
  simp only [evalExpr, ha, hb, Bind.bind, Option.bind]; rfl

/-- O(1)-state-size forward-stepping lemma for `.letVar` (infers `w, b, name, e, rest` from `hnr`). -/
theorem step_letVar_wb {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {name : String} {e : Expr} {rest : List Stmt} {v : Nat}
    (_hnr : NonRevertingOutcome (execStmtList oracle fields (setWB s w b) (.letVar name e :: rest)))
    (hv : evalExpr oracle fields (setWB s w b) e = some v) :
    ∃ b',
      lookupValue b' name = v ∧
      (∀ k, k ≠ name → lookupValue b' k = lookupValue b k) ∧
      execStmtList oracle fields (setWB s w b) (.letVar name e :: rest) =
        execStmtList oracle fields (setWB s w b') rest := by
  refine ⟨bindValue b name v, lookup_bind_same' b name v,
    fun k hk => lookup_bind_other' b name k v (Ne.symm hk), ?_⟩
  simp only [execStmtList, execStmt, hv]; rfl

/-- O(1)-state-size forward-stepping lemma for `.assignVar` (infers `w, b, name, e, rest` from `hnr`). -/
theorem step_assignVar_wb {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {name : String} {e : Expr} {rest : List Stmt} {v : Nat}
    (_hnr : NonRevertingOutcome (execStmtList oracle fields (setWB s w b) (.assignVar name e :: rest)))
    (hv : evalExpr oracle fields (setWB s w b) e = some v) :
    ∃ b',
      lookupValue b' name = v ∧
      (∀ k, k ≠ name → lookupValue b' k = lookupValue b k) ∧
      execStmtList oracle fields (setWB s w b) (.assignVar name e :: rest) =
        execStmtList oracle fields (setWB s w b') rest := by
  refine ⟨bindValue b name v, lookup_bind_same' b name v,
    fun k hk => lookup_bind_other' b name k v (Ne.symm hk), ?_⟩
  simp only [execStmtList, execStmt, hv]; rfl

/-- O(1)-state-size forward-stepping lemma for short-circuit `&&`:
    `.ite c [.assignVar out rhs] [] :: rest`. -/
theorem step_ite_assignVar_wb {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {c rhs : Expr} {out : String} {rest : List Stmt} {cv rv : Nat}
    (_hnr : NonRevertingOutcome (execStmtList oracle fields (setWB s w b)
      (.ite c [.assignVar out rhs] [] :: rest)))
    (hc : evalExpr oracle fields (setWB s w b) c = some cv)
    (hr : cv ≠ 0 → evalExpr oracle fields (setWB s w b) rhs = some rv) :
    ∃ b',
      lookupValue b' out = (if cv ≠ 0 then rv else lookupValue b out) ∧
      (∀ k, k ≠ out → lookupValue b' k = lookupValue b k) ∧
      execStmtList oracle fields (setWB s w b) (.ite c [.assignVar out rhs] [] :: rest) =
        execStmtList oracle fields (setWB s w b') rest := by
  by_cases hcv : cv ≠ 0
  · have hbne : (cv != 0) = true := bne_iff_ne.mpr hcv
    refine ⟨bindValue b out rv, by simp [hcv, lookup_bind_same'],
      fun k hk => lookup_bind_other' b out k rv (Ne.symm hk), ?_⟩
    simp only [execStmtList, execStmt, hc, hbne, ↓reduceIte, hr hcv]; rfl
  · have hcv0 : cv = 0 := Classical.not_not.mp hcv
    subst hcv0
    refine ⟨b, by simp, fun _ _ => rfl, ?_⟩
    simp only [execStmtList, execStmt, hc, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte]

/-- O(1)-state-size forward-stepping lemma for short-circuit `||`:
    `.ite c [] [.assignVar out rhs] :: rest`. -/
theorem step_ite_else_assignVar_wb {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {c rhs : Expr} {out : String} {rest : List Stmt} {cv rv : Nat}
    (_hnr : NonRevertingOutcome (execStmtList oracle fields (setWB s w b)
      (.ite c [] [.assignVar out rhs] :: rest)))
    (hc : evalExpr oracle fields (setWB s w b) c = some cv)
    (hr : cv = 0 → evalExpr oracle fields (setWB s w b) rhs = some rv) :
    ∃ b',
      lookupValue b' out = (if cv = 0 then rv else lookupValue b out) ∧
      (∀ k, k ≠ out → lookupValue b' k = lookupValue b k) ∧
      execStmtList oracle fields (setWB s w b) (.ite c [] [.assignVar out rhs] :: rest) =
        execStmtList oracle fields (setWB s w b') rest := by
  by_cases hcv : cv = 0
  · subst hcv
    refine ⟨bindValue b out rv, by simp [lookup_bind_same'],
      fun k hk => lookup_bind_other' b out k rv (Ne.symm hk), ?_⟩
    simp only [execStmtList, execStmt, hc, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte, hr rfl]; rfl
  · have hbne : (cv != 0) = true := bne_iff_ne.mpr hcv
    refine ⟨b, by simp [hcv], fun _ _ => rfl, ?_⟩
    simp only [execStmtList, execStmt, hc, hbne, ↓reduceIte]

/-- O(1)-state-size forward-stepping lemma for `.ite c [.panic code] [.assignVar out expr] :: rest`. -/
theorem step_ite_checked_assign_wb {oracle : DenoteOracle} {fields : List Field} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {c expr : Expr} {code : PanicCode} {out : String}
    {rest : List Stmt} {cv rv : Nat}
    (hnr : NonRevertingOutcome (execStmtList oracle fields (setWB s w b)
      (.ite c [.panic code] [.assignVar out expr] :: rest)))
    (hc : evalExpr oracle fields (setWB s w b) c = some cv)
    (hr : cv = 0 → evalExpr oracle fields (setWB s w b) expr = some rv) :
    cv = 0 ∧
    ∃ b',
      lookupValue b' out = rv ∧
      (∀ k, k ≠ out → lookupValue b' k = lookupValue b k) ∧
      execStmtList oracle fields (setWB s w b) (.ite c [.panic code] [.assignVar out expr] :: rest) =
        execStmtList oracle fields (setWB s w b') rest := by
  obtain ⟨h0, hite⟩ := step_ite_checked_assign hc hnr
  rw [hite] at hnr
  obtain ⟨b', hsame, hother, hstep⟩ := step_assignVar_wb hnr (hr h0)
  exact ⟨h0, b', hsame, hother, by rw [hite, hstep]⟩

/-- Bitwise-mask arithmetic helpers. -/
theorem bitAnd_mask_eq {x w : Nat} (hw : w ≤ 256) (hx : x < 2 ^ w) :
    (Uint256.and (Uint256.ofNat x) (Uint256.ofNat (2 ^ w - 1))).val = x := by
  have hx256 : x < 2 ^ 256 := Nat.lt_of_lt_of_le hx (Nat.pow_le_pow_right (by decide) hw)
  have hm256 : 2 ^ w - 1 < 2 ^ 256 := by
    have : 2 ^ w ≤ 2 ^ 256 := Nat.pow_le_pow_right (by decide) hw
    have : 0 < 2 ^ w := Nat.pow_pos (by decide)
    omega
  simp only [Uint256.and, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
    Nat.mod_eq_of_lt hx256, Nat.mod_eq_of_lt hm256]
  rw [Nat.land_eq, Nat.and_two_pow_sub_one_eq_mod, Nat.mod_eq_of_lt hx, Nat.mod_eq_of_lt hx256]

theorem bitAnd_addrMask_eq {x : Nat} (hx : x < 2 ^ 160) :
    (Uint256.and (Uint256.ofNat x) (Uint256.ofNat addrMask)).val = x :=
  bitAnd_mask_eq (w := 160) (by decide) hx

theorem bitAnd_u128Mask_eq {x : Nat} (hx : x < 2 ^ 128) :
    (Uint256.and (Uint256.ofNat x) (Uint256.ofNat u128Mask)).val = x :=
  bitAnd_mask_eq (w := 128) (by decide) hx

theorem bitAnd_u64Mask_eq {x : Nat} (hx : x < 2 ^ 64) :
    (Uint256.and (Uint256.ofNat x) (Uint256.ofNat u64Mask)).val = x :=
  bitAnd_mask_eq (w := 64) (by decide) hx

theorem bitAnd_u8Mask_eq {x : Nat} (hx : x < 2 ^ 8) :
    (Uint256.and (Uint256.ofNat x) (Uint256.ofNat 255)).val = x :=
  bitAnd_mask_eq (w := 8) (by decide) hx

theorem bitAnd_mask_lt (x w : Nat) (hw : w ≤ 256) :
    (Uint256.and (Uint256.ofNat x) (Uint256.ofNat (2 ^ w - 1))).val < 2 ^ w := by
  have hm256 : 2 ^ w - 1 < 2 ^ 256 := by
    have : 2 ^ w ≤ 2 ^ 256 := Nat.pow_le_pow_right (by decide) hw
    have : 0 < 2 ^ w := Nat.pow_pos (by decide)
    omega
  have hle : (Uint256.and (Uint256.ofNat x) (Uint256.ofNat (2 ^ w - 1))).val ≤ 2 ^ w - 1 := by
    simp only [Uint256.and, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
      Nat.mod_eq_of_lt hm256]
    exact Nat.le_trans (Nat.mod_le _ _) Nat.and_le_right
  have hpos : 0 < 2 ^ w := Nat.pow_pos (by decide)
  omega

theorem bitAnd_addrMask_lt (x : Nat) :
    (Uint256.and (Uint256.ofNat x) (Uint256.ofNat addrMask)).val < 2 ^ 160 :=
  bitAnd_mask_lt x 160 (by decide)

theorem bitAnd_u128Mask_lt (x : Nat) :
    (Uint256.and (Uint256.ofNat x) (Uint256.ofNat u128Mask)).val < 2 ^ 128 :=
  bitAnd_mask_lt x 128 (by decide)

theorem bitAnd_u64Mask_lt (x : Nat) :
    (Uint256.and (Uint256.ofNat x) (Uint256.ofNat u64Mask)).val < 2 ^ 64 :=
  bitAnd_mask_lt x 64 (by decide)

theorem wordNormalize_lt (n : Nat) (h : n < 2 ^ 256) : wordNormalize n = n :=
  Nat.mod_eq_of_lt h

theorem checked_add_no_overflow {a b : Nat} (ha : a < 2 ^ 256) (hb : b < 2 ^ 256)
    (hnotlt : ¬((Uint256.ofNat a + Uint256.ofNat b).val < a)) :
    a + b < 2 ^ 256 ∧ (Uint256.ofNat a + Uint256.ofNat b).val = a + b := by
  have hval : (Uint256.ofNat a + Uint256.ofNat b).val = (a + b) % 2 ^ 256 := by
    change ((a % 2 ^ 256) + (b % 2 ^ 256)) % 2 ^ 256 = (a + b) % 2 ^ 256
    rw [Nat.mod_eq_of_lt ha, Nat.mod_eq_of_lt hb]
  rw [hval] at hnotlt ⊢
  by_cases hlt : a + b < 2 ^ 256
  · exact ⟨hlt, Nat.mod_eq_of_lt hlt⟩
  · exfalso
    have hmod : (a + b) % 2 ^ 256 = a + b - 2 ^ 256 := by
      have h1 : a + b = (a + b - 2 ^ 256) + 2 ^ 256 := by omega
      have h2 : a + b - 2 ^ 256 < 2 ^ 256 := by omega
      conv_lhs => rw [h1]
      rw [Nat.add_mod_right, Nat.mod_eq_of_lt h2]
    omega

/-! ### Pre-computed `findStructMember` and `evalExpr` Lemmas -/

theorem findFieldWithResolvedSlot_withdrawable :
    findFieldWithResolvedSlot escrowFields "withdrawable" =
      some ({ name := "withdrawable",
              ty := .mappingStruct .address [{ name := "__solidity_value", ty := .uint256, wordOffset := 0, packed := none }],
              slot := some 2, isTransient := false, packedBits := none }, 2) := rfl

theorem findFieldWithResolvedSlot_tasks :
    findFieldWithResolvedSlot escrowFields "_tasks" =
      some ({ name := "_tasks", ty := .mappingStruct .uint256 taskMembers,
              slot := some 4, isTransient := false, packedBits := none }, 4) := rfl

theorem findTaskMember_client :
    findStructMember taskMembers "client" =
      some { name := "client", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 160 } } := rfl
theorem findTaskMember_worker :
    findStructMember taskMembers "worker" =
      some { name := "worker", ty := .uint256, wordOffset := 1, packed := some { offset := 0, width := 160 } } := rfl
theorem findTaskMember_state :
    findStructMember taskMembers "state" =
      some { name := "state", ty := .uint256, wordOffset := 1, packed := some { offset := 160, width := 8 } } := rfl
theorem findTaskMember_verificationKind :
    findStructMember taskMembers "verificationKind" =
      some { name := "verificationKind", ty := .uint256, wordOffset := 1, packed := some { offset := 168, width := 8 } } := rfl
theorem findTaskMember_requiresApproval :
    findStructMember taskMembers "requiresApproval" =
      some { name := "requiresApproval", ty := .uint256, wordOffset := 1, packed := some { offset := 176, width := 8 } } := rfl
theorem findTaskMember_escrowWei :
    findStructMember taskMembers "escrowWei" =
      some { name := "escrowWei", ty := .uint256, wordOffset := 2, packed := some { offset := 0, width := 128 } } := rfl
theorem findTaskMember_paymentWei :
    findStructMember taskMembers "paymentWei" =
      some { name := "paymentWei", ty := .uint256, wordOffset := 9, packed := some { offset := 0, width := 128 } } := rfl
theorem findTaskMember_feeWei :
    findStructMember taskMembers "feeWei" =
      some { name := "feeWei", ty := .uint256, wordOffset := 9, packed := some { offset := 128, width := 128 } } := rfl
theorem findTaskMember_challenger :
    findStructMember taskMembers "challenger" =
      some { name := "challenger", ty := .uint256, wordOffset := 10, packed := some { offset := 0, width := 160 } } := rfl
theorem findTaskMember_bondWei :
    findStructMember taskMembers "bondWei" =
      some { name := "bondWei", ty := .uint256, wordOffset := 11, packed := some { offset := 0, width := 128 } } := rfl
theorem findTaskMember_challengeDeadline :
    findStructMember taskMembers "challengeDeadline" =
      some { name := "challengeDeadline", ty := .uint256, wordOffset := 7, packed := some { offset := 192, width := 64 } } := rfl
theorem findTaskMember_resolutionDeadline :
    findStructMember taskMembers "resolutionDeadline" =
      some { name := "resolutionDeadline", ty := .uint256, wordOffset := 8, packed := some { offset := 0, width := 64 } } := rfl

theorem evalExpr_storage_owner (oracle : DenoteOracle) (s : DenoteState) :
    evalExpr oracle escrowFields s (.storage "_owner") = some (ownerAddr s.world) := by
  simp only [evalExpr, findFieldWithResolvedSlot_owner, readFieldWord,
    Bool.false_eq_true, ↓reduceIte, wordNormalize_lt 0 (by decide),
    Verity.ContractState.readSlot, ownerAddr, readPacked]

theorem evalExpr_storage_pendingOwner (oracle : DenoteOracle) (s : DenoteState) :
    evalExpr oracle escrowFields s (.storage "_pendingOwner") = some (pendingOwnerAddr s.world) := by
  simp only [evalExpr, findFieldWithResolvedSlot_pendingOwner, readFieldWord,
    Bool.false_eq_true, ↓reduceIte, wordNormalize_lt 1 (by decide),
    Verity.ContractState.readSlot, pendingOwnerAddr, readPacked]

theorem evalExpr_storage_paused (oracle : DenoteOracle) (s : DenoteState) :
    evalExpr oracle escrowFields s (.storage "_paused") = some (pausedVal s.world) := by
  simp only [evalExpr, findFieldWithResolvedSlot_paused, readFieldWord,
    Bool.false_eq_true, ↓reduceIte, wordNormalize_lt 3 (by decide),
    Verity.ContractState.readSlot, pausedVal, readPacked]

theorem evalExpr_storage_authorizedSigner (oracle : DenoteOracle) (s : DenoteState) :
    evalExpr oracle escrowFields s (.storage "_authorizedSigner") =
      some (authorizedSignerAddr s.world) := by
  simp only [evalExpr, findFieldWithResolvedSlot_authorizedSigner, readFieldWord,
    Bool.false_eq_true, ↓reduceIte, wordNormalize_lt 3 (by decide),
    Verity.ContractState.readSlot, authorizedSignerAddr, readPacked]

theorem evalExpr_storage_nextTaskId (oracle : DenoteOracle) (s : DenoteState) :
    evalExpr oracle escrowFields s (.storage "nextTaskId") = some (nextTaskIdVal s.world) := by
  simp only [evalExpr, findFieldWithResolvedSlot_nextTaskId, readFieldWord,
    Bool.false_eq_true, ↓reduceIte, wordNormalize_lt 5 (by decide),
    Verity.ContractState.readSlot, nextTaskIdVal, readPacked]

theorem evalExpr_storage_treasury (oracle : DenoteOracle) (s : DenoteState) :
    evalExpr oracle escrowFields s (.storage "treasury") = some (treasuryAddr s.world) := by
  simp only [evalExpr, findFieldWithResolvedSlot_treasury, readFieldWord,
    Bool.false_eq_true, ↓reduceIte, wordNormalize_lt 8 (by decide),
    Verity.ContractState.readSlot, treasuryAddr, readPacked]

theorem evalExpr_storage_maxEscrowWei (oracle : DenoteOracle) (s : DenoteState) :
    evalExpr oracle escrowFields s (.storage "maxEscrowWei") = some (maxEscrowVal s.world) := by
  simp only [evalExpr, findFieldWithResolvedSlot_maxEscrowWei, readFieldWord,
    Bool.false_eq_true, ↓reduceIte, wordNormalize_lt 10 (by decide),
    Verity.ContractState.readSlot, maxEscrowVal, readPacked]

theorem evalExpr_structMember_withdrawable (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "withdrawable" keyExpr "__solidity_value") =
      some (withdrawableVal oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_withdrawable,
    findStructMembers_withdrawable, findStructMember, List.find?, beq_self_eq_true,
    readFieldWord, Bool.false_eq_true, ↓reduceIte, Nat.add_zero, wordNormalize_idem,
    Verity.ContractState.readSlot, withdrawableVal, withdrawableSlot]

theorem evalExpr_structMember_tasks_client (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "_tasks" keyExpr "client") =
      some (taskClient oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_tasks,
    findStructMembers_tasks, findTaskMember_client, readFieldWord, Bool.false_eq_true, ↓reduceIte,
    wordNormalize_idem, Verity.ContractState.readSlot, taskClient, taskSlot, readPacked]

theorem evalExpr_structMember_tasks_worker (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "_tasks" keyExpr "worker") =
      some (taskWorker oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_tasks,
    findStructMembers_tasks, findTaskMember_worker, readFieldWord, Bool.false_eq_true, ↓reduceIte,
    wordNormalize_idem, Verity.ContractState.readSlot, taskWorker, taskSlot, readPacked]

theorem evalExpr_structMember_tasks_state (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "_tasks" keyExpr "state") =
      some (taskState oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_tasks,
    findStructMembers_tasks, findTaskMember_state, readFieldWord, Bool.false_eq_true, ↓reduceIte,
    wordNormalize_idem, Verity.ContractState.readSlot, taskState, taskSlot, readPacked]

theorem evalExpr_structMember_tasks_verificationKind (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "_tasks" keyExpr "verificationKind") =
      some (taskVerificationKind oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_tasks,
    findStructMembers_tasks, findTaskMember_verificationKind, readFieldWord, Bool.false_eq_true,
    ↓reduceIte, wordNormalize_idem, Verity.ContractState.readSlot,
    taskVerificationKind, taskSlot, readPacked]

theorem evalExpr_structMember_tasks_requiresApproval (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "_tasks" keyExpr "requiresApproval") =
      some (taskRequiresApproval oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_tasks,
    findStructMembers_tasks, findTaskMember_requiresApproval, readFieldWord, Bool.false_eq_true,
    ↓reduceIte, wordNormalize_idem, Verity.ContractState.readSlot,
    taskRequiresApproval, taskSlot, readPacked]

theorem evalExpr_structMember_tasks_escrowWei (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "_tasks" keyExpr "escrowWei") =
      some (taskEscrow oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_tasks,
    findStructMembers_tasks, findTaskMember_escrowWei, readFieldWord, Bool.false_eq_true,
    ↓reduceIte, wordNormalize_idem, Verity.ContractState.readSlot, taskEscrow, taskSlot, readPacked]

theorem evalExpr_structMember_tasks_paymentWei (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "_tasks" keyExpr "paymentWei") =
      some (taskPayment oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_tasks,
    findStructMembers_tasks, findTaskMember_paymentWei, readFieldWord, Bool.false_eq_true,
    ↓reduceIte, wordNormalize_idem, Verity.ContractState.readSlot, taskPayment, taskSlot, readPacked]

theorem evalExpr_structMember_tasks_feeWei (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "_tasks" keyExpr "feeWei") =
      some (taskFee oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_tasks,
    findStructMembers_tasks, findTaskMember_feeWei, readFieldWord, Bool.false_eq_true,
    ↓reduceIte, wordNormalize_idem, Verity.ContractState.readSlot, taskFee, taskSlot, readPacked]

theorem evalExpr_structMember_tasks_challenger (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "_tasks" keyExpr "challenger") =
      some (taskChallenger oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_tasks,
    findStructMembers_tasks, findTaskMember_challenger, readFieldWord, Bool.false_eq_true,
    ↓reduceIte, wordNormalize_idem, Verity.ContractState.readSlot, taskChallenger, taskSlot, readPacked]

theorem evalExpr_structMember_tasks_bondWei (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "_tasks" keyExpr "bondWei") =
      some (taskBond oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_tasks,
    findStructMembers_tasks, findTaskMember_bondWei, readFieldWord, Bool.false_eq_true,
    ↓reduceIte, wordNormalize_idem, Verity.ContractState.readSlot, taskBond, taskSlot, readPacked]

theorem evalExpr_structMember_tasks_challengeDeadline (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "_tasks" keyExpr "challengeDeadline") =
      some (taskChallengeDeadline oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_tasks,
    findStructMembers_tasks, findTaskMember_challengeDeadline, readFieldWord, Bool.false_eq_true,
    ↓reduceIte, wordNormalize_idem, Verity.ContractState.readSlot,
    taskChallengeDeadline, taskSlot, readPacked]

theorem evalExpr_structMember_tasks_resolutionDeadline (oracle : DenoteOracle) (s : DenoteState)
    (keyExpr : Expr) (k : Nat) (hk : evalExpr oracle escrowFields s keyExpr = some k) :
    evalExpr oracle escrowFields s (.structMember "_tasks" keyExpr "resolutionDeadline") =
      some (taskResolutionDeadline oracle s.world k) := by
  simp only [evalExpr, hk, Bind.bind, Option.bind, findFieldWithResolvedSlot_tasks,
    findStructMembers_tasks, findTaskMember_resolutionDeadline, readFieldWord, Bool.false_eq_true,
    ↓reduceIte, wordNormalize_idem, Verity.ContractState.readSlot,
    taskResolutionDeadline, taskSlot, readPacked]

theorem evalExpr_rawLockSlot (oracle : DenoteOracle) (s : DenoteState) (slotExpr : Expr)
    (hslot : evalExpr oracle escrowFields s slotExpr = some rawReentrancyLockSlot) :
    evalExpr oracle escrowFields s (.storageArrayElement "_verity_raw_storage" slotExpr) =
      some (reentrancyLockVal s.world) := by
  have hlt : rawReentrancyLockSlot < 2 ^ 256 := by decide
  simp only [evalExpr, hslot, Bind.bind, Option.bind, findFieldWithResolvedSlot_rawStorage,
    readFieldWord, Bool.false_eq_true, ↓reduceIte, wordNormalize_lt _ hlt,
    Verity.ContractState.readSlot, reentrancyLockVal]

/-- Forward-stepping lemma for `setStructMember "_tasks" keyExpr "state" valExpr`. -/
theorem step_setTaskState {oracle : DenoteOracle} {s : DenoteState}
    {keyExpr valExpr : Expr} {k v : Nat} {rest : List Stmt}
    (hk : evalExpr oracle escrowFields s keyExpr = some k)
    (hv : evalExpr oracle escrowFields s valExpr = some v) :
    execStmtList oracle escrowFields s (.setStructMember "_tasks" keyExpr "state" valExpr :: rest) =
      execStmtList oracle escrowFields
        { s with
          world := s.world.modifyPhysicalSlots [taskSlot oracle k 1]
            (fun current => Uint256.ofNat (packedWordWrite current.val v { offset := 160, width := 8 })) }
        rest := by
  simp only [execStmtList, execStmt, hk, hv, findFieldWriteSlots_tasks, findStructMembers_tasks,
    findTaskMember_state, writeAddressKeyedMappingPackedWordFieldSlots, fieldIsTransient_tasks,
    writeAddressKeyedMappingPackedWordSlots, List.map_cons, List.map_nil, Bool.false_eq_true, ↓reduceIte]
  rw [if_pos (by decide)]; rfl

/-- Forward-stepping lemma for `setStructMember "withdrawable" keyExpr "__solidity_value" valExpr`. -/
theorem step_setWithdrawable {oracle : DenoteOracle} {s : DenoteState}
    {keyExpr valExpr : Expr} {k v : Nat} {rest : List Stmt}
    (hk : evalExpr oracle escrowFields s keyExpr = some k)
    (hv : evalExpr oracle escrowFields s valExpr = some v) :
    execStmtList oracle escrowFields s
        (.setStructMember "withdrawable" keyExpr "__solidity_value" valExpr :: rest) =
      execStmtList oracle escrowFields
        { s with world := s.world.writePhysicalSlots [withdrawableSlot oracle k] (Uint256.ofNat v) }
        rest := by
  simp only [execStmtList, execStmt, hk, hv, findFieldWriteSlots_withdrawable,
    findStructMembers_withdrawable, findStructMember, List.find?, beq_self_eq_true,
    writeAddressKeyedMappingWordFieldSlots, writeMappingTargets, fieldIsTransient_withdrawable,
    List.map_cons, List.map_nil, Nat.add_zero, wordNormalize_idem, Bool.false_eq_true, ↓reduceIte]
  rfl

/-- Reusable linear forward-stepping lemma for the canonical 5-statement `_credit(addr, amt)`
    tail emitted by `PullPayment._credit` in `cancelTask`, `expireTask`, `verifyTaskAttested`,
    `finalizeTask`, `defaultResolve`, and `resolveChallenge`:
    ```
    letVar vMask  (bitAnd (localVar vAddr) addrMask)
    letVar vCur   (structMember "withdrawable" (localVar vMask) "__solidity_value")
    letVar vNew   0
    ite (lt (add (localVar vCur) (localVar vAmt)) (localVar vCur))
      [panic arithmeticOverflow]
      [assignVar vNew (add (localVar vCur) (localVar vAmt))]
    setStructMember "withdrawable" (localVar vMask) "__solidity_value" (localVar vNew)
    ```
    Whenever the sequence is non-reverting and `amt < 2^256`:
    - `cur + amt < 2^256` (no 256-bit wraparound!),
    - `withdrawable[addr & addrMask]` is updated to `cur + amt`,
    - execution continues on `rest` with updated bindings and world. -/
theorem step_credit_block {oracle : DenoteOracle} {s : DenoteState}
    {vAddr vAmt vMask vCur vNew : String} {rest : List Stmt}
    (hMaskNeAmt : vMask ≠ vAmt) (hCurNeAmt : vCur ≠ vAmt) (hNewNeAmt : vNew ≠ vAmt)
    (hCurNeMask : vCur ≠ vMask) (hNewNeMask : vNew ≠ vMask) (hNewNeCur : vNew ≠ vCur)
    (hamt_lt : lookupValue s.bindings vAmt < 2 ^ 256)
    (hnr : NonRevertingOutcome (execStmtList oracle escrowFields s
      ( .letVar vMask (.bitAnd (.localVar vAddr) (.literal addrMask)) ::
        .letVar vCur (.structMember "withdrawable" (.localVar vMask) "__solidity_value") ::
        .letVar vNew (.literal 0) ::
        .ite (.lt (.add (.localVar vCur) (.localVar vAmt)) (.localVar vCur))
          [.panic .arithmeticOverflow]
          [.assignVar vNew (.add (.localVar vCur) (.localVar vAmt))] ::
        .setStructMember "withdrawable" (.localVar vMask) "__solidity_value" (.localVar vNew) ::
        rest ))) :
    let addr := (Uint256.and (Uint256.ofNat (lookupValue s.bindings vAddr)) (Uint256.ofNat addrMask)).val
    let amt := lookupValue s.bindings vAmt
    let cur := withdrawableVal oracle s.world addr
    addr < 2 ^ 160 ∧
    cur + amt < 2 ^ 256 ∧
    ∃ b',
      (∀ k, k ≠ vMask → k ≠ vCur → k ≠ vNew → lookupValue b' k = lookupValue s.bindings k) ∧
      execStmtList oracle escrowFields s
        ( .letVar vMask (.bitAnd (.localVar vAddr) (.literal addrMask)) ::
          .letVar vCur (.structMember "withdrawable" (.localVar vMask) "__solidity_value") ::
          .letVar vNew (.literal 0) ::
          .ite (.lt (.add (.localVar vCur) (.localVar vAmt)) (.localVar vCur))
            [.panic .arithmeticOverflow]
            [.assignVar vNew (.add (.localVar vCur) (.localVar vAmt))] ::
          .setStructMember "withdrawable" (.localVar vMask) "__solidity_value" (.localVar vNew) ::
          rest ) =
      execStmtList oracle escrowFields
        { s with
          world := s.world.writePhysicalSlots [withdrawableSlot oracle addr] (Uint256.ofNat (cur + amt))
          bindings := b' }
        rest := by
  intro addr amt cur
  have haddr_lt : addr < 2 ^ 160 := bitAnd_addrMask_lt _
  have hcur_lt : cur < 2 ^ 256 := (s.world.storage _).isLt
  have hstep1 : evalExpr oracle escrowFields s (.bitAnd (.localVar vAddr) (.literal addrMask)) = some addr := by
    simp only [evalExpr, Bind.bind, Option.bind, Pure.pure,
      wordNormalize_lt addrMask (by decide), addr]
  let s1 := { s with bindings := bindValue s.bindings vMask addr }
  have hstep2 : evalExpr oracle escrowFields s1 (.structMember "withdrawable" (.localVar vMask) "__solidity_value") =
      some cur := by
    exact evalExpr_structMember_withdrawable oracle s1 (.localVar vMask) addr
      (by simp [evalExpr, s1, lookup_bind_same'])
  let s2 := { s1 with bindings := bindValue s1.bindings vCur cur }
  let s3 := { s2 with bindings := bindValue s2.bindings vNew 0 }
  have hs3_cur : lookupValue s3.bindings vCur = cur := by
    simp only [s3, s2, lookup_bind_other' _ _ _ _ hNewNeCur, lookup_bind_same']
  have hs3_amt : lookupValue s3.bindings vAmt = amt := by
    simp only [s3, s2, s1, lookup_bind_other' _ _ _ _ hNewNeAmt,
      lookup_bind_other' _ _ _ _ hCurNeAmt, lookup_bind_other' _ _ _ _ hMaskNeAmt, amt]
  have hs3_mask : lookupValue s3.bindings vMask = addr := by
    simp only [s3, s2, s1, lookup_bind_other' _ _ _ _ hNewNeMask,
      lookup_bind_other' _ _ _ _ hCurNeMask, lookup_bind_same']
  have hcond : evalExpr oracle escrowFields s3
      (.lt (.add (.localVar vCur) (.localVar vAmt)) (.localVar vCur)) =
      some (boolWord (decide ((Uint256.ofNat cur + Uint256.ofNat amt).val < cur))) := by
    rw [evalExpr_lt (evalExpr_add (evalExpr_localVar _ _ _ _) (evalExpr_localVar _ _ _ _))
      (evalExpr_localVar _ _ _ _), hs3_cur, hs3_amt]
  rw [step_letVar hstep1, step_letVar hstep2,
      step_letVar (show evalExpr oracle escrowFields s2 (.literal 0) = some 0 by rfl)] at hnr ⊢
  obtain ⟨hbool0, hite_eq⟩ := step_ite_checked_assign hcond hnr
  have hnotlt : ¬((Uint256.ofNat cur + Uint256.ofNat amt).val < cur) := by
    intro hlt; simp only [hlt, decide_true, boolWord] at hbool0; exact one_ne_zero hbool0
  obtain ⟨hsum_lt, hsum_val⟩ := checked_add_no_overflow hcur_lt hamt_lt hnotlt
  rw [hite_eq]
  have hadd_ev : evalExpr oracle escrowFields s3 (.add (.localVar vCur) (.localVar vAmt)) =
      some (cur + amt) := by
    rw [evalExpr_add (evalExpr_localVar _ _ _ _) (evalExpr_localVar _ _ _ _), hs3_cur, hs3_amt, hsum_val]
  rw [step_assignVar hadd_ev]
  let s4 := { s3 with bindings := bindValue s3.bindings vNew (cur + amt) }
  have hs4_mask : evalExpr oracle escrowFields s4 (.localVar vMask) = some addr := by
    simp only [evalExpr, s4, lookup_bind_other' _ _ _ _ hNewNeMask, hs3_mask]
  have hs4_new : evalExpr oracle escrowFields s4 (.localVar vNew) = some (cur + amt) := by
    simp only [evalExpr, s4, lookup_bind_same']
  rw [step_setWithdrawable hs4_mask hs4_new]
  refine ⟨haddr_lt, hsum_lt, s4.bindings, ?_, rfl⟩
  intro k hk1 hk2 hk3
  simp only [s4, s3, s2, s1,
    lookup_bind_other' _ _ _ _ (Ne.symm hk3),
    lookup_bind_other' _ _ _ _ (Ne.symm hk2),
    lookup_bind_other' _ _ _ _ (Ne.symm hk1)]

theorem step_setTaskState_wb {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {keyExpr valExpr : Expr} {k v : Nat} {rest : List Stmt}
    (hk : evalExpr oracle escrowFields (setWB s w b) keyExpr = some k)
    (hv : evalExpr oracle escrowFields (setWB s w b) valExpr = some v) :
    execStmtList oracle escrowFields (setWB s w b)
        (.setStructMember "_tasks" keyExpr "state" valExpr :: rest) =
      execStmtList oracle escrowFields
        (setWB s
          (w.modifyPhysicalSlots [taskSlot oracle k 1]
            (fun current => Uint256.ofNat (packedWordWrite current.val v { offset := 160, width := 8 })))
          b)
        rest :=
  step_setTaskState hk hv

theorem step_setTaskClient_wb {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {keyExpr valExpr : Expr} {k v : Nat} {rest : List Stmt}
    (hk : evalExpr oracle escrowFields (setWB s w b) keyExpr = some k)
    (hv : evalExpr oracle escrowFields (setWB s w b) valExpr = some v) :
    execStmtList oracle escrowFields (setWB s w b)
        (.setStructMember "_tasks" keyExpr "client" valExpr :: rest) =
      execStmtList oracle escrowFields
        (setWB s
          (w.modifyPhysicalSlots [taskSlot oracle k 0]
            (fun current => Uint256.ofNat (packedWordWrite current.val v { offset := 0, width := 160 })))
          b)
        rest := by
  simp only [execStmtList, execStmt, hk, hv, findFieldWriteSlots_tasks, findStructMembers_tasks,
    findTaskMember_client, writeAddressKeyedMappingPackedWordFieldSlots, fieldIsTransient_tasks,
    writeAddressKeyedMappingPackedWordSlots, List.map_cons, List.map_nil, Bool.false_eq_true, ↓reduceIte]
  rw [if_pos (by decide)]; rfl

theorem step_setTaskEscrow_wb {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {keyExpr valExpr : Expr} {k v : Nat} {rest : List Stmt}
    (hk : evalExpr oracle escrowFields (setWB s w b) keyExpr = some k)
    (hv : evalExpr oracle escrowFields (setWB s w b) valExpr = some v) :
    execStmtList oracle escrowFields (setWB s w b)
        (.setStructMember "_tasks" keyExpr "escrowWei" valExpr :: rest) =
      execStmtList oracle escrowFields
        (setWB s
          (w.modifyPhysicalSlots [taskSlot oracle k 2]
            (fun current => Uint256.ofNat (packedWordWrite current.val v { offset := 0, width := 128 })))
          b)
        rest := by
  simp only [execStmtList, execStmt, hk, hv, findFieldWriteSlots_tasks, findStructMembers_tasks,
    findTaskMember_escrowWei, writeAddressKeyedMappingPackedWordFieldSlots, fieldIsTransient_tasks,
    writeAddressKeyedMappingPackedWordSlots, List.map_cons, List.map_nil, Bool.false_eq_true, ↓reduceIte]
  rw [if_pos (by decide)]; rfl

theorem step_setTaskBond_wb {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {keyExpr valExpr : Expr} {k v : Nat} {rest : List Stmt}
    (hk : evalExpr oracle escrowFields (setWB s w b) keyExpr = some k)
    (hv : evalExpr oracle escrowFields (setWB s w b) valExpr = some v) :
    execStmtList oracle escrowFields (setWB s w b)
        (.setStructMember "_tasks" keyExpr "bondWei" valExpr :: rest) =
      execStmtList oracle escrowFields
        (setWB s
          (w.modifyPhysicalSlots [taskSlot oracle k 11]
            (fun current => Uint256.ofNat (packedWordWrite current.val v { offset := 0, width := 128 })))
          b)
        rest := by
  simp only [execStmtList, execStmt, hk, hv, findFieldWriteSlots_tasks, findStructMembers_tasks,
    findTaskMember_bondWei, writeAddressKeyedMappingPackedWordFieldSlots, fieldIsTransient_tasks,
    writeAddressKeyedMappingPackedWordSlots, List.map_cons, List.map_nil, Bool.false_eq_true, ↓reduceIte]
  rw [if_pos (by decide)]; rfl

theorem step_setNextTaskId_wb {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {valExpr : Expr} {v : Nat} {rest : List Stmt}
    (hv : evalExpr oracle escrowFields (setWB s w b) valExpr = some v) :
    execStmtList oracle escrowFields (setWB s w b)
        (.setStorage "nextTaskId" valExpr :: rest) =
      execStmtList oracle escrowFields
        (setWB s
          (w.modifyPhysicalSlots [5]
            (fun current => Uint256.ofNat (packedWordWrite current.val v { offset := 0, width := 64 })))
          b)
        rest := by
  simp only [execStmtList, execStmt, hv, findFieldWriteSlots_nextTaskId, writeUintFieldSlots,
    findFieldWithResolvedSlot_nextTaskId, List.map_cons, List.map_nil,
    wordNormalize_lt 5 (by decide), Bool.false_eq_true, ↓reduceIte]; rfl

/-! ### Reflection Accelerators: `finishFrame_inert_solvency` & `step_inert_prefix` -/

/-- Any non-reverting trailing block that passes `isSolvencyInertList` preserves all
    solvency-relevant storage & `selfBalance` verbatim into `res.world`. -/
theorem finishFrame_inert_solvency {oracle : DenoteOracle} (hcol : NoSlotCollision oracle)
    {initWorld : Verity.ContractState} {s : DenoteState} {stmts : List Stmt} {res : FrameResult}
    (hinert : isSolvencyInertList stmts = true)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s stmts) = .ok res)
    (hsuc : res.success = true) :
    SolvencyStateEq oracle s.world res.world := by
  have hpres := isSolvencyInertList_sound oracle hcol s stmts hinert
  cases hout : execStmtList oracle escrowFields s stmts with
  | «continue» _ => rw [hout] at hexec; simp [finishFrame] at hexec
  | stop final =>
    rw [hout] at hexec hpres
    simp only [finishFrame] at hexec
    split at hexec
    · cases hexec; exact hpres
    · split at hexec
      · cases hexec
      · cases hexec; exact hpres
  | «return» _ final =>
    rw [hout] at hexec hpres
    simp only [finishFrame, Except.ok.injEq] at hexec
    cases hexec; exact hpres
  | revert => rw [hout] at hexec; simp [finishFrame] at hexec
  | revertWithData _ =>
    rw [hout] at hexec; simp [finishFrame] at hexec; cases hexec; cases hsuc

-- Decidable check that a statement list cannot execute `.stop`, `.return`, or `.returnValues`
-- (so any non-reverting execution must yield `.continue next`).
mutual
  def noEarlyExitStmt : Stmt → Bool
    | .letVar _ _ | .assignVar _ _ | .mstore _ _ | .emit _ _
    | .require _ _ | .requireError _ _ _ | .revertError _ _ | .revertEmpty
    | .revertReturndata | .panic _ | .panicCode _
    | .setStorage _ _ | .setStructMember _ _ _ _ | .setStructMember2 _ _ _ _ _ => true
    | .ite _ t e => noEarlyExitList t && noEarlyExitList e
    | .forEach _ _ body => noEarlyExitList body
    | .ecm mod _ =>
      match mod.byteTransport with
      | some (.yulMemoryCall true _) => true
      | _ => false
    | _ => false

  def noEarlyExitList : List Stmt → Bool
    | [] => true
    | stmt :: rest => noEarlyExitStmt stmt && noEarlyExitList rest
end

-- Decidable check that a variable name `v` is never bound or assigned in a statement list.
mutual
  def varUnmodifiedStmt (v : String) : Stmt → Bool
    | .letVar n _ => n != v
    | .assignVar n _ => n != v
    | .ite _ t e => varUnmodifiedList v t && varUnmodifiedList v e
    | .forEach n _ body => (n != v) && varUnmodifiedList v body
    | .ecm mod _ =>
      match mod.byteTransport with
      | some (.yulMemoryCall true r) => r != v
      | _ => false
    | .mstore _ _ | .emit _ _
    | .require _ _ | .requireError _ _ _ | .revertError _ _ | .revertEmpty
    | .revertReturndata | .panic _ | .panicCode _
    | .setStorage _ _ | .setStructMember _ _ _ _ | .setStructMember2 _ _ _ _ _ => true
    | _ => false

  def varUnmodifiedList (v : String) : List Stmt → Bool
    | [] => true
    | stmt :: rest => varUnmodifiedStmt v stmt && varUnmodifiedList v rest
end

private theorem isSolvencyInertList_append (xs ys : List Stmt) :
    isSolvencyInertList (xs ++ ys) = (isSolvencyInertList xs && isSolvencyInertList ys) := by
  induction xs with
  | nil => simp [isSolvencyInertList]
  | cons x xs ih => simp [isSolvencyInertList, ih, Bool.and_assoc]

private theorem noEarlyExitList_append (xs ys : List Stmt) :
    noEarlyExitList (xs ++ ys) = (noEarlyExitList xs && noEarlyExitList ys) := by
  induction xs with
  | nil => simp [noEarlyExitList]
  | cons x xs ih => simp [noEarlyExitList, ih, Bool.and_assoc]

private theorem varUnmodifiedList_append (v : String) (xs ys : List Stmt) :
    varUnmodifiedList v (xs ++ ys) = (varUnmodifiedList v xs && varUnmodifiedList v ys) := by
  induction xs with
  | nil => simp [varUnmodifiedList]
  | cons x xs ih => simp [varUnmodifiedList, ih, Bool.and_assoc]

/-- Transaction-metadata invariance preserved across any solvency-inert prefix. -/
structure InertCtxEq (s s' : DenoteState) : Prop where
  sender_eq : s'.world.sender = s.world.sender
  msgValue_eq : s'.world.msgValue = s.world.msgValue
  blockTimestamp_eq : s'.world.blockTimestamp = s.world.blockTimestamp
  thisAddress_eq : s'.world.thisAddress = s.world.thisAddress
  selector_eq : s'.selector = s.selector
  adversary_eq : s'.byteCallAdversary = s.byteCallAdversary
  gas_eq : s'.byteCallGas = s.byteCallGas

theorem InertCtxEq.refl (s : DenoteState) : InertCtxEq s s :=
  ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

theorem InertCtxEq.trans {a b c : DenoteState} (h1 : InertCtxEq a b) (h2 : InertCtxEq b c) :
    InertCtxEq a c :=
  ⟨h2.sender_eq.trans h1.sender_eq, h2.msgValue_eq.trans h1.msgValue_eq,
   h2.blockTimestamp_eq.trans h1.blockTimestamp_eq, h2.thisAddress_eq.trans h1.thisAddress_eq,
   h2.selector_eq.trans h1.selector_eq, h2.adversary_eq.trans h1.adversary_eq,
   h2.gas_eq.trans h1.gas_eq⟩

private theorem world_meta_writePhysicalSlots (w : Verity.ContractState) (slots : List Nat) (v : Uint256) :
    (w.writePhysicalSlots slots v).sender = w.sender ∧
    (w.writePhysicalSlots slots v).msgValue = w.msgValue ∧
    (w.writePhysicalSlots slots v).blockTimestamp = w.blockTimestamp ∧
    (w.writePhysicalSlots slots v).thisAddress = w.thisAddress := by
  induction slots generalizing w with
  | nil => exact ⟨rfl, rfl, rfl, rfl⟩
  | cons _ rest ih => exact ih _

private theorem world_meta_modifyPhysicalSlots (w : Verity.ContractState) (slots : List Nat)
    (f : Uint256 → Uint256) :
    (w.modifyPhysicalSlots slots f).sender = w.sender ∧
    (w.modifyPhysicalSlots slots f).msgValue = w.msgValue ∧
    (w.modifyPhysicalSlots slots f).blockTimestamp = w.blockTimestamp ∧
    (w.modifyPhysicalSlots slots f).thisAddress = w.thisAddress := by
  induction slots generalizing w with
  | nil => exact ⟨rfl, rfl, rfl, rfl⟩
  | cons _ rest ih => exact ih _

private theorem world_meta_writeTransientSlots (w : Verity.ContractState) (slots : List Nat) (v : Uint256) :
    (w.writeTransientSlots slots v).sender = w.sender ∧
    (w.writeTransientSlots slots v).msgValue = w.msgValue ∧
    (w.writeTransientSlots slots v).blockTimestamp = w.blockTimestamp ∧
    (w.writeTransientSlots slots v).thisAddress = w.thisAddress := by
  induction slots generalizing w with
  | nil => exact ⟨rfl, rfl, rfl, rfl⟩
  | cons _ rest ih => exact ih _

private theorem world_meta_modifyTransientSlots (w : Verity.ContractState) (slots : List Nat)
    (f : Uint256 → Uint256) :
    (w.modifyTransientSlots slots f).sender = w.sender ∧
    (w.modifyTransientSlots slots f).msgValue = w.msgValue ∧
    (w.modifyTransientSlots slots f).blockTimestamp = w.blockTimestamp ∧
    (w.modifyTransientSlots slots f).thisAddress = w.thisAddress := by
  induction slots generalizing w with
  | nil => exact ⟨rfl, rfl, rfl, rfl⟩
  | cons _ rest ih => exact ih _

private theorem world_meta_writeUintFieldSlots (fields : List Field) (name : String)
    (w : Verity.ContractState) (slots : List Nat) (v : Nat) :
    (writeUintFieldSlots fields name w slots v).sender = w.sender ∧
    (writeUintFieldSlots fields name w slots v).msgValue = w.msgValue ∧
    (writeUintFieldSlots fields name w slots v).blockTimestamp = w.blockTimestamp ∧
    (writeUintFieldSlots fields name w slots v).thisAddress = w.thisAddress := by
  unfold writeUintFieldSlots
  split
  · split
    · split
      · exact world_meta_modifyTransientSlots _ _ _
      · exact world_meta_modifyPhysicalSlots _ _ _
    · split
      · exact world_meta_writeTransientSlots _ _ _
      · unfold writeUintSlots; exact world_meta_writePhysicalSlots _ _ _
  · unfold writeUintSlots; exact world_meta_writePhysicalSlots _ _ _

private theorem world_meta_writeMappingTargets (fields : List Field) (name : String)
    (w : Verity.ContractState) (targets : List Nat) (v : Nat) :
    (writeMappingTargets fields name w targets v).sender = w.sender ∧
    (writeMappingTargets fields name w targets v).msgValue = w.msgValue ∧
    (writeMappingTargets fields name w targets v).blockTimestamp = w.blockTimestamp ∧
    (writeMappingTargets fields name w targets v).thisAddress = w.thisAddress := by
  unfold writeMappingTargets
  split
  · exact world_meta_writeTransientSlots _ _ _
  · exact world_meta_writePhysicalSlots _ _ _

private theorem world_meta_writeAddrMapWord (oracle : DenoteOracle) (fields : List Field) (name : String)
    (w : Verity.ContractState) (slots : List Nat) (key off v : Nat) :
    (writeAddressKeyedMappingWordFieldSlots oracle fields name w slots key off v).sender = w.sender ∧
    (writeAddressKeyedMappingWordFieldSlots oracle fields name w slots key off v).msgValue = w.msgValue ∧
    (writeAddressKeyedMappingWordFieldSlots oracle fields name w slots key off v).blockTimestamp = w.blockTimestamp ∧
    (writeAddressKeyedMappingWordFieldSlots oracle fields name w slots key off v).thisAddress = w.thisAddress := by
  unfold writeAddressKeyedMappingWordFieldSlots
  exact world_meta_writeMappingTargets fields name w _ v

private theorem world_meta_writeAddrMapPacked (oracle : DenoteOracle) (fields : List Field) (name : String)
    (w : Verity.ContractState) (slots : List Nat) (key off : Nat) (p : PackedBits) (v : Nat) :
    (writeAddressKeyedMappingPackedWordFieldSlots oracle fields name w slots key off p v).sender = w.sender ∧
    (writeAddressKeyedMappingPackedWordFieldSlots oracle fields name w slots key off p v).msgValue = w.msgValue ∧
    (writeAddressKeyedMappingPackedWordFieldSlots oracle fields name w slots key off p v).blockTimestamp = w.blockTimestamp ∧
    (writeAddressKeyedMappingPackedWordFieldSlots oracle fields name w slots key off p v).thisAddress = w.thisAddress := by
  unfold writeAddressKeyedMappingPackedWordFieldSlots
  split
  · exact world_meta_modifyTransientSlots _ _ _
  · unfold writeAddressKeyedMappingPackedWordSlots; exact world_meta_modifyPhysicalSlots _ _ _

private theorem world_meta_writeAddrMap2Word (oracle : DenoteOracle) (fields : List Field) (name : String)
    (w : Verity.ContractState) (slots : List Nat) (k1 k2 off v : Nat) :
    (writeAddressKeyedMapping2WordFieldSlots oracle fields name w slots k1 k2 off v).sender = w.sender ∧
    (writeAddressKeyedMapping2WordFieldSlots oracle fields name w slots k1 k2 off v).msgValue = w.msgValue ∧
    (writeAddressKeyedMapping2WordFieldSlots oracle fields name w slots k1 k2 off v).blockTimestamp = w.blockTimestamp ∧
    (writeAddressKeyedMapping2WordFieldSlots oracle fields name w slots k1 k2 off v).thisAddress = w.thisAddress := by
  unfold writeAddressKeyedMapping2WordFieldSlots
  exact world_meta_writeMappingTargets fields name w _ v

private theorem world_meta_writeAddrMap2Packed (oracle : DenoteOracle) (fields : List Field) (name : String)
    (w : Verity.ContractState) (slots : List Nat) (k1 k2 off : Nat) (p : PackedBits) (v : Nat) :
    (writeAddressKeyedMapping2PackedWordFieldSlots oracle fields name w slots k1 k2 off p v).sender = w.sender ∧
    (writeAddressKeyedMapping2PackedWordFieldSlots oracle fields name w slots k1 k2 off p v).msgValue = w.msgValue ∧
    (writeAddressKeyedMapping2PackedWordFieldSlots oracle fields name w slots k1 k2 off p v).blockTimestamp = w.blockTimestamp ∧
    (writeAddressKeyedMapping2PackedWordFieldSlots oracle fields name w slots k1 k2 off p v).thisAddress = w.thisAddress := by
  unfold writeAddressKeyedMapping2PackedWordFieldSlots
  split
  · exact world_meta_modifyTransientSlots _ _ _
  · unfold writeAddressKeyedMapping2PackedWordSlots; exact world_meta_modifyPhysicalSlots _ _ _

private def preservesInertCtx (s : DenoteState) (resultVar : String) : StmtOutcome → Prop
  | .continue next =>
      InertCtxEq s next ∧
      ∀ v, (resultVar != v) = true → lookupValue next.bindings v = lookupValue s.bindings v
  | .revert | .revertWithData _ => True
  | .stop _ | .return _ _ => False

private theorem executeByteYulMemoryCall_static_ctx (oracle : DenoteOracle)
    (s : DenoteState) (mod : Compiler.ECM.ExternalCallModule) (resultVar : String) (args : List Expr)
    (out : StmtOutcome) (touched : List Verity.StorageKey)
    (hexec : executeByteYulMemoryCall oracle escrowFields s mod true resultVar args = .ok (out, touched)) :
    preservesInertCtx s resultVar out := by
  by_cases hmod : mod == Compiler.ECM.YulMemoryCall.module true resultVar
  · cases s with
    | mk world immutable bindings selector externalCallSucceeded externalCallReturnValues
         externalCallPostWorld externalCallRevertData externalCallIndex byteCallAdversary
         byteCallGas selfDelegate byteCallAccesses observedReturnWords observedReturnBytes
         observedStop errors =>
    let st : DenoteState :=
      ⟨world, immutable, bindings, selector, externalCallSucceeded, externalCallReturnValues,
       externalCallPostWorld, externalCallRevertData, externalCallIndex, byteCallAdversary,
       byteCallGas, selfDelegate, byteCallAccesses, observedReturnWords, observedReturnBytes,
       observedStop, errors⟩
    have hbody : executeByteYulMemoryCall oracle escrowFields st mod true resultVar args =
        (do
          unless mod == Compiler.ECM.YulMemoryCall.module true resultVar do
            throw "closed Yul memory call metadata differs"
          let some adversary := st.byteCallAdversary | throw "Yul memory call adversary missing"
          let some gas := st.byteCallGas | throw "byte call gas environment missing"
          let some [target, inOffset, inSize, outOffset, outSize] :=
              evalExprList oracle escrowFields st args
            | throw "Yul memory call argument evaluation unsupported"
          if (inSize != 0 && yulMemoryCallRangeLimit < inOffset + inSize) ||
              (outSize != 0 && yulMemoryCallRangeLimit < outOffset + outSize) then
            return (.revertWithData [], [])
          let request : ByteExternalCall.Request :=
            { kind := ByteExternalCall.Kind.staticcall,
              caller := if ByteExternalCall.Kind.staticcall == .delegatecall
                then st.world.sender.val else st.world.thisAddress.val,
              target := target % 2 ^ 160,
              value := if ByteExternalCall.Kind.staticcall == .delegatecall
                then st.world.msgValue.val else 0,
              gas,
              calldata := (List.range inSize).map fun index =>
                UInt8.ofNat (st.world.physicalByte (inOffset + index)).val }
          let observed ← ByteExternalCall.executeChecked adversary request st.world
          let copied := Nat.min outSize observed.returndata.length
          let world' := observed.world.copyPhysicalMemory (rawPhysicalByte observed.returndata)
            outOffset 0 copied
          return (.continue { st with
            world := { world' with rawReturndata := Option.some observed.returndata }
            bindings := bindValue st.bindings resultVar (if observed.success then 1 else 0)
            byteCallAccesses := st.byteCallAccesses ++ observed.touched }, observed.touched)) := rfl
    change executeByteYulMemoryCall oracle escrowFields st mod true resultVar args =
      .ok (out, touched) at hexec
    rw [hbody] at hexec
    simp only [hmod, ↓reduceIte, Bind.bind, Except.bind, Pure.pure, Except.pure] at hexec
    cases byteCallAdversary with
    | none => simp [st] at hexec
    | some adversary =>
      cases byteCallGas with
      | none => simp [st] at hexec
      | some gas =>
        dsimp only [st] at hexec
        cases hargs : evalExprList oracle escrowFields st args with
        | none =>
          change (match evalExprList oracle escrowFields st args with
            | some [_, _, _, _, _] => _ | _ => Except.error _) = _ at hexec
          rw [hargs] at hexec; cases hexec
        | some vals =>
          change (match evalExprList oracle escrowFields st args with
            | some [_, _, _, _, _] => _ | _ => Except.error _) = _ at hexec
          rw [hargs] at hexec
          match vals with
          | [target, inOffset, inSize, outOffset, outSize] =>
            dsimp only at hexec
            let req : ByteExternalCall.Request :=
              { kind := ByteExternalCall.Kind.staticcall,
                caller := world.thisAddress.val,
                target := target % 2 ^ 160,
                value := 0,
                gas := gas,
                calldata := (List.range inSize).map fun index =>
                  UInt8.ofNat (world.physicalByte (inOffset + index)).val }
            split at hexec
            · injection hexec with hpair
              have hout : out = .revertWithData [] := (congrArg Prod.fst hpair).symm
              rw [hout]; trivial
            · have hsd : (ByteExternalCall.Kind.staticcall == ByteExternalCall.Kind.delegatecall) = false := rfl
              simp only [hsd, Bool.false_eq_true, ↓reduceIte] at hexec
              cases hchk : ByteExternalCall.executeChecked adversary req world with
              | error e => rw [hchk] at hexec; cases hexec
              | ok observed =>
                rw [hchk] at hexec
                injection hexec with hpair
                have hout : out = .continue _ := (congrArg Prod.fst hpair).symm
                have hacc : adversary.accepts req world = true := by
                  cases h : adversary.accepts req world
                  · rw [ByteExternalCall.executeChecked_rejects _ _ _ h] at hchk; cases hchk
                  · rfl
                rw [ByteExternalCall.executeChecked_agrees _ _ _ hacc] at hchk
                injection hchk with hobs
                have hworld : observed.world = world := by
                  rw [← hobs]
                  exact ByteExternalCall.execute_static_world adversary req world rfl
                rw [hout]
                refine ⟨⟨?_, ?_, ?_, ?_, rfl, rfl, rfl⟩, fun v hv => ?_⟩
                · simp [hworld, Verity.ContractState.copyPhysicalMemory, Verity.ContractState.installPhysicalMemory]
                · simp [hworld, Verity.ContractState.copyPhysicalMemory, Verity.ContractState.installPhysicalMemory]
                · simp [hworld, Verity.ContractState.copyPhysicalMemory, Verity.ContractState.installPhysicalMemory]
                · simp [hworld, Verity.ContractState.copyPhysicalMemory, Verity.ContractState.installPhysicalMemory]
                · exact lookup_bind_other' bindings resultVar v _ (bne_iff_ne.mp hv)
          | [] | [_] | [_, _] | [_, _, _] | [_, _, _, _] | _ :: _ :: _ :: _ :: _ :: _ :: _ =>
            cases hexec
  · simp only [executeByteYulMemoryCall, hmod, ↓reduceIte,
      Bind.bind, Except.bind, throw, throwThe, MonadExceptOf.throw] at hexec
    cases hexec

mutual
  private theorem execStmt_noEarlyExit_meta (oracle : DenoteOracle) (s : DenoteState) (stmt : Stmt)
      (hno : noEarlyExitStmt stmt = true) :
      match execStmt oracle escrowFields s stmt with
      | .continue next =>
          InertCtxEq s next ∧
          ∀ v, varUnmodifiedStmt v stmt = true → lookupValue next.bindings v = lookupValue s.bindings v
      | .revert | .revertWithData _ => True
      | .stop _ | .return _ _ => False := by
    cases stmt with
    | letVar n e =>
      cases he : evalExpr oracle escrowFields s e
      · simp [execStmt, he]
      · simp only [execStmt, he]
        exact ⟨⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩, fun v hv =>
          lookup_bind_other' s.bindings n v _ (bne_iff_ne.mp (by simpa [varUnmodifiedStmt] using hv))⟩
    | assignVar n e =>
      cases he : evalExpr oracle escrowFields s e
      · simp [execStmt, he]
      · simp only [execStmt, he]
        exact ⟨⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩, fun v hv =>
          lookup_bind_other' s.bindings n v _ (bne_iff_ne.mp (by simpa [varUnmodifiedStmt] using hv))⟩
    | mstore off val =>
      cases ho : evalExpr oracle escrowFields s off <;>
        cases hv : evalExpr oracle escrowFields s val
      all_goals try (simp [execStmt, ho, hv]; done)
      simp only [execStmt, ho, hv]
      exact ⟨⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩, fun _ _ => trivial⟩
    | emit name args =>
      cases ha : evalExprList oracle escrowFields s args
      · simp [execStmt, ha]
      · simp only [execStmt, ha]
        exact ⟨⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩, fun _ _ => trivial⟩
    | require cond msg =>
      cases hc : evalExpr oracle escrowFields s cond
      · simp [execStmt, hc]
      · rename_i v
        cases hv : (v != 0)
        · simp [execStmt, hc, hv]
        · simp only [execStmt, hc, hv, ↓reduceIte]
          exact ⟨InertCtxEq.refl s, fun _ _ => trivial⟩
    | requireError cond name args =>
      cases hc : evalExpr oracle escrowFields s cond
      · simp [execStmt, hc]
      · rename_i v
        cases hv : (v != 0)
        · cases ha : evalExprList oracle escrowFields s args
          · simp [execStmt, hc, hv, ha]
          · rename_i vs
            cases hb : customErrorBytes oracle s.errors name vs <;>
              simp [execStmt, hc, hv, ha, hb]
        · simp only [execStmt, hc, hv, ↓reduceIte]
          exact ⟨InertCtxEq.refl s, fun _ _ => trivial⟩
    | revertError name args =>
      cases ha : evalExprList oracle escrowFields s args
      · simp [execStmt, ha]
      · rename_i vs
        cases hb : customErrorBytes oracle s.errors name vs <;> simp [execStmt, ha, hb]
    | revertEmpty => simp [execStmt]
    | revertReturndata => simp [execStmt]
    | panic _ => simp [execStmt]
    | panicCode code =>
      cases hc : evalExpr oracle escrowFields s code <;> simp [execStmt, hc]
    | ite cond t e =>
      simp only [noEarlyExitStmt, Bool.and_eq_true] at hno
      cases hc : evalExpr oracle escrowFields s cond
      · simp [execStmt, hc]
      · rename_i cv
        cases hcv : (cv != 0)
        · simp only [execStmt, hc, hcv, Bool.false_eq_true, ↓reduceIte]
          have he := execStmtList_noEarlyExit_meta oracle s e hno.2
          cases hre : execStmtList oracle escrowFields s e with
          | «continue» next =>
            rw [hre] at he
            exact ⟨he.1, fun v hv => he.2 v (by simp only [varUnmodifiedStmt, Bool.and_eq_true] at hv; exact hv.2)⟩
          | revert => trivial
          | revertWithData _ => trivial
          | stop _ => rw [hre] at he; exact he
          | «return» _ _ => rw [hre] at he; exact he
        · simp only [execStmt, hc, hcv, ↓reduceIte]
          have ht := execStmtList_noEarlyExit_meta oracle s t hno.1
          cases hrt : execStmtList oracle escrowFields s t with
          | «continue» next =>
            rw [hrt] at ht
            exact ⟨ht.1, fun v hv => ht.2 v (by simp only [varUnmodifiedStmt, Bool.and_eq_true] at hv; exact hv.1)⟩
          | revert => trivial
          | revertWithData _ => trivial
          | stop _ => rw [hrt] at ht; exact ht
          | «return» _ _ => rw [hrt] at ht; exact ht
    | forEach var count body =>
      simp only [noEarlyExitStmt] at hno
      cases hc : evalExpr oracle escrowFields s count
      · simp [execStmt, hc]
      · rename_i bound
        simp only [execStmt, hc]
        have hdirect : ∀ (rem idx : Nat) (ls : DenoteState),
            match execForEachLoop var (fun ls => execStmtList oracle escrowFields ls body) ls idx rem with
            | .continue next =>
                InertCtxEq ls next ∧
                ∀ v, varUnmodifiedStmt v (.forEach var count body) = true →
                  lookupValue next.bindings v = lookupValue ls.bindings v
            | .revert | .revertWithData _ => True
            | .stop _ | .return _ _ => False := by
          intro rem
          induction rem with
          | zero => intro idx ls; exact ⟨InertCtxEq.refl ls, fun _ _ => rfl⟩
          | succ rem ih =>
            intro idx ls
            simp only [execForEachLoop]
            let sIdx := { ls with bindings := bindValue ls.bindings var (wordNormalize idx) }
            have hb := execStmtList_noEarlyExit_meta oracle sIdx body hno
            cases hr : execStmtList oracle escrowFields sIdx body with
            | «continue» next =>
              rw [hr] at hb
              dsimp only
              have hnext := ih (idx + 1) next
              cases hl : execForEachLoop var (fun ls => execStmtList oracle escrowFields ls body) next (idx + 1) rem with
              | «continue» fin =>
                rw [hl] at hnext
                dsimp only
                refine ⟨InertCtxEq.trans (b := sIdx) ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩ (hb.1.trans hnext.1), fun v hv => ?_⟩
                rw [hnext.2 v hv]
                simp only [varUnmodifiedStmt, Bool.and_eq_true] at hv
                rw [hb.2 v hv.2]
                exact lookup_bind_other' ls.bindings var v (wordNormalize idx) (bne_iff_ne.mp hv.1)
              | revert => trivial
              | revertWithData _ => trivial
              | stop _ => rw [hl] at hnext; exact hnext
              | «return» _ _ => rw [hl] at hnext; exact hnext
            | revert => trivial
            | revertWithData _ => trivial
            | stop _ => rw [hr] at hb; exact hb
            | «return» _ _ => rw [hr] at hb; exact hb
        let sInit := { s with bindings := bindValue s.bindings var (wordNormalize 0) }
        have hres := hdirect bound 0 sInit
        cases hfl : execForEachLoop var (fun ls => execStmtList oracle escrowFields ls body) sInit 0 bound with
        | «continue» fin =>
          rw [hfl] at hres
          refine ⟨InertCtxEq.trans (b := sInit) ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩ hres.1, fun v hv => ?_⟩
          rw [hres.2 v hv]
          simp only [varUnmodifiedStmt, Bool.and_eq_true] at hv
          exact lookup_bind_other' s.bindings var v (wordNormalize 0) (bne_iff_ne.mp hv.1)
        | revert => trivial
        | revertWithData _ => trivial
        | stop _ => rw [hfl] at hres; exact hres
        | «return» _ _ => rw [hfl] at hres; exact hres
    | setStorage name expr =>
      cases hslots : findFieldWriteSlots escrowFields name with
      | none => simp [execStmt, hslots]
      | some slots =>
        cases hv : evalExpr oracle escrowFields s expr with
        | none => simp [execStmt, hslots, hv]
        | some rv =>
          simp only [execStmt, hslots, hv]
          have hm := world_meta_writeUintFieldSlots escrowFields name s.world slots rv
          exact ⟨⟨hm.1, hm.2.1, hm.2.2.1, hm.2.2.2, rfl, rfl, rfl⟩, fun _ _ => trivial⟩
    | setStructMember name key member expr =>
      rw [execStmt_setStructMember_arm]
      cases h1 : findFieldWriteSlots escrowFields name with
      | none => trivial
      | some slots =>
        cases slots with
        | nil => trivial
        | cons sl sls =>
          cases h2 : findStructMembers escrowFields name with
          | none => trivial
          | some members =>
            cases h3 : evalExpr oracle escrowFields s key with
            | none => trivial
            | some rk =>
              cases h4 : evalExpr oracle escrowFields s expr with
              | none => trivial
              | some rv =>
                dsimp only
                cases h5 : findStructMember members member with
                | none => trivial
                | some mem =>
                  cases mem with
                  | mk _ _ moff mpacked =>
                    cases mpacked with
                    | none =>
                      have hm := world_meta_writeAddrMapWord oracle escrowFields name s.world (sl :: sls) rk moff rv
                      exact ⟨⟨hm.1, hm.2.1, hm.2.2.1, hm.2.2.2, rfl, rfl, rfl⟩, fun _ _ => rfl⟩
                    | some p =>
                      by_cases hp : Denote.packedBitsValid p = true
                      · simp only [hp, ↓reduceIte]
                        have hm := world_meta_writeAddrMapPacked oracle escrowFields name s.world (sl :: sls) rk moff p rv
                        exact ⟨⟨hm.1, hm.2.1, hm.2.2.1, hm.2.2.2, rfl, rfl, rfl⟩, fun _ _ => trivial⟩
                      · simp only [hp]; trivial
    | setStructMember2 name k1 k2 member expr =>
      rw [execStmt_setStructMember2_arm]
      cases h1 : findFieldWriteSlots escrowFields name with
      | none => trivial
      | some slots =>
        cases slots with
        | nil => trivial
        | cons sl sls =>
          cases h2 : findStructMembers escrowFields name with
          | none => trivial
          | some members =>
            cases h3 : evalExpr oracle escrowFields s k1 with
            | none => trivial
            | some rk1 =>
              cases h4 : evalExpr oracle escrowFields s k2 with
              | none => trivial
              | some rk2 =>
                cases h5 : evalExpr oracle escrowFields s expr with
                | none => trivial
                | some rv =>
                  dsimp only
                  cases h6 : findStructMember members member with
                  | none => trivial
                  | some mem =>
                    cases mem with
                    | mk _ _ moff mpacked =>
                      cases mpacked with
                      | none =>
                        have hm := world_meta_writeAddrMap2Word oracle escrowFields name s.world (sl :: sls) rk1 rk2 moff rv
                        exact ⟨⟨hm.1, hm.2.1, hm.2.2.1, hm.2.2.2, rfl, rfl, rfl⟩, fun _ _ => rfl⟩
                      | some p =>
                        by_cases hp : Denote.packedBitsValid p = true
                        · simp only [hp, ↓reduceIte]
                          have hm := world_meta_writeAddrMap2Packed oracle escrowFields name s.world (sl :: sls) rk1 rk2 moff p rv
                          exact ⟨⟨hm.1, hm.2.1, hm.2.2.1, hm.2.2.2, rfl, rfl, rfl⟩, fun _ _ => trivial⟩
                        · simp only [hp]; trivial
    | ecm mod args =>
      simp only [noEarlyExitStmt] at hno
      cases ht : mod.byteTransport with
      | none => simp [ht] at hno
      | some tr =>
        cases tr with
        | yulMemoryCall isStatic resultVar =>
          cases isStatic
          · simp [ht] at hno
          · simp only [execStmt, ht]
            cases hex : executeByteYulMemoryCall oracle escrowFields s mod true resultVar args with
            | error _ => simp
            | ok res =>
              rcases res with ⟨out, touched⟩
              have hctx := executeByteYulMemoryCall_static_ctx oracle s mod resultVar args out touched hex
              cases out with
              | «continue» next =>
                exact ⟨hctx.1, fun v hv => hctx.2 v (by simp only [varUnmodifiedStmt, ht] at hv; exact hv)⟩
              | revert => trivial
              | revertWithData _ => trivial
              | stop _ => exact hctx
              | «return» _ _ => exact hctx
        | _ => simp [ht] at hno
    | _ => simp [noEarlyExitStmt] at hno

  private theorem execStmtList_noEarlyExit_meta (oracle : DenoteOracle) (s : DenoteState)
      (stmts : List Stmt) (hno : noEarlyExitList stmts = true) :
      match execStmtList oracle escrowFields s stmts with
      | .continue next =>
          InertCtxEq s next ∧
          ∀ v, varUnmodifiedList v stmts = true → lookupValue next.bindings v = lookupValue s.bindings v
      | .revert | .revertWithData _ => True
      | .stop _ | .return _ _ => False := by
    cases stmts with
    | nil => exact ⟨InertCtxEq.refl s, fun _ _ => rfl⟩
    | cons stmt rest =>
      simp only [noEarlyExitList, Bool.and_eq_true] at hno
      have h1 := execStmt_noEarlyExit_meta oracle s stmt hno.1
      simp only [execStmtList]
      cases hs : execStmt oracle escrowFields s stmt with
      | «continue» next =>
        rw [hs] at h1
        dsimp only
        have h2 := execStmtList_noEarlyExit_meta oracle next rest hno.2
        cases hr : execStmtList oracle escrowFields next rest with
        | «continue» fin =>
          rw [hr] at h2
          dsimp only
          refine ⟨h1.1.trans h2.1, fun v hv => ?_⟩
          simp only [varUnmodifiedList, Bool.and_eq_true] at hv
          exact (h2.2 v hv.2).trans (h1.2 v hv.1)
        | revert => trivial
        | revertWithData _ => trivial
        | stop _ => rw [hr] at h2; exact h2
        | «return» _ _ => rw [hr] at h2; exact h2
      | revert => trivial
      | revertWithData _ => trivial
      | stop _ => rw [hs] at h1; exact h1
      | «return» _ _ => rw [hs] at h1; exact h1
end

/-- Decidable check for trailing pure/read-only statements (`.letVar`, `.assignVar`,
    `.emit`, `.stop`, `.return`, `.returnValues`) that NEVER modify storage or `selfBalance`. -/
def isReadOnlyStmt : Stmt → Bool
  | .letVar _ _ | .assignVar _ _ | .emit _ _ | .stop | .return _ | .returnValues _ => true
  | _ => false

def isReadOnlyList : List Stmt → Bool
  | [] => true
  | s :: rest => isReadOnlyStmt s && isReadOnlyList rest

private theorem execStmt_readOnly_storage_eq (oracle : DenoteOracle) (s : DenoteState) (stmt : Stmt)
    (h : isReadOnlyStmt stmt = true) :
    match execStmt oracle escrowFields s stmt with
    | .continue t | .stop t | .return _ t =>
        (∀ slot, t.world.storage slot = s.world.storage slot) ∧ t.world.selfBalance = s.world.selfBalance
    | .revert | .revertWithData _ => True := by
  cases stmt with
  | letVar _ e => cases he : evalExpr oracle escrowFields s e <;> simp [execStmt, he]
  | assignVar _ e => cases he : evalExpr oracle escrowFields s e <;> simp [execStmt, he]
  | emit _ args => cases ha : evalExprList oracle escrowFields s args <;> simp [execStmt, ha, Verity.ContractState.storage]
  | stop => simp [execStmt]
  | «return» e => cases he : evalExpr oracle escrowFields s e <;> simp [execStmt, he]
  | returnValues args => cases ha : evalExprList oracle escrowFields s args <;> simp [execStmt, ha]
  | _ => simp [isReadOnlyStmt] at h

private theorem execStmtList_readOnly_storage_eq (oracle : DenoteOracle) (s : DenoteState)
    (stmts : List Stmt) (h : isReadOnlyList stmts = true) :
    match execStmtList oracle escrowFields s stmts with
    | .continue t | .stop t | .return _ t =>
        (∀ slot, t.world.storage slot = s.world.storage slot) ∧ t.world.selfBalance = s.world.selfBalance
    | .revert | .revertWithData _ => True := by
  induction stmts generalizing s with
  | nil => simp [execStmtList]
  | cons stmt rest ih =>
    simp only [isReadOnlyList, Bool.and_eq_true] at h
    have h1 := execStmt_readOnly_storage_eq oracle s stmt h.1
    simp only [execStmtList]
    cases hs : execStmt oracle escrowFields s stmt with
    | «continue» next =>
      rw [hs] at h1; dsimp only
      have h2 := ih next h.2
      cases hr : execStmtList oracle escrowFields next rest with
      | «continue» fin | stop fin | «return» _ fin =>
        rw [hr] at h2
        exact ⟨fun sl => (h2.1 sl).trans (h1.1 sl), h2.2.trans h1.2⟩
      | revert => trivial
      | revertWithData _ => trivial
    | stop fin => rw [hs] at h1; exact h1
    | «return» _ fin => rw [hs] at h1; exact h1
    | revert => trivial
    | revertWithData _ => trivial

/-- Any non-reverting read-only trailing block (e.g., event emission + `.stop`/`.returnValues`)
    preserves ALL storage slots and `selfBalance` verbatim. -/
theorem finishFrame_readOnly_storage_eq {oracle : DenoteOracle}
    {initWorld : Verity.ContractState} {s : DenoteState} {stmts : List Stmt} {res : FrameResult}
    (hro : isReadOnlyList stmts = true)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s stmts) = .ok res)
    (hsuc : res.success = true) :
    (∀ slot, res.world.storage slot = s.world.storage slot) ∧
    res.world.selfBalance = s.world.selfBalance := by
  have hpres := execStmtList_readOnly_storage_eq oracle s stmts hro
  cases hout : execStmtList oracle escrowFields s stmts with
  | «continue» _ => rw [hout] at hexec; simp [finishFrame] at hexec
  | stop final =>
    rw [hout] at hexec hpres
    simp only [finishFrame] at hexec
    split at hexec
    · cases hexec; exact hpres
    · split at hexec
      · cases hexec
      · cases hexec; exact hpres
  | «return» _ final =>
    rw [hout] at hexec hpres
    simp only [finishFrame, Except.ok.injEq] at hexec
    cases hexec; exact hpres
  | revert => rw [hout] at hexec; simp [finishFrame] at hexec
  | revertWithData _ =>
    rw [hout] at hexec; simp [finishFrame] at hexec; cases hexec; cases hsuc

/-- Reflection accelerator: skips an arbitrary-length solvency-inert, early-exit-free prefix `pre`
    (such as 100-statement `ecrecover` `STATICCALL` + keccak + `.forEach` or cooldown/config blocks)
    in ONE `by decide` step, preserving `SolvencyStateEq`, all transaction metadata (`InertCtxEq`),
    and every `varUnmodifiedList` binding! -/
theorem step_inert_prefix {oracle : DenoteOracle} (hcol : NoSlotCollision oracle)
    {s : DenoteState} {pre rest : List Stmt}
    (hinert : isSolvencyInertList pre = true)
    (hno : noEarlyExitList pre = true)
    (hnr : NonRevertingOutcome (execStmtList oracle escrowFields s (pre ++ rest))) :
    ∃ s',
      execStmtList oracle escrowFields s (pre ++ rest) = execStmtList oracle escrowFields s' rest ∧
      SolvencyStateEq oracle s.world s'.world ∧
      InertCtxEq s s' ∧
      (∀ v, varUnmodifiedList v pre = true → lookupValue s'.bindings v = lookupValue s.bindings v) := by
  rw [execStmtList_append] at hnr ⊢
  have hsol := isSolvencyInertList_sound oracle hcol s pre hinert
  have hmeta := execStmtList_noEarlyExit_meta oracle s pre hno
  cases hout : execStmtList oracle escrowFields s pre with
  | «continue» s' =>
    rw [hout] at hsol hmeta
    exact ⟨s', rfl, hsol, hmeta.1, hmeta.2⟩
  | stop _ => rw [hout] at hmeta; exact False.elim hmeta
  | «return» _ _ => rw [hout] at hmeta; exact False.elim hmeta
  | revert => rw [hout] at hnr; cases hnr
  | revertWithData _ => rw [hout] at hnr; cases hnr

theorem step_setWithdrawable_wb {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {keyExpr valExpr : Expr} {k v : Nat} {rest : List Stmt}
    (hk : evalExpr oracle escrowFields (setWB s w b) keyExpr = some k)
    (hv : evalExpr oracle escrowFields (setWB s w b) valExpr = some v) :
    execStmtList oracle escrowFields (setWB s w b)
        (.setStructMember "withdrawable" keyExpr "__solidity_value" valExpr :: rest) =
      execStmtList oracle escrowFields
        (setWB s (w.writePhysicalSlots [withdrawableSlot oracle k] (Uint256.ofNat v)) b)
        rest :=
  step_setWithdrawable hk hv

theorem step_credit_block_wb {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env}
    {vAddr vAmt vMask vCur vNew : String} {rest : List Stmt}
    (hMaskNeAmt : vMask ≠ vAmt) (hCurNeAmt : vCur ≠ vAmt) (hNewNeAmt : vNew ≠ vAmt)
    (hCurNeMask : vCur ≠ vMask) (hNewNeMask : vNew ≠ vMask) (hNewNeCur : vNew ≠ vCur)
    (hamt_lt : lookupValue b vAmt < 2 ^ 256)
    (hnr : NonRevertingOutcome (execStmtList oracle escrowFields (setWB s w b)
      ( .letVar vMask (.bitAnd (.localVar vAddr) (.literal addrMask)) ::
        .letVar vCur (.structMember "withdrawable" (.localVar vMask) "__solidity_value") ::
        .letVar vNew (.literal 0) ::
        .ite (.lt (.add (.localVar vCur) (.localVar vAmt)) (.localVar vCur))
          [.panic .arithmeticOverflow]
          [.assignVar vNew (.add (.localVar vCur) (.localVar vAmt))] ::
        .setStructMember "withdrawable" (.localVar vMask) "__solidity_value" (.localVar vNew) ::
        rest ))) :
    let addr := (Uint256.and (Uint256.ofNat (lookupValue b vAddr)) (Uint256.ofNat addrMask)).val
    let amt := lookupValue b vAmt
    let cur := withdrawableVal oracle w addr
    addr < 2 ^ 160 ∧
    cur + amt < 2 ^ 256 ∧
    ∃ b',
      (∀ k, k ≠ vMask → k ≠ vCur → k ≠ vNew → lookupValue b' k = lookupValue b k) ∧
      execStmtList oracle escrowFields (setWB s w b)
        ( .letVar vMask (.bitAnd (.localVar vAddr) (.literal addrMask)) ::
          .letVar vCur (.structMember "withdrawable" (.localVar vMask) "__solidity_value") ::
          .letVar vNew (.literal 0) ::
          .ite (.lt (.add (.localVar vCur) (.localVar vAmt)) (.localVar vCur))
            [.panic .arithmeticOverflow]
            [.assignVar vNew (.add (.localVar vCur) (.localVar vAmt))] ::
          .setStructMember "withdrawable" (.localVar vMask) "__solidity_value" (.localVar vNew) ::
          rest ) =
      execStmtList oracle escrowFields
        (setWB s (w.writePhysicalSlots [withdrawableSlot oracle addr] (Uint256.ofNat (cur + amt))) b')
        rest :=
  step_credit_block (s := setWB s w b) hMaskNeAmt hCurNeAmt hNewNeAmt hCurNeMask hNewNeMask hNewNeCur hamt_lt hnr

/-- Shared helper for the `onlyOwner` guard emitted at the start of `pause`, `unpause`,
    `setConfig`, `transferOwnership`, and `resolveChallenge`. -/
private theorem execStmtList_onlyOwner_guard_not_nr (oracle : DenoteOracle)
    (s : DenoteState) (tmp0 tmp1 : String) (rest : List Stmt)
    (hnotOwner : s.world.sender.val ≠ ownerAddr s.world) :
    ¬ NonRevertingOutcome (execStmtList oracle escrowFields s
      ( .letVar tmp0 (.logicalNot (.eq (.bitAnd (.storage "_owner") (.literal addrMask))
            (.bitAnd .caller (.literal addrMask)))) ::
        .ite (.localVar tmp0)
          [.letVar tmp1 (.bitAnd .caller (.literal addrMask)),
           .requireError (.literal 0) "OwnableUnauthorizedAccount" [.localVar tmp1]]
          [] ::
        rest )) := by
  have howner_mask : (Uint256.and (Uint256.ofNat (ownerAddr s.world)) (Uint256.ofNat addrMask)).val =
      ownerAddr s.world := bitAnd_addrMask_eq (ownerAddr_lt s.world)
  have hcaller_mask : (Uint256.and (Uint256.ofNat s.world.sender.val) (Uint256.ofNat addrMask)).val =
      s.world.sender.val := bitAnd_addrMask_eq s.world.sender.isLt
  have hne : ownerAddr s.world ≠ s.world.sender.val := Ne.symm hnotOwner
  have hev0 : evalExpr oracle escrowFields s
      (.logicalNot (.eq (.bitAnd (.storage "_owner") (.literal addrMask))
        (.bitAnd .caller (.literal addrMask)))) = some 1 := by
    rw [evalExpr_logicalNot (evalExpr_eq
      (evalExpr_bitAnd (evalExpr_storage_owner oracle s) (evalExpr_literal _ _ _ _))
      (evalExpr_bitAnd (evalExpr_caller oracle escrowFields s) (evalExpr_literal _ _ _ _))),
      wordNormalize_lt addrMask (by decide)]
    simp only [howner_mask, hcaller_mask, decide_eq_false hne, boolWord, Bool.false_eq_true, ↓reduceIte, decide_true]
  rw [step_letVar hev0]
  apply step_ite_true_not_nr (v := 1) (by simp only [evalExpr_localVar, lookup_bind_same']) one_ne_zero
  have hev1 : evalExpr oracle escrowFields { s with bindings := bindValue s.bindings tmp0 1 }
      (.bitAnd .caller (.literal addrMask)) = some s.world.sender.val := by
    rw [evalExpr_bitAnd (evalExpr_caller _ _ _) (evalExpr_literal _ _ _ _),
      wordNormalize_lt addrMask (by decide), hcaller_mask]
  rw [step_letVar hev1]
  exact execStmtList_requireError_zero_not_nr oracle escrowFields _
    "OwnableUnauthorizedAccount" [.localVar tmp1] []

/-! =========================================================================
    SECTION 3: Access Control (`onlyOwner`, `pendingOwner`, `renounceOwnership`)
    ========================================================================= -/

/-- `renounceOwnership()` ALWAYS reverts with `BadConfig` (governance can never be renounced). -/
theorem shillbotEscrow_renounceOwnership_always_reverts (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 17).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hbody : (escrowFn 17).body = [.requireError (.literal 0) "BadConfig" []] := rfl
  rw [hbody] at hexec
  have hfail : result.success = false :=
    executeBody_revert_not_success oracle before bindings _ result hexec
      (execStmtList_requireError_zero_not_nr oracle escrowFields _ "BadConfig" [] [])
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-- `pause()` ALWAYS reverts when `msg.sender ≠ _owner`. -/
theorem pause_reverts_if_not_owner (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hnotOwner : before.sender.val ≠ ownerAddr before)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 36).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hpre : (escrowFn 36).body =
      .letVar "_verity_slice_tmp_0" (.logicalNot (.eq (.bitAnd (.storage "_owner") (.literal addrMask))
          (.bitAnd .caller (.literal addrMask)))) ::
      .ite (.localVar "_verity_slice_tmp_0")
        [.letVar "_verity_slice_tmp_1" (.bitAnd .caller (.literal addrMask)),
         .requireError (.literal 0) "OwnableUnauthorizedAccount" [.localVar "_verity_slice_tmp_1"]]
        [] ::
      (escrowFn 36).body.drop 2 := rfl
  rw [hpre] at hexec
  have hfail : result.success = false :=
    executeBody_revert_not_success oracle before bindings _ result hexec
      (execStmtList_onlyOwner_guard_not_nr oracle _ "_verity_slice_tmp_0" "_verity_slice_tmp_1" _ hnotOwner)
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-- `unpause()` ALWAYS reverts when `msg.sender ≠ _owner`. -/
theorem unpause_reverts_if_not_owner (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hnotOwner : before.sender.val ≠ ownerAddr before)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 37).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hpre : (escrowFn 37).body =
      .letVar "_verity_slice_tmp_0" (.logicalNot (.eq (.bitAnd (.storage "_owner") (.literal addrMask))
          (.bitAnd .caller (.literal addrMask)))) ::
      .ite (.localVar "_verity_slice_tmp_0")
        [.letVar "_verity_slice_tmp_1" (.bitAnd .caller (.literal addrMask)),
         .requireError (.literal 0) "OwnableUnauthorizedAccount" [.localVar "_verity_slice_tmp_1"]]
        [] ::
      (escrowFn 37).body.drop 2 := rfl
  rw [hpre] at hexec
  have hfail : result.success = false :=
    executeBody_revert_not_success oracle before bindings _ result hexec
      (execStmtList_onlyOwner_guard_not_nr oracle _ "_verity_slice_tmp_0" "_verity_slice_tmp_1" _ hnotOwner)
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-- `setConfig(cfg)` ALWAYS reverts when `msg.sender ≠ _owner`. -/
theorem setConfig_reverts_if_not_owner (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hnotOwner : before.sender.val ≠ ownerAddr before)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 21).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hpre : (escrowFn 21).body =
      .letVar "_verity_slice_tmp_0" (.literal 4) ::
      .letVar "_verity_slice_tmp_1" (.logicalNot (.eq (.bitAnd (.storage "_owner") (.literal addrMask))
          (.bitAnd .caller (.literal addrMask)))) ::
      .ite (.localVar "_verity_slice_tmp_1")
        [.letVar "_verity_slice_tmp_2" (.bitAnd .caller (.literal addrMask)),
         .requireError (.literal 0) "OwnableUnauthorizedAccount" [.localVar "_verity_slice_tmp_2"]]
        [] ::
      (escrowFn 21).body.drop 3 := rfl
  rw [hpre] at hexec
  have hfail : result.success = false := by
    apply executeBody_revert_not_success oracle before bindings _ result hexec
    rw [step_letVar (show evalExpr oracle escrowFields _ (.literal 4) = some 4 by rfl)]
    exact execStmtList_onlyOwner_guard_not_nr oracle _ "_verity_slice_tmp_1" "_verity_slice_tmp_2" _ hnotOwner
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-- `transferOwnership(newOwner)` ALWAYS reverts when `msg.sender ≠ _owner`. -/
theorem transferOwnership_reverts_if_not_owner (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hnotOwner : before.sender.val ≠ ownerAddr before)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 49).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hpre : (escrowFn 49).body =
      .ite (.lt (.calldataload (.literal 4)) (.literal 1461501637330902918203684832716283019655932542976)) [] [.revertEmpty] ::
      .letVar "_verity_slice_tmp_0" (.logicalNot (.eq (.bitAnd (.storage "_owner") (.literal addrMask))
          (.bitAnd .caller (.literal addrMask)))) ::
      .ite (.localVar "_verity_slice_tmp_0")
        [.letVar "_verity_slice_tmp_1" (.bitAnd .caller (.literal addrMask)),
         .requireError (.literal 0) "OwnableUnauthorizedAccount" [.localVar "_verity_slice_tmp_1"]]
        [] ::
      (escrowFn 49).body.drop 3 := rfl
  rw [hpre] at hexec
  have hfail : result.success = false := by
    apply executeBody_revert_not_success oracle before bindings _ result hexec
    intro hnr
    obtain ⟨_, heq⟩ := step_ite_revertEmpty (v := boolWord (decide (
      calldataloadWord before.selector before.calldata (wordNormalize 4) <
      wordNormalize 1461501637330902918203684832716283019655932542976)))
      (by simp only [evalExpr, Bind.bind, Option.bind, Pure.pure]; rfl) hnr
    rw [heq] at hnr
    exact execStmtList_onlyOwner_guard_not_nr oracle _ "_verity_slice_tmp_0" "_verity_slice_tmp_1" _ hnotOwner hnr
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-- `resolveChallenge(taskId, challengerWon)` ALWAYS reverts when `msg.sender ≠ _owner`. -/
theorem resolveChallenge_reverts_if_not_owner (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hnotOwner : before.sender.val ≠ ownerAddr before)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 32).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hpre : (escrowFn 32).body =
      .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty] ::
      .ite (.lt (.calldataload (.literal 36)) (.literal 2)) [] [.revertEmpty] ::
      .letVar "_verity_slice_tmp_0" (.logicalNot (.eq (.bitAnd (.storage "_owner") (.literal addrMask))
          (.bitAnd .caller (.literal addrMask)))) ::
      .ite (.localVar "_verity_slice_tmp_0")
        [.letVar "_verity_slice_tmp_1" (.bitAnd .caller (.literal addrMask)),
         .requireError (.literal 0) "OwnableUnauthorizedAccount" [.localVar "_verity_slice_tmp_1"]]
        [] ::
      (escrowFn 32).body.drop 4 := rfl
  rw [hpre] at hexec
  have hfail : result.success = false := by
    apply executeBody_revert_not_success oracle before bindings _ result hexec
    intro hnr
    obtain ⟨_, h1⟩ := step_ite_revertEmpty (v := boolWord (decide (
      calldataloadWord before.selector before.calldata (wordNormalize 4) <
      wordNormalize 18446744073709551616)))
      (by simp only [evalExpr, Bind.bind, Option.bind, Pure.pure]; rfl) hnr
    rw [h1] at hnr
    obtain ⟨_, h2⟩ := step_ite_revertEmpty (v := boolWord (decide (
      calldataloadWord before.selector before.calldata (wordNormalize 36) <
      wordNormalize 2)))
      (by simp only [evalExpr, Bind.bind, Option.bind, Pure.pure]; rfl) hnr
    rw [h2] at hnr
    exact execStmtList_onlyOwner_guard_not_nr oracle _ "_verity_slice_tmp_0" "_verity_slice_tmp_1" _ hnotOwner hnr
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-- `acceptOwnership()` ALWAYS reverts when `msg.sender ≠ _pendingOwner`. -/
theorem acceptOwnership_reverts_if_not_pendingOwner (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hnotPending : before.sender.val ≠ pendingOwnerAddr before)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 18).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hpre : (escrowFn 18).body =
      .letVar "sender" .caller ::
      .letVar "_verity_slice_tmp_0" (.logicalNot (.eq (.bitAnd (.storage "_pendingOwner") (.literal addrMask))
          (.bitAnd (.localVar "sender") (.literal addrMask)))) ::
      .ite (.localVar "_verity_slice_tmp_0")
        [.letVar "_verity_slice_tmp_1" (.bitAnd (.localVar "sender") (.literal addrMask)),
         .requireError (.literal 0) "OwnableUnauthorizedAccount" [.localVar "_verity_slice_tmp_1"]]
        [] ::
      (escrowFn 18).body.drop 3 := rfl
  rw [hpre] at hexec
  have hfail : result.success = false := by
    apply executeBody_revert_not_success oracle before bindings _ result hexec
    let s0 := initDenoteState (beginTransaction before) bindings byteCalls immutables
    have hp_mask : (Uint256.and (Uint256.ofNat (pendingOwnerAddr before)) (Uint256.ofNat addrMask)).val =
        pendingOwnerAddr before := bitAnd_addrMask_eq (pendingOwnerAddr_lt before)
    have hc_mask : (Uint256.and (Uint256.ofNat before.sender.val) (Uint256.ofNat addrMask)).val =
        before.sender.val := bitAnd_addrMask_eq before.sender.isLt
    have hne : pendingOwnerAddr before ≠ before.sender.val := Ne.symm hnotPending
    change ¬ NonRevertingOutcome (execStmtList oracle escrowFields s0 _)
    rw [step_letVar (show evalExpr oracle escrowFields s0 .caller = some before.sender.val by rfl)]
    let s1 := { s0 with bindings := bindValue s0.bindings "sender" before.sender.val }
    have hev0 : evalExpr oracle escrowFields s1
        (.logicalNot (.eq (.bitAnd (.storage "_pendingOwner") (.literal addrMask))
          (.bitAnd (.localVar "sender") (.literal addrMask)))) = some 1 := by
      rw [evalExpr_logicalNot (evalExpr_eq
        (evalExpr_bitAnd (evalExpr_storage_pendingOwner oracle s1) (evalExpr_literal _ _ _ _))
        (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _))),
        wordNormalize_lt addrMask (by decide)]
      change some (boolWord (decide (boolWord (decide (
        (Uint256.and (Uint256.ofNat (pendingOwnerAddr before)) (Uint256.ofNat addrMask)).val =
        (Uint256.and (Uint256.ofNat (lookupValue s1.bindings "sender")) (Uint256.ofNat addrMask)).val)) = 0))) = some 1
      have hlu : lookupValue s1.bindings "sender" = before.sender.val := lookup_bind_same' _ _ _
      rw [hlu, hp_mask, hc_mask]
      simp only [decide_eq_false hne, boolWord, Bool.false_eq_true, ↓reduceIte, decide_true]
    rw [step_letVar hev0]
    let s2 := { s1 with bindings := bindValue s1.bindings "_verity_slice_tmp_0" 1 }
    apply step_ite_true_not_nr (v := 1) (by simp only [evalExpr_localVar, lookup_bind_same']) one_ne_zero
    have hev1 : evalExpr oracle escrowFields s2 (.bitAnd (.localVar "sender") (.literal addrMask)) =
        some before.sender.val := by
      rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
        wordNormalize_lt addrMask (by decide)]
      have hlu : lookupValue s2.bindings "sender" = before.sender.val := by
        simp only [s2, s1, lookup_bind_other' _ "_verity_slice_tmp_0" "sender" _ (by decide),
          lookup_bind_same']
      rw [hlu, hc_mask]
    rw [step_letVar hev1]
    exact execStmtList_requireError_zero_not_nr oracle escrowFields _
      "OwnableUnauthorizedAccount" [.localVar "_verity_slice_tmp_1"] []
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-- `acceptOwnership()` enforces key separation (`EVM-10`): it ALWAYS reverts if the
    incoming owner (`msg.sender`) coincides with `_authorizedSigner` (attester key). -/
theorem acceptOwnership_enforces_key_separation (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hcollision : before.sender.val = authorizedSignerAddr before)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 18).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  by_cases hpend : before.sender.val = pendingOwnerAddr before
  · have hbody : (escrowFn 18).body =
        [ .letVar "sender" .caller,
          .letVar "_verity_slice_tmp_0" (.logicalNot (.eq (.bitAnd (.storage "_pendingOwner") (.literal addrMask))
              (.bitAnd (.localVar "sender") (.literal addrMask)))),
          .ite (.localVar "_verity_slice_tmp_0")
            [.letVar "_verity_slice_tmp_1" (.bitAnd (.localVar "sender") (.literal addrMask)),
             .requireError (.literal 0) "OwnableUnauthorizedAccount" [.localVar "_verity_slice_tmp_1"]] [],
          .setStorage "_pendingOwner" (.literal 0),
          .letVar "oldOwner" (.storage "_owner"),
          .setStorage "_owner" (.bitAnd (.localVar "sender") (.literal addrMask)),
          .letVar "_verity_slice_tmp_2" (.bitAnd (.localVar "oldOwner") (.literal addrMask)),
          .letVar "_verity_slice_tmp_3" (.bitAnd (.localVar "sender") (.literal addrMask)),
          .emit "OwnershipTransferred" [.localVar "_verity_slice_tmp_2", .localVar "_verity_slice_tmp_3"],
          .letVar "_verity_slice_tmp_4" (.eq (.bitAnd (.storage "_owner") (.literal addrMask))
              (.bitAnd (.storage "_authorizedSigner") (.literal addrMask))),
          .ite (.localVar "_verity_slice_tmp_4") [.requireError (.literal 0) "BadConfig" []] [],
          .stop ] := rfl
    rw [hbody] at hexec
    have hfail : result.success = false := by
      apply executeBody_revert_not_success oracle before bindings _ result hexec
      intro hnr
      let s0 := initDenoteState (beginTransaction before) bindings byteCalls immutables
      have hp_mask : (Uint256.and (Uint256.ofNat (pendingOwnerAddr before)) (Uint256.ofNat addrMask)).val =
          pendingOwnerAddr before := bitAnd_addrMask_eq (pendingOwnerAddr_lt before)
      have hc_mask : (Uint256.and (Uint256.ofNat before.sender.val) (Uint256.ofNat addrMask)).val =
          before.sender.val := bitAnd_addrMask_eq before.sender.isLt
      have hs_mask : (Uint256.and (Uint256.ofNat (authorizedSignerAddr before)) (Uint256.ofNat addrMask)).val =
          authorizedSignerAddr before := bitAnd_addrMask_eq (authorizedSignerAddr_lt before)
      change NonRevertingOutcome (execStmtList oracle escrowFields s0 _) at hnr
      rw [step_letVar (show evalExpr oracle escrowFields s0 .caller = some before.sender.val by rfl)] at hnr
      let s1 := { s0 with bindings := bindValue s0.bindings "sender" before.sender.val }
      have hev0 : evalExpr oracle escrowFields s1
          (.logicalNot (.eq (.bitAnd (.storage "_pendingOwner") (.literal addrMask))
            (.bitAnd (.localVar "sender") (.literal addrMask)))) = some 0 := by
        rw [evalExpr_logicalNot (evalExpr_eq
          (evalExpr_bitAnd (evalExpr_storage_pendingOwner oracle s1) (evalExpr_literal _ _ _ _))
          (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _))),
          wordNormalize_lt addrMask (by decide)]
        change some (boolWord (decide (boolWord (decide (
          (Uint256.and (Uint256.ofNat (pendingOwnerAddr before)) (Uint256.ofNat addrMask)).val =
          (Uint256.and (Uint256.ofNat (lookupValue s1.bindings "sender")) (Uint256.ofNat addrMask)).val)) = 0))) = some 0
        have hlu : lookupValue s1.bindings "sender" = before.sender.val := lookup_bind_same' _ _ _
        rw [hlu, hp_mask, hc_mask, hpend.symm]
        simp only [decide_true, boolWord]; rfl
      rw [step_letVar hev0] at hnr
      let s2 := { s1 with bindings := bindValue s1.bindings "_verity_slice_tmp_0" 0 }
      have hite0 : ∀ rest, execStmtList oracle escrowFields s2
          (.ite (.localVar "_verity_slice_tmp_0")
            [.letVar "_verity_slice_tmp_1" (.bitAnd (.localVar "sender") (.literal addrMask)),
             .requireError (.literal 0) "OwnableUnauthorizedAccount" [.localVar "_verity_slice_tmp_1"]] [] :: rest) =
          execStmtList oracle escrowFields s2 rest := by
        intro rest
        simp only [execStmtList, execStmt, evalExpr_localVar, s2, lookup_bind_same',
          bne_self_eq_false, Bool.false_eq_true, ↓reduceIte]
      rw [hite0] at hnr
      let wPend := writeUintFieldSlots escrowFields "_pendingOwner" (beginTransaction before) [1] 0
      let s3 := { s2 with world := wPend }
      have hsetPend : ∀ rest, execStmtList oracle escrowFields s2 (.setStorage "_pendingOwner" (.literal 0) :: rest) =
          execStmtList oracle escrowFields s3 rest := by
        intro rest
        simp only [execStmtList, execStmt, evalExpr_literal, wordNormalize_lt 0 (by decide),
          findFieldWriteSlots_pendingOwner]; rfl
      rw [hsetPend] at hnr
      rw [step_letVar (evalExpr_storage_owner oracle s3)] at hnr
      let s4 := { s3 with bindings := bindValue s3.bindings "oldOwner" (ownerAddr wPend) }
      have hs4_sender : lookupValue s4.bindings "sender" = before.sender.val := by
        simp only [s4, s3, s2, s1,
          lookup_bind_other' _ "oldOwner" "sender" _ (by decide),
          lookup_bind_other' _ "_verity_slice_tmp_0" "sender" _ (by decide), lookup_bind_same']
      let wPost := writeUintFieldSlots escrowFields "_owner" wPend [0] before.sender.val
      let s5 := { s4 with world := wPost }
      have hsetOwn : ∀ rest, execStmtList oracle escrowFields s4
          (.setStorage "_owner" (.bitAnd (.localVar "sender") (.literal addrMask)) :: rest) =
          execStmtList oracle escrowFields s5 rest := by
        intro rest
        have hv : evalExpr oracle escrowFields s4 (.bitAnd (.localVar "sender") (.literal addrMask)) =
            some before.sender.val := by
          rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
            wordNormalize_lt addrMask (by decide), hs4_sender, hc_mask]
        simp only [execStmtList, execStmt, hv, findFieldWriteSlots_owner]; rfl
      rw [hsetOwn] at hnr
      let vOldMask := (Uint256.and (Uint256.ofNat (ownerAddr wPend)) (Uint256.ofNat addrMask)).val
      have hev2 : evalExpr oracle escrowFields s5 (.bitAnd (.localVar "oldOwner") (.literal addrMask)) =
          some vOldMask := by
        rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
          wordNormalize_lt addrMask (by decide)]
        simp only [s5, s4, lookup_bind_same', vOldMask]
      rw [step_letVar hev2] at hnr
      let s6 := { s5 with bindings := bindValue s5.bindings "_verity_slice_tmp_2" vOldMask }
      have hev3 : evalExpr oracle escrowFields s6 (.bitAnd (.localVar "sender") (.literal addrMask)) =
          some before.sender.val := by
        rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
          wordNormalize_lt addrMask (by decide)]
        simp only [s6, s5, lookup_bind_other' _ "_verity_slice_tmp_2" "sender" _ (by decide), hs4_sender, hc_mask]
      rw [step_letVar hev3] at hnr
      let s7 := { s6 with bindings := bindValue s6.bindings "_verity_slice_tmp_3" before.sender.val }
      let wEmit : Verity.ContractState := { wPost with events := wPost.events ++
        [{ name := "OwnershipTransferred",
           args := valuesAsEventArgs [vOldMask, before.sender.val],
           indexedArgs := [] }] }
      let s8 := { s7 with world := wEmit }
      have hemit : ∀ rest, execStmtList oracle escrowFields s7
          (.emit "OwnershipTransferred" [.localVar "_verity_slice_tmp_2", .localVar "_verity_slice_tmp_3"] :: rest) =
          execStmtList oracle escrowFields s8 rest := by
        intro rest
        simp only [execStmtList, execStmt, evalExprList, evalExpr_localVar, Bind.bind, Option.bind,
          Pure.pure, s7, s6,
          lookup_bind_other' _ "_verity_slice_tmp_3" "_verity_slice_tmp_2" _ (by decide),
          lookup_bind_same']; rfl
      rw [hemit] at hnr
      have howner_read : ownerAddr wEmit = before.sender.val := by
        simp only [wEmit, wPost, wPend, ownerAddr, Verity.ContractState.storage_set_events,
          writeUintFieldSlots, findFieldWithResolvedSlot_owner,
          findFieldWithResolvedSlot_pendingOwner, List.map_cons, List.map_nil,
          wordNormalize_lt 0 (by decide), wordNormalize_lt 1 (by decide),
          Bool.false_eq_true, ↓reduceIte, modifyPhysicalSlots_single_same,
          Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
        have hlt : ∀ x, packedWordWrite x before.sender.val { offset := 0, width := 160 } < 2 ^ 256 :=
          fun _ => (Uint256.or _ _).isLt
        rw [Nat.mod_eq_of_lt (hlt _),
            readPacked_packedWordWrite_same _ before.sender.val { offset := 0, width := 160 } (by decide)]
        exact Nat.mod_eq_of_lt before.sender.isLt
      have hsigner_read : authorizedSignerAddr wEmit = authorizedSignerAddr before := by
        simp only [wEmit, wPost, wPend, authorizedSignerAddr, Verity.ContractState.storage_set_events,
          writeUintFieldSlots, findFieldWithResolvedSlot_owner,
          findFieldWithResolvedSlot_pendingOwner, List.map_cons, List.map_nil,
          wordNormalize_lt 0 (by decide), wordNormalize_lt 1 (by decide),
          Bool.false_eq_true, ↓reduceIte,
          modifyPhysicalSlots_single_preserves_other _ 0 3 _ (by decide),
          modifyPhysicalSlots_single_preserves_other _ 1 3 _ (by decide)]
        rfl
      have hev4 : evalExpr oracle escrowFields s8
          (.eq (.bitAnd (.storage "_owner") (.literal addrMask))
            (.bitAnd (.storage "_authorizedSigner") (.literal addrMask))) = some 1 := by
        rw [evalExpr_eq
          (evalExpr_bitAnd (evalExpr_storage_owner oracle s8) (evalExpr_literal _ _ _ _))
          (evalExpr_bitAnd (evalExpr_storage_authorizedSigner oracle s8) (evalExpr_literal _ _ _ _)),
          wordNormalize_lt addrMask (by decide)]
        change some (boolWord (decide (
          (Uint256.and (Uint256.ofNat (ownerAddr wEmit)) (Uint256.ofNat addrMask)).val =
          (Uint256.and (Uint256.ofNat (authorizedSignerAddr wEmit)) (Uint256.ofNat addrMask)).val))) = some 1
        rw [howner_read, hsigner_read, hc_mask, hs_mask, hcollision]
        simp [boolWord]
      rw [step_letVar hev4] at hnr
      obtain ⟨h0, _⟩ := step_ite_requireError
        (show evalExpr oracle escrowFields _ (.localVar "_verity_slice_tmp_4") = some 1 by
          simp only [evalExpr_localVar, lookup_bind_same']) hnr
      exact one_ne_zero h0
    exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩
  · exact acceptOwnership_reverts_if_not_pendingOwner oracle before bindings result hpend hexec

/-- When `pause()` succeeds, `_paused` becomes `1` while `_authorizedSigner` (packed
    into the same physical slot 3, bits 8..168) is preserved bit-for-bit. -/
theorem pause_success_sets_paused_preserves_signer (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 36).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hsuc : result.success = true) :
    before.sender.val = ownerAddr before ∧
    pausedVal before = 0 ∧
    pausedVal result.world = 1 ∧
    authorizedSignerAddr result.world = authorizedSignerAddr before := by
  have hown : before.sender.val = ownerAddr before := by
    by_contra hne
    have hrev := (pause_reverts_if_not_owner oracle before bindings result hne hexec).1
    rw [hrev] at hsuc; cases hsuc
  have hbody : (escrowFn 36).body =
      [ .letVar "_verity_slice_tmp_0" (.logicalNot (.eq (.bitAnd (.storage "_owner") (.literal addrMask))
            (.bitAnd .caller (.literal addrMask)))),
        .ite (.localVar "_verity_slice_tmp_0")
          [.letVar "_verity_slice_tmp_1" (.bitAnd .caller (.literal addrMask)),
           .requireError (.literal 0) "OwnableUnauthorizedAccount" [.localVar "_verity_slice_tmp_1"]] [],
        .letVar "_verity_slice_tmp_2" (.logicalNot (.logicalNot (.storage "_paused"))),
        .ite (.localVar "_verity_slice_tmp_2") [.requireError (.literal 0) "EnforcedPause" []] [],
        .setStorage "_paused" (.literal 1),
        .letVar "_verity_slice_tmp_3" (.bitAnd .caller (.literal addrMask)),
        .emit "Paused" [.localVar "_verity_slice_tmp_3"],
        .stop ] := rfl
  rw [hbody, executeBody_eq_finishFrame] at hexec
  let s0 := initDenoteState (beginTransaction before) bindings byteCalls immutables
  change finishFrame (beginTransaction before) (execStmtList oracle escrowFields s0 _) = .ok result at hexec
  have hnr := nonReverting_of_finishFrame_success hexec hsuc
  have ho_mask : (Uint256.and (Uint256.ofNat (ownerAddr before)) (Uint256.ofNat addrMask)).val =
      ownerAddr before := bitAnd_addrMask_eq (ownerAddr_lt before)
  have hc_mask : (Uint256.and (Uint256.ofNat before.sender.val) (Uint256.ofNat addrMask)).val =
      before.sender.val := bitAnd_addrMask_eq before.sender.isLt
  have hev0 : evalExpr oracle escrowFields s0
      (.logicalNot (.eq (.bitAnd (.storage "_owner") (.literal addrMask))
        (.bitAnd .caller (.literal addrMask)))) = some 0 := by
    rw [evalExpr_logicalNot (evalExpr_eq
      (evalExpr_bitAnd (evalExpr_storage_owner oracle s0) (evalExpr_literal _ _ _ _))
      (evalExpr_bitAnd (evalExpr_caller _ _ _) (evalExpr_literal _ _ _ _))),
      wordNormalize_lt addrMask (by decide)]
    change some (boolWord (decide (boolWord (decide (
      (Uint256.and (Uint256.ofNat (ownerAddr before)) (Uint256.ofNat addrMask)).val =
      (Uint256.and (Uint256.ofNat before.sender.val) (Uint256.ofNat addrMask)).val)) = 0))) = some 0
    simp only [ho_mask, hown, decide_true, boolWord]; rfl
  rw [step_letVar hev0] at hexec hnr
  let s1 := { s0 with bindings := bindValue s0.bindings "_verity_slice_tmp_0" 0 }
  have hite0 : ∀ rest, execStmtList oracle escrowFields s1
      (.ite (.localVar "_verity_slice_tmp_0")
        [.letVar "_verity_slice_tmp_1" (.bitAnd .caller (.literal addrMask)),
         .requireError (.literal 0) "OwnableUnauthorizedAccount" [.localVar "_verity_slice_tmp_1"]] [] :: rest) =
      execStmtList oracle escrowFields s1 rest := by
    intro rest
    simp only [execStmtList, execStmt, evalExpr_localVar, s1, lookup_bind_same',
      bne_self_eq_false, Bool.false_eq_true, ↓reduceIte]
  rw [hite0] at hexec hnr
  have hev2 : evalExpr oracle escrowFields s1 (.logicalNot (.logicalNot (.storage "_paused"))) =
      some (boolWord (decide (boolWord (decide (pausedVal before = 0)) = 0))) := by
    rw [evalExpr_logicalNot (evalExpr_logicalNot (evalExpr_storage_paused oracle s1))]; rfl
  rw [step_letVar hev2] at hexec hnr
  obtain ⟨hp_bool0, hite2⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields _ (.localVar "_verity_slice_tmp_2") =
      some (boolWord (decide (boolWord (decide (pausedVal before = 0)) = 0))) by
      simp only [evalExpr_localVar, lookup_bind_same']) hnr
  have hp0 : pausedVal before = 0 := by
    by_contra hne; simp [hne, boolWord] at hp_bool0
  rw [hite2] at hexec
  simp only [execStmtList, execStmt, evalExpr, evalExprList, Bind.bind, Option.bind, Pure.pure,
    wordNormalize_lt 1 (by decide), wordNormalize_lt addrMask (by decide),
    findFieldWriteSlots_paused, writeUintFieldSlots, findFieldWithResolvedSlot_paused,
    List.map_cons, List.map_nil, wordNormalize_lt 3 (by decide),
    lookup_bind_same', Bool.false_eq_true, ↓reduceIte, finishFrame, Except.ok.injEq] at hexec
  cases hexec
  have hlt : ∀ x, packedWordWrite x 1 { offset := 0, width := 8 } < 2 ^ 256 :=
    fun _ => (Uint256.or _ _).isLt
  refine ⟨hown, hp0, ?_, ?_⟩
  · dsimp only [pausedVal, s1, s0, initDenoteState]
    simp only [Verity.ContractState.storage_set_events, modifyPhysicalSlots_single_same,
      Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
    rw [Nat.mod_eq_of_lt (hlt _),
      readPacked_packedWordWrite_same _ 1 { offset := 0, width := 8 } (by decide)]
    decide
  · dsimp only [authorizedSignerAddr, s1, s0, initDenoteState]
    simp only [Verity.ContractState.storage_set_events, modifyPhysicalSlots_single_same,
      Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
    rw [Nat.mod_eq_of_lt (hlt _)]
    exact readPacked_packedWordWrite_disjoint _ 1 { offset := 0, width := 8 }
      { offset := 8, width := 160 } (by decide) (by decide) (Or.inl (by decide))

/-- When `unpause()` succeeds, `_paused` becomes `0` while `_authorizedSigner` (packed
    into the same physical slot 3, bits 8..168) is preserved bit-for-bit. -/
theorem unpause_success_clears_paused_preserves_signer (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 37).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hsuc : result.success = true) :
    before.sender.val = ownerAddr before ∧
    pausedVal before ≠ 0 ∧
    pausedVal result.world = 0 ∧
    authorizedSignerAddr result.world = authorizedSignerAddr before := by
  have hown : before.sender.val = ownerAddr before := by
    by_contra hne
    have hrev := (unpause_reverts_if_not_owner oracle before bindings result hne hexec).1
    rw [hrev] at hsuc; cases hsuc
  have hbody : (escrowFn 37).body =
      [ .letVar "_verity_slice_tmp_0" (.logicalNot (.eq (.bitAnd (.storage "_owner") (.literal addrMask))
            (.bitAnd .caller (.literal addrMask)))),
        .ite (.localVar "_verity_slice_tmp_0")
          [.letVar "_verity_slice_tmp_1" (.bitAnd .caller (.literal addrMask)),
           .requireError (.literal 0) "OwnableUnauthorizedAccount" [.localVar "_verity_slice_tmp_1"]] [],
        .letVar "_verity_slice_tmp_2" (.logicalNot (.logicalNot (.logicalNot (.storage "_paused")))),
        .ite (.localVar "_verity_slice_tmp_2") [.requireError (.literal 0) "ExpectedPause" []] [],
        .setStorage "_paused" (.literal 0),
        .letVar "_verity_slice_tmp_3" (.bitAnd .caller (.literal addrMask)),
        .emit "Unpaused" [.localVar "_verity_slice_tmp_3"],
        .stop ] := rfl
  rw [hbody, executeBody_eq_finishFrame] at hexec
  let s0 := initDenoteState (beginTransaction before) bindings byteCalls immutables
  change finishFrame (beginTransaction before) (execStmtList oracle escrowFields s0 _) = .ok result at hexec
  have hnr := nonReverting_of_finishFrame_success hexec hsuc
  have ho_mask : (Uint256.and (Uint256.ofNat (ownerAddr before)) (Uint256.ofNat addrMask)).val =
      ownerAddr before := bitAnd_addrMask_eq (ownerAddr_lt before)
  have hc_mask : (Uint256.and (Uint256.ofNat before.sender.val) (Uint256.ofNat addrMask)).val =
      before.sender.val := bitAnd_addrMask_eq before.sender.isLt
  have hev0 : evalExpr oracle escrowFields s0
      (.logicalNot (.eq (.bitAnd (.storage "_owner") (.literal addrMask))
        (.bitAnd .caller (.literal addrMask)))) = some 0 := by
    rw [evalExpr_logicalNot (evalExpr_eq
      (evalExpr_bitAnd (evalExpr_storage_owner oracle s0) (evalExpr_literal _ _ _ _))
      (evalExpr_bitAnd (evalExpr_caller _ _ _) (evalExpr_literal _ _ _ _))),
      wordNormalize_lt addrMask (by decide)]
    change some (boolWord (decide (boolWord (decide (
      (Uint256.and (Uint256.ofNat (ownerAddr before)) (Uint256.ofNat addrMask)).val =
      (Uint256.and (Uint256.ofNat before.sender.val) (Uint256.ofNat addrMask)).val)) = 0))) = some 0
    simp only [ho_mask, hown, decide_true, boolWord]; rfl
  rw [step_letVar hev0] at hexec hnr
  let s1 := { s0 with bindings := bindValue s0.bindings "_verity_slice_tmp_0" 0 }
  have hite0 : ∀ rest, execStmtList oracle escrowFields s1
      (.ite (.localVar "_verity_slice_tmp_0")
        [.letVar "_verity_slice_tmp_1" (.bitAnd .caller (.literal addrMask)),
         .requireError (.literal 0) "OwnableUnauthorizedAccount" [.localVar "_verity_slice_tmp_1"]] [] :: rest) =
      execStmtList oracle escrowFields s1 rest := by
    intro rest
    simp only [execStmtList, execStmt, evalExpr_localVar, s1, lookup_bind_same',
      bne_self_eq_false, Bool.false_eq_true, ↓reduceIte]
  rw [hite0] at hexec hnr
  have hev2 : evalExpr oracle escrowFields s1
      (.logicalNot (.logicalNot (.logicalNot (.storage "_paused")))) =
      some (boolWord (decide (boolWord (decide (boolWord (decide (pausedVal before = 0)) = 0)) = 0))) := by
    rw [evalExpr_logicalNot (evalExpr_logicalNot (evalExpr_logicalNot (evalExpr_storage_paused oracle s1)))]; rfl
  rw [step_letVar hev2] at hexec hnr
  obtain ⟨hp_bool0, hite2⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields _ (.localVar "_verity_slice_tmp_2") =
      some (boolWord (decide (boolWord (decide (boolWord (decide (pausedVal before = 0)) = 0)) = 0))) by
      simp only [evalExpr_localVar, lookup_bind_same']) hnr
  have hp_ne0 : pausedVal before ≠ 0 := by
    intro h0; simp [h0, boolWord] at hp_bool0
  rw [hite2] at hexec
  simp only [execStmtList, execStmt, evalExpr, evalExprList, Bind.bind, Option.bind, Pure.pure,
    wordNormalize_lt 0 (by decide), wordNormalize_lt addrMask (by decide),
    findFieldWriteSlots_paused, writeUintFieldSlots, findFieldWithResolvedSlot_paused,
    List.map_cons, List.map_nil, wordNormalize_lt 3 (by decide),
    lookup_bind_same', Bool.false_eq_true, ↓reduceIte, finishFrame, Except.ok.injEq] at hexec
  cases hexec
  have hlt : ∀ x, packedWordWrite x 0 { offset := 0, width := 8 } < 2 ^ 256 :=
    fun _ => (Uint256.or _ _).isLt
  refine ⟨hown, hp_ne0, ?_, ?_⟩
  · dsimp only [pausedVal, s1, s0, initDenoteState]
    simp only [Verity.ContractState.storage_set_events, modifyPhysicalSlots_single_same,
      Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
    rw [Nat.mod_eq_of_lt (hlt _),
      readPacked_packedWordWrite_same _ 0 { offset := 0, width := 8 } (by decide)]
    decide
  · dsimp only [authorizedSignerAddr, s1, s0, initDenoteState]
    simp only [Verity.ContractState.storage_set_events, modifyPhysicalSlots_single_same,
      Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
    rw [Nat.mod_eq_of_lt (hlt _)]
    exact readPacked_packedWordWrite_disjoint _ 0 { offset := 0, width := 8 }
      { offset := 8, width := 160 } (by decide) (by decide) (Or.inl (by decide))

/-! =========================================================================
    SECTION 4: `cancelTask` PR #115 (`GHSA-jhx9-j2m3-757w`) Security Invariants
    ========================================================================= -/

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
        .ite (.lt (.add (.localVar "_verity_slice_tmp_14") (.localVar "_verity_slice_tmp_13")) (.localVar "_verity_slice_tmp_14")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_15" (.add (.localVar "_verity_slice_tmp_14") (.localVar "_verity_slice_tmp_13"))],
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_12") "__solidity_value" (.localVar "_verity_slice_tmp_15"),
        .letVar "_verity_slice_tmp_16" (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)),
        .letVar "_verity_slice_tmp_17" (.bitAnd (.localVar "escrow") (.literal u128Mask)),
        .letVar "_verity_slice_tmp_18" (.bitAnd (.localVar "_verity_slice_tmp_17") (.literal u128Mask)),
        .emit "TaskCancelled" [.param "taskId", .localVar "_verity_slice_tmp_16", .localVar "_verity_slice_tmp_18"],
        .stop ] := rfl

private def cancelTaskGuards : List Stmt :=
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
    .ite (.localVar "_verity_slice_tmp_10") [] [.panicCode (.literal 1)] ]

private def cancelTaskEffects : List Stmt :=
  [ .setStructMember "_tasks" (.param "taskId") "state" (.literal 6),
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
    .stop ]

private theorem cancelTask_body_split :
    (escrowFn 23).body = cancelTaskGuards ++ cancelTaskEffects := rfl

/-- Guard phase of `cancelTask(taskId)` (first 21 statements, pure reads/checks). -/
private theorem cancelTask_guards_spec (oracle : DenoteOracle)
    (s : DenoteState) (rest : List Stmt)
    (hnr : NonRevertingOutcome (execStmtList oracle escrowFields s (cancelTaskGuards ++ rest))) :
    let tid := lookupValue s.bindings "taskId"
    let client := taskClient oracle s.world tid
    let escrow := taskEscrow oracle s.world tid
    client ≠ 0 ∧
    taskState oracle s.world tid = 0 ∧
    ¬(taskVerificationKind oracle s.world tid = 1 ∧ taskRequiresApproval oracle s.world tid = 0) ∧
    s.world.sender.val = client ∧
    taskPayment oracle s.world tid = 0 ∧
    taskFee oracle s.world tid = 0 ∧
    ∃ b14,
      lookupValue b14 "taskId" = tid ∧
      lookupValue b14 "escrow" = escrow ∧
      execStmtList oracle escrowFields s (cancelTaskGuards ++ rest) =
        execStmtList oracle escrowFields (setWB s s.world b14) rest := by
  intro tid client escrow
  unfold cancelTaskGuards at hnr ⊢
  simp only [List.cons_append, List.nil_append] at hnr ⊢
  rw [← setWB_self s] at hnr
  let w0 := s.world
  let b0 := s.bindings
  have hcm : (Uint256.and (Uint256.ofNat client) (Uint256.ofNat addrMask)).val = client :=
    bitAnd_addrMask_eq (taskClient_lt oracle w0 tid)
  have hsm : (Uint256.and (Uint256.ofNat (taskState oracle w0 tid)) (Uint256.ofNat 255)).val =
      taskState oracle w0 tid := bitAnd_u8Mask_eq (taskState_lt oracle w0 tid)
  have hkm : (Uint256.and (Uint256.ofNat (taskVerificationKind oracle w0 tid)) (Uint256.ofNat 255)).val =
      taskVerificationKind oracle w0 tid := bitAnd_u8Mask_eq (taskVerificationKind_lt oracle w0 tid)
  have hsendm : (Uint256.and (Uint256.ofNat w0.sender.val) (Uint256.ofNat addrMask)).val =
      w0.sender.val := bitAnd_addrMask_eq w0.sender.isLt
  have hem : (Uint256.and (Uint256.ofNat escrow) (Uint256.ofNat u128Mask)).val = escrow :=
    bitAnd_u128Mask_eq (taskEscrow_lt oracle w0 tid)
  have hpm : (Uint256.and (Uint256.ofNat (taskPayment oracle w0 tid)) (Uint256.ofNat u128Mask)).val =
      taskPayment oracle w0 tid := bitAnd_u128Mask_eq (readPacked_lt _ _)
  have hfm : (Uint256.and (Uint256.ofNat (taskFee oracle w0 tid)) (Uint256.ofNat u128Mask)).val =
      taskFee oracle w0 tid := bitAnd_u128Mask_eq (readPacked_lt _ _)
  obtain ⟨_, hs1⟩ := step_ite_revertEmpty
    (evalExpr_lt (evalExpr_calldataload (evalExpr_literal oracle escrowFields _ 4))
      (evalExpr_literal oracle escrowFields _ 18446744073709551616)) hnr
  rw [hs1] at hnr
  obtain ⟨b1, hb1_same, hb1_other, hs2⟩ := step_letVar_wb hnr (v := boolWord (decide (client = 0)))
    (by rw [evalExpr_eq
          (evalExpr_bitAnd (evalExpr_structMember_tasks_client oracle (setWB s w0 b0) (.param "taskId") tid rfl)
            (evalExpr_literal _ _ _ _))
          (evalExpr_literal _ _ _ _),
        wordNormalize_lt addrMask (by decide), wordNormalize_lt 0 (by decide), setWB_world, hcm])
  rw [hs2] at hnr
  have htid1 : lookupValue b1 "taskId" = tid := by rw [hb1_other _ (by decide)]
  obtain ⟨h0_b, hs3⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields (setWB s w0 b1) (.localVar "_verity_slice_tmp_0") =
      some (boolWord (decide (client = 0))) by simp only [evalExpr_localVar, setWB_bindings, hb1_same]) hnr
  have hclient_ne0 : client ≠ 0 := by intro h; simp [h, boolWord] at h0_b
  rw [hs3] at hnr
  obtain ⟨b2, hb2_same, hb2_other, hs4⟩ := step_letVar_wb hnr
    (evalExpr_structMember_tasks_state oracle (setWB s w0 b1) (.param "taskId") tid
      (by simp only [evalExpr_param, setWB_bindings, htid1]))
  rw [hs4] at hnr
  have htid2 : lookupValue b2 "taskId" = tid := by rw [hb2_other _ (by decide), htid1]
  obtain ⟨_, hs5⟩ := step_ite_panicCode
    (evalExpr_lt (evalExpr_localVar oracle escrowFields (setWB s w0 b2) "_verity_slice_tmp_1")
      (evalExpr_literal oracle escrowFields (setWB s w0 b2) 9)) hnr
  rw [hs5] at hnr
  obtain ⟨b3, hb3_same, hb3_other, hs6⟩ := step_letVar_wb hnr (v := taskState oracle w0 tid)
    (by rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
        wordNormalize_lt 255 (by decide), setWB_bindings, hb2_same, setWB_world, hsm])
  rw [hs6] at hnr
  have htid3 : lookupValue b3 "taskId" = tid := by rw [hb3_other _ (by decide), htid2]
  obtain ⟨b4, hb4_same, hb4_other, hs7⟩ := step_letVar_wb hnr
    (v := boolWord (decide (boolWord (decide (taskState oracle w0 tid = 0)) = 0)))
    (by rw [evalExpr_logicalNot (evalExpr_eq (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _)),
        wordNormalize_lt 0 (by decide), setWB_bindings, hb3_same])
  rw [hs7] at hnr
  have htid4 : lookupValue b4 "taskId" = tid := by rw [hb4_other _ (by decide), htid3]
  obtain ⟨h3_b, hs8⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields (setWB s w0 b4) (.localVar "_verity_slice_tmp_3") =
      some (boolWord (decide (boolWord (decide (taskState oracle w0 tid = 0)) = 0))) by
      simp only [evalExpr_localVar, setWB_bindings, hb4_same]) hnr
  have hst0 : taskState oracle w0 tid = 0 := by by_contra h; simp [h, boolWord] at h3_b
  rw [hs8] at hnr
  let vKind1 := boolWord (decide (taskVerificationKind oracle w0 tid = 1))
  let vNoApp := boolWord (decide (boolWord (decide (boolWord (decide (taskRequiresApproval oracle w0 tid = 0)) = 0)) = 0))
  let vBadOpen := if vKind1 ≠ 0 then vNoApp else vKind1
  obtain ⟨b5, hb5_same, hb5_other, hs9⟩ := step_letVar_wb hnr (v := vKind1)
    (by rw [evalExpr_eq
          (evalExpr_bitAnd
            (evalExpr_structMember_tasks_verificationKind oracle (setWB s w0 b4) (.param "taskId") tid
              (by simp only [evalExpr_param, setWB_bindings, htid4]))
            (evalExpr_literal _ _ _ _))
          (evalExpr_literal _ _ _ _),
        wordNormalize_lt 255 (by decide), wordNormalize_lt 1 (by decide), setWB_world, hkm])
  rw [hs9] at hnr
  have htid5 : lookupValue b5 "taskId" = tid := by rw [hb5_other _ (by decide), htid4]
  obtain ⟨b6, hb6_same, hb6_other, hs10⟩ := step_letVar_wb hnr (v := vKind1)
    (by simp only [evalExpr_localVar, setWB_bindings, hb5_same])
  rw [hs10] at hnr
  have htid6 : lookupValue b6 "taskId" = tid := by rw [hb6_other _ (by decide), htid5]
  have htmp4_6 : lookupValue b6 "_verity_slice_tmp_4" = vKind1 := by rw [hb6_other _ (by decide), hb5_same]
  obtain ⟨b7, hb7_same, hb7_other, hs11⟩ := step_ite_assignVar_wb hnr (cv := vKind1) (rv := vNoApp)
    (by simp only [evalExpr_localVar, setWB_bindings, htmp4_6])
    (fun _ => by
      rw [evalExpr_logicalNot (evalExpr_logicalNot (evalExpr_logicalNot
        (evalExpr_structMember_tasks_requiresApproval oracle (setWB s w0 b6) (.param "taskId") tid
          (by simp only [evalExpr_param, setWB_bindings, htid6]))))]; rfl)
  rw [hs11] at hnr
  have htid7 : lookupValue b7 "taskId" = tid := by rw [hb7_other _ (by decide), htid6]
  have htmp5_7 : lookupValue b7 "_verity_slice_tmp_5" = vBadOpen := by rw [hb7_same, hb6_same]
  obtain ⟨b8, hb8_same, hb8_other, hs12⟩ := step_letVar_wb hnr (v := vBadOpen)
    (by simp only [evalExpr_localVar, setWB_bindings, htmp5_7])
  rw [hs12] at hnr
  have htid8 : lookupValue b8 "taskId" = tid := by rw [hb8_other _ (by decide), htid7]
  obtain ⟨h6_b, hs13⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields (setWB s w0 b8) (.localVar "_verity_slice_tmp_6") = some vBadOpen by
      simp only [evalExpr_localVar, setWB_bindings, hb8_same]) hnr
  have hnot_open_comp : ¬(taskVerificationKind oracle w0 tid = 1 ∧
      taskRequiresApproval oracle w0 tid = 0) := by
    rintro ⟨hk1, hr0⟩; simp [vBadOpen, vKind1, vNoApp, hk1, hr0, boolWord] at h6_b
  rw [hs13] at hnr
  obtain ⟨b9, hb9_same, hb9_other, hs14⟩ := step_letVar_wb hnr
    (v := boolWord (decide (boolWord (decide (w0.sender.val = client)) = 0)))
    (by rw [evalExpr_logicalNot (evalExpr_eq
          (evalExpr_bitAnd (evalExpr_caller _ _ _) (evalExpr_literal _ _ _ _))
          (evalExpr_bitAnd
            (evalExpr_structMember_tasks_client oracle (setWB s w0 b8) (.param "taskId") tid
              (by simp only [evalExpr_param, setWB_bindings, htid8]))
            (evalExpr_literal _ _ _ _))),
        wordNormalize_lt addrMask (by decide), setWB_world, hsendm, hcm])
  rw [hs14] at hnr
  have htid9 : lookupValue b9 "taskId" = tid := by rw [hb9_other _ (by decide), htid8]
  obtain ⟨h7_b, hs15⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields (setWB s w0 b9) (.localVar "_verity_slice_tmp_7") =
      some (boolWord (decide (boolWord (decide (w0.sender.val = client)) = 0))) by
      simp only [evalExpr_localVar, setWB_bindings, hb9_same]) hnr
  have hsender_eq : w0.sender.val = client := by by_contra h; simp [h, boolWord] at h7_b
  rw [hs15] at hnr
  obtain ⟨b10, hb10_same, hb10_other, hs16⟩ := step_letVar_wb hnr (v := escrow)
    (by rw [evalExpr_bitAnd
          (evalExpr_structMember_tasks_escrowWei oracle (setWB s w0 b9) (.param "taskId") tid
            (by simp only [evalExpr_param, setWB_bindings, htid9]))
          (evalExpr_literal _ _ _ _),
        wordNormalize_lt u128Mask (by decide), setWB_world, hem])
  rw [hs16] at hnr
  have htid10 : lookupValue b10 "taskId" = tid := by rw [hb10_other _ (by decide), htid9]
  let vPay0 := boolWord (decide (taskPayment oracle w0 tid = 0))
  let vFee0 := boolWord (decide (taskFee oracle w0 tid = 0))
  let vBoth0 := if vPay0 ≠ 0 then vFee0 else vPay0
  obtain ⟨b11, hb11_same, hb11_other, hs17⟩ := step_letVar_wb hnr (v := vPay0)
    (by rw [evalExpr_eq
          (evalExpr_bitAnd
            (evalExpr_structMember_tasks_paymentWei oracle (setWB s w0 b10) (.param "taskId") tid
              (by simp only [evalExpr_param, setWB_bindings, htid10]))
            (evalExpr_literal _ _ _ _))
          (evalExpr_literal _ _ _ _),
        wordNormalize_lt u128Mask (by decide), wordNormalize_lt 0 (by decide), setWB_world, hpm])
  rw [hs17] at hnr
  have htid11 : lookupValue b11 "taskId" = tid := by rw [hb11_other _ (by decide), htid10]
  have hesc11 : lookupValue b11 "escrow" = escrow := by rw [hb11_other _ (by decide), hb10_same]
  obtain ⟨b12, hb12_same, hb12_other, hs18⟩ := step_letVar_wb hnr (v := vPay0)
    (by simp only [evalExpr_localVar, setWB_bindings, hb11_same])
  rw [hs18] at hnr
  have htid12 : lookupValue b12 "taskId" = tid := by rw [hb12_other _ (by decide), htid11]
  have hesc12 : lookupValue b12 "escrow" = escrow := by rw [hb12_other _ (by decide), hesc11]
  have htmp8_12 : lookupValue b12 "_verity_slice_tmp_8" = vPay0 := by rw [hb12_other _ (by decide), hb11_same]
  obtain ⟨b13, hb13_same, hb13_other, hs19⟩ := step_ite_assignVar_wb hnr (cv := vPay0) (rv := vFee0)
    (by simp only [evalExpr_localVar, setWB_bindings, htmp8_12])
    (fun _ => by
      rw [evalExpr_eq
        (evalExpr_bitAnd
          (evalExpr_structMember_tasks_feeWei oracle (setWB s w0 b12) (.param "taskId") tid
            (by simp only [evalExpr_param, setWB_bindings, htid12]))
          (evalExpr_literal _ _ _ _))
        (evalExpr_literal _ _ _ _),
      wordNormalize_lt u128Mask (by decide), wordNormalize_lt 0 (by decide), setWB_world, hfm])
  rw [hs19] at hnr
  have htid13 : lookupValue b13 "taskId" = tid := by rw [hb13_other _ (by decide), htid12]
  have hesc13 : lookupValue b13 "escrow" = escrow := by rw [hb13_other _ (by decide), hesc12]
  have htmp9_13 : lookupValue b13 "_verity_slice_tmp_9" = vBoth0 := by rw [hb13_same, hb12_same]
  obtain ⟨b14, hb14_same, hb14_other, hs20⟩ := step_letVar_wb hnr (v := vBoth0)
    (by simp only [evalExpr_localVar, setWB_bindings, htmp9_13])
  rw [hs20] at hnr
  have htid14 : lookupValue b14 "taskId" = tid := by rw [hb14_other _ (by decide), htid13]
  have hesc14 : lookupValue b14 "escrow" = escrow := by rw [hb14_other _ (by decide), hesc13]
  obtain ⟨h10_b, hs21⟩ := step_ite_panicCode
    (show evalExpr oracle escrowFields (setWB s w0 b14) (.localVar "_verity_slice_tmp_10") = some vBoth0 by
      simp only [evalExpr_localVar, setWB_bindings, hb14_same]) hnr
  have hpay0 : taskPayment oracle w0 tid = 0 := by
    by_contra h; simp [vBoth0, vPay0, h, boolWord] at h10_b
  have hfee0 : taskFee oracle w0 tid = 0 := by
    by_contra h; simp [vBoth0, vPay0, vFee0, hpay0, h, boolWord] at h10_b
  refine ⟨hclient_ne0, hst0, hnot_open_comp, hsender_eq, hpay0, hfee0, b14, htid14, hesc14, ?_⟩
  conv_lhs => rw [← setWB_self s]
  rw [hs1, hs2, hs3, hs4, hs5, hs6, hs7, hs8, hs9, hs10, hs11, hs12, hs13, hs14, hs15, hs16,
      hs17, hs18, hs19, hs20, hs21]

private theorem cancelTask_tail_readOnly :
    isReadOnlyList (cancelTaskEffects.drop 8) = true := by decide

/-- Unified kernel for `cancelTask(taskId)` on an arbitrary `DenoteState` (reused by both
    top-level `executeBody` and reentrant `executeReentrantBody` calls in Tier 2!). -/
private theorem cancelTask_core_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (initWorld : Verity.ContractState) (s : DenoteState) (result : FrameResult)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s (escrowFn 23).body) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue s.bindings "taskId"
    let client := taskClient oracle s.world tid
    let escrow := taskEscrow oracle s.world tid
    client ≠ 0 ∧
    taskState oracle s.world tid = 0 ∧
    ¬(taskVerificationKind oracle s.world tid = 1 ∧ taskRequiresApproval oracle s.world tid = 0) ∧
    s.world.sender.val = client ∧
    taskPayment oracle s.world tid = 0 ∧
    taskFee oracle s.world tid = 0 ∧
    withdrawableVal oracle s.world client + escrow < 2 ^ 256 ∧
    taskState oracle result.world tid = 6 ∧
    withdrawableVal oracle result.world client = withdrawableVal oracle s.world client + escrow ∧
    (∀ a, a < 2 ^ 160 → a ≠ client →
      withdrawableVal oracle result.world a = withdrawableVal oracle s.world a) ∧
    (∀ id, id < 2 ^ 64 → id ≠ tid % 2 ^ 64 →
      taskState oracle result.world id = taskState oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskClient oracle result.world id = taskClient oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskEscrow oracle result.world id = taskEscrow oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskBond oracle result.world id = taskBond oracle s.world id) ∧
    nextTaskIdVal result.world = nextTaskIdVal s.world ∧
    result.world.selfBalance = s.world.selfBalance := by
  intro tid client escrow
  let w0 := s.world
  rw [cancelTask_body_split] at hexec
  have hnr := nonReverting_of_finishFrame_success hexec hsuc
  obtain ⟨hclient_ne0, hst0, hnot_open_comp, hsender_eq, hpay0, hfee0, b14, htid14, hesc14, hguards⟩ :=
    cancelTask_guards_spec oracle s cancelTaskEffects hnr
  rw [hguards] at hexec hnr
  have hcm : (Uint256.and (Uint256.ofNat client) (Uint256.ofNat addrMask)).val = client :=
    bitAnd_addrMask_eq (taskClient_lt oracle w0 tid)
  have heff : cancelTaskEffects =
      .setStructMember "_tasks" (.param "taskId") "state" (.literal 6) ::
      .letVar "_verity_slice_tmp_11" (.structMember "_tasks" (.param "taskId") "client") ::
      .letVar "_verity_slice_tmp_13" (.localVar "escrow") ::
      .letVar "_verity_slice_tmp_12" (.bitAnd (.localVar "_verity_slice_tmp_11") (.literal addrMask)) ::
      .letVar "_verity_slice_tmp_14" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_12") "__solidity_value") ::
      .letVar "_verity_slice_tmp_15" (.literal 0) ::
      .ite (.lt (.add (.localVar "_verity_slice_tmp_14") (.localVar "_verity_slice_tmp_13")) (.localVar "_verity_slice_tmp_14"))
        [.panic .arithmeticOverflow]
        [.assignVar "_verity_slice_tmp_15" (.add (.localVar "_verity_slice_tmp_14") (.localVar "_verity_slice_tmp_13"))] ::
      .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_12") "__solidity_value" (.localVar "_verity_slice_tmp_15") ::
      cancelTaskEffects.drop 8 := rfl
  rw [heff] at hexec hnr
  -- Step 7: Effects — set state := 6 (opaque `w1`), then _credit(client, escrow) (opaque `w2`)
  rw [step_setTaskState_wb (keyExpr := .param "taskId") (valExpr := .literal 6) (k := tid) (v := 6)
    (by simp only [evalExpr_param, setWB_bindings, htid14]; rfl)
    (by rw [evalExpr_literal, wordNormalize_lt 6 (by decide)])] at hexec hnr
  obtain ⟨w1, hw1_def⟩ : ∃ w1, w1 = w0.modifyPhysicalSlots [taskSlot oracle tid 1]
      (fun current => Uint256.ofNat (packedWordWrite current.val 6 { offset := 160, width := 8 })) := ⟨_, rfl⟩
  rw [← hw1_def] at hexec hnr
  have hw1_client : taskClient oracle w1 tid = client := by
    have hne : taskSlot oracle tid 1 ≠ taskSlot oracle tid 0 := fun h =>
      (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid tid 1 0 (by decide) (by decide) h).2
    rw [hw1_def]
    simp only [taskClient, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne]; rfl
  have hw1_with : withdrawableVal oracle w1 client = withdrawableVal oracle w0 client := by
    have hne : taskSlot oracle tid 1 ≠ withdrawableSlot oracle client :=
      (hcol.withdrawable_ne_task client tid 1 (by decide)).symm
    rw [hw1_def]
    simp only [withdrawableVal, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne]
  have hv15 : evalExpr oracle escrowFields (setWB s w1 b14)
      (.structMember "_tasks" (.param "taskId") "client") = some client := by
    rw [evalExpr_structMember_tasks_client oracle (setWB s w1 b14) (.param "taskId") tid
      (by simp only [evalExpr_param, setWB_bindings, htid14]; rfl), setWB_world, hw1_client]
  rw [step_letVar hv15] at hexec hnr
  let b15 := bindValue b14 "_verity_slice_tmp_11" client
  change finishFrame initWorld (execStmtList oracle escrowFields (setWB s w1 b15) _) = .ok result at hexec
  change NonRevertingOutcome (execStmtList oracle escrowFields (setWB s w1 b15) _) at hnr
  have hesc15 : lookupValue b15 "escrow" = escrow := by
    rw [lookup_bind_other' b14 "_verity_slice_tmp_11" "escrow" client (by simp), hesc14]
  have hv16 : evalExpr oracle escrowFields (setWB s w1 b15) (.localVar "escrow") = some escrow := by
    simp only [evalExpr_localVar, setWB_bindings, hesc15]
  rw [step_letVar hv16] at hexec hnr
  let b16 := bindValue b15 "_verity_slice_tmp_13" escrow
  change finishFrame initWorld (execStmtList oracle escrowFields (setWB s w1 b16) _) = .ok result at hexec
  change NonRevertingOutcome (execStmtList oracle escrowFields (setWB s w1 b16) _) at hnr
  have hb16_same : lookupValue b16 "_verity_slice_tmp_13" = escrow := lookup_bind_same' _ _ _
  have htmp11_16 : lookupValue b16 "_verity_slice_tmp_11" = client := by
    rw [lookup_bind_other' b15 "_verity_slice_tmp_13" "_verity_slice_tmp_11" escrow (by simp),
        lookup_bind_same']
  have hcredit_amt_lt : lookupValue b16 "_verity_slice_tmp_13" < 2 ^ 256 := by
    rw [hb16_same]
    exact Nat.lt_trans (taskEscrow_lt oracle w0 tid) (Nat.pow_lt_pow_right (by decide) (by decide))
  obtain ⟨_, hsum_lt, b17, _, hcredit_eq⟩ := step_credit_block_wb
    (vAddr := "_verity_slice_tmp_11") (vAmt := "_verity_slice_tmp_13")
    (vMask := "_verity_slice_tmp_12") (vCur := "_verity_slice_tmp_14")
    (vNew := "_verity_slice_tmp_15")
    (by simp) (by simp) (by simp) (by simp) (by simp) (by simp)
    hcredit_amt_lt hnr
  have haddr_eq : (Uint256.and (Uint256.ofNat (lookupValue b16 "_verity_slice_tmp_11"))
      (Uint256.ofNat addrMask)).val = client := by
    rw [htmp11_16, hcm]
  rw [haddr_eq, hb16_same, hw1_with] at hsum_lt hcredit_eq
  rw [hcredit_eq] at hexec
  -- Step 8: Trailing emit + .stop is read-only (preserves EVERY storage slot & selfBalance!)
  obtain ⟨w2, hw2_def⟩ : ∃ w2, w2 = w1.writePhysicalSlots [withdrawableSlot oracle client]
      (Uint256.ofNat (withdrawableVal oracle w0 client + escrow)) := ⟨_, rfl⟩
  rw [← hw2_def] at hexec
  obtain ⟨htail_sto, htail_bal⟩ := finishFrame_readOnly_storage_eq cancelTask_tail_readOnly hexec hsuc
  simp only [setWB_world] at htail_sto htail_bal
  have hw2_bal : w2.selfBalance = w0.selfBalance := by rw [hw2_def, hw1_def]; rfl
  -- Extract all postconditions from opaque `w2`, `w1`, and `htail_sto`!
  refine ⟨hclient_ne0, hst0, hnot_open_comp, hsender_eq, hpay0, hfee0, hsum_lt,
    ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, htail_bal.trans hw2_bal⟩
  · -- taskState result.world tid = 6
    have hne : withdrawableSlot oracle client ≠ taskSlot oracle tid 1 :=
      hcol.withdrawable_ne_task client tid 1 (by decide)
    have hlt6 : ∀ x, packedWordWrite x 6 { offset := 160, width := 8 } < 2 ^ 256 :=
      fun _ => (Uint256.or _ _).isLt
    simp only [taskState, htail_sto]
    rw [hw2_def, writePhysicalSlots_single_preserves_other _ _ _ _ hne,
        hw1_def, modifyPhysicalSlots_single_same]
    simp only [Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
    rw [Nat.mod_eq_of_lt (hlt6 _),
      readPacked_packedWordWrite_same _ 6 { offset := 160, width := 8 } (by decide)]
    decide
  · -- withdrawable[client] = old + escrow
    simp only [withdrawableVal, htail_sto]
    rw [hw2_def, writePhysicalSlots_single_same]
    simp only [Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt hsum_lt]; rfl
  · -- other addresses unchanged
    intro a ha hne_a
    have hne_w : withdrawableSlot oracle client ≠ withdrawableSlot oracle a := by
      intro hEq
      have hmod := hcol.withdrawable_inj client a hEq
      rw [Nat.mod_eq_of_lt (taskClient_lt oracle w0 tid), Nat.mod_eq_of_lt ha] at hmod
      exact hne_a hmod.symm
    have hne_t : taskSlot oracle tid 1 ≠ withdrawableSlot oracle a :=
      (hcol.withdrawable_ne_task a tid 1 (by decide)).symm
    simp only [withdrawableVal, htail_sto]
    rw [hw2_def, writePhysicalSlots_single_preserves_other _ _ _ _ hne_w,
        hw1_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_t]
  · -- other tasks' state unchanged
    intro id hid hne_id
    have hne_w : withdrawableSlot oracle client ≠ taskSlot oracle id 1 :=
      hcol.withdrawable_ne_task client id 1 (by decide)
    have hne_t : taskSlot oracle tid 1 ≠ taskSlot oracle id 1 := by
      intro hEq
      have hmod := (hcol.task_inj tid id 1 1 (by decide) (by decide) hEq).1
      rw [Nat.mod_eq_of_lt hid] at hmod
      exact hne_id hmod.symm
    simp only [taskState, htail_sto]
    rw [hw2_def, writePhysicalSlots_single_preserves_other _ _ _ _ hne_w,
        hw1_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_t]
  · -- all tasks' client unchanged
    intro id _
    have hne_w : withdrawableSlot oracle client ≠ taskSlot oracle id 0 :=
      hcol.withdrawable_ne_task client id 0 (by decide)
    have hne_t : taskSlot oracle tid 1 ≠ taskSlot oracle id 0 := fun h =>
      (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid id 1 0 (by decide) (by decide) h).2
    simp only [taskClient, htail_sto]
    rw [hw2_def, writePhysicalSlots_single_preserves_other _ _ _ _ hne_w,
        hw1_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_t]
  · -- all tasks' escrow unchanged
    intro id _
    have hne_w : withdrawableSlot oracle client ≠ taskSlot oracle id 2 :=
      hcol.withdrawable_ne_task client id 2 (by decide)
    have hne_t : taskSlot oracle tid 1 ≠ taskSlot oracle id 2 := fun h =>
      (by decide : (1 : Nat) ≠ 2) (hcol.task_inj tid id 1 2 (by decide) (by decide) h).2
    simp only [taskEscrow, htail_sto]
    rw [hw2_def, writePhysicalSlots_single_preserves_other _ _ _ _ hne_w,
        hw1_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_t]
  · -- all tasks' bond unchanged
    intro id _
    have hne_w : withdrawableSlot oracle client ≠ taskSlot oracle id 11 :=
      hcol.withdrawable_ne_task client id 11 (by decide)
    have hne_t : taskSlot oracle tid 1 ≠ taskSlot oracle id 11 := fun h =>
      (by decide : (1 : Nat) ≠ 11) (hcol.task_inj tid id 1 11 (by decide) (by decide) h).2
    simp only [taskBond, htail_sto]
    rw [hw2_def, writePhysicalSlots_single_preserves_other _ _ _ _ hne_w,
        hw1_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_t]
  · -- nextTaskId unchanged
    have hne_w : withdrawableSlot oracle client ≠ 5 :=
      (hcol.scalar_ne_withdrawable 5 client (by simp [isScalarSlot])).symm
    have hne_t : taskSlot oracle tid 1 ≠ 5 :=
      (hcol.scalar_ne_task 5 tid 1 (by simp [isScalarSlot]) (by decide)).symm
    simp only [nextTaskIdVal, htail_sto]
    rw [hw2_def, writePhysicalSlots_single_preserves_other _ _ _ _ hne_w,
        hw1_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_t]

/-- Full single-pass linear symbolic characterization of `cancelTask(taskId)` on success:
    Every guard (existence, `Open` state, PR #115 ban on open-competition deterministic tasks,
    `msg.sender == client`, zero `paymentWei`/`feeWei`, no overflow) MUST hold, and on exit
    (under `NoSlotCollision`):
    - `taskState` becomes `6` (`TaskState.Resolved`),
    - `withdrawable[client]` increases by exact `taskEscrow`,
    - every other address's `withdrawable`, every other task's fields, `nextTaskId`,
      and `selfBalance` are untouched. -/
theorem cancelTask_success_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 23).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue bindings "taskId"
    let client := taskClient oracle before tid
    let escrow := taskEscrow oracle before tid
    client ≠ 0 ∧
    taskState oracle before tid = 0 ∧
    ¬(taskVerificationKind oracle before tid = 1 ∧ taskRequiresApproval oracle before tid = 0) ∧
    before.sender.val = client ∧
    taskPayment oracle before tid = 0 ∧
    taskFee oracle before tid = 0 ∧
    withdrawableVal oracle before client + escrow < 2 ^ 256 ∧
    taskState oracle result.world tid = 6 ∧
    withdrawableVal oracle result.world client = withdrawableVal oracle before client + escrow ∧
    (∀ a, a < 2 ^ 160 → a ≠ client →
      withdrawableVal oracle result.world a = withdrawableVal oracle before a) ∧
    (∀ id, id < 2 ^ 64 → id ≠ tid % 2 ^ 64 →
      taskState oracle result.world id = taskState oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskClient oracle result.world id = taskClient oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskEscrow oracle result.world id = taskEscrow oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskBond oracle result.world id = taskBond oracle before id) ∧
    nextTaskIdVal result.world = nextTaskIdVal before ∧
    result.world.selfBalance = before.selfBalance :=
  cancelTask_core_spec oracle hcol (beginTransaction before)
    (initDenoteState (beginTransaction before) bindings byteCalls immutables) result hexec hsuc

/-- PR #115 (`GHSA-jhx9-j2m3-757w`) Security Invariant:
    `cancelTask(taskId)` ALWAYS reverts on open-competition deterministic tasks
    (`verificationKind == 1 ∧ requiresApproval == 0`). -/
theorem cancelTask_reverts_open_competition_deterministic (oracle : DenoteOracle)
    (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hkind : taskVerificationKind oracle before (lookupValue bindings "taskId") = 1)
    (hnoApproval : taskRequiresApproval oracle before (lookupValue bindings "taskId") = 0)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 23).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hfail : result.success = false := by
    cases hs : result.success with
    | false => rfl
    | true =>
      have hspec := cancelTask_success_spec oracle hcol before bindings result hexec hs
      exact False.elim (hspec.2.2.1 ⟨hkind, hnoApproval⟩)
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-- `cancelTask(taskId)` ALWAYS reverts when `msg.sender ≠ task.client` OR `task.state ≠ Open (0)`
    OR the task does not exist (`task.client == 0`). -/
theorem cancelTask_reverts_if_unauthorized_or_not_open (oracle : DenoteOracle)
    (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hguard : taskClient oracle before (lookupValue bindings "taskId") = 0 ∨
              before.sender.val ≠ taskClient oracle before (lookupValue bindings "taskId") ∨
              taskState oracle before (lookupValue bindings "taskId") ≠ 0)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 23).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hfail : result.success = false := by
    cases hs : result.success with
    | false => rfl
    | true =>
      have hspec := cancelTask_success_spec oracle hcol before bindings result hexec hs
      rcases hguard with h0 | hne_c | hne_s
      · exact False.elim (hspec.1 h0)
      · exact False.elim (hne_c hspec.2.2.2.1)
      · exact False.elim (hne_s hspec.2.1)
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-- Non-double-cancel: after any successful `cancelTask(taskId)`, a second call to
    `cancelTask(taskId)` on the resulting world ALWAYS reverts! -/
theorem cancelTask_no_double_cancel (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings bindings2 : Env) (res1 res2 : FrameResult)
    {byteCalls1 byteCalls2 : ByteCallEnvironment} {immutables : String → Uint256}
    (hsame : lookupValue bindings2 "taskId" = lookupValue bindings "taskId")
    (hexec1 : executeBody oracle escrowFields before bindings (escrowFn 23).body
      shillbotEscrowModel.errors (byteCalls := byteCalls1) (immutables := immutables) = .ok res1)
    (hsuc1 : res1.success = true)
    (hexec2 : executeBody oracle escrowFields res1.world bindings2 (escrowFn 23).body
      shillbotEscrowModel.errors (byteCalls := byteCalls2) (immutables := immutables) = .ok res2) :
    res2.success = false ∧ res2.world = beginTransaction res1.world := by
  have hspec := cancelTask_success_spec oracle hcol before bindings res1 hexec1 hsuc1
  have hst6 : taskState oracle res1.world (lookupValue bindings2 "taskId") = 6 := by
    rw [hsame]; exact hspec.2.2.2.2.2.2.2.1
  exact cancelTask_reverts_if_unauthorized_or_not_open oracle hcol res1.world bindings2 res2
    (Or.inr (Or.inr (by rw [hst6]; decide))) hexec2

/-! =========================================================================
    SECTION 5: `withdraw` & `withdrawFor` CEI, ReentrancyGuard & Conservation
    ========================================================================= -/

private theorem withdraw_body_eq :
    (escrowFn 46).body =
      [ .mstore (.literal 64) (.literal 128),
        .letVar "raw_slot" (.literal rawReentrancyLockSlot),
        .letVar "_verity_slice_tmp_0" (.storageArrayElement "_verity_raw_storage" (.localVar "raw_slot")),
        .letVar "_verity_slice_tmp_1" (.localVar "_verity_slice_tmp_0"),
        .letVar "_verity_slice_tmp_2" (.eq (.localVar "_verity_slice_tmp_1") (.literal 2)),
        .ite (.localVar "_verity_slice_tmp_2") [.requireError (.literal 0) "ReentrancyGuardReentrantCall" []] [],
        .letVar "_verity_slice_tmp_3" (.literal 2),
        .letVar "raw_slot_1" (.literal rawReentrancyLockSlot),
        .setStorageArrayElement "_verity_raw_storage" (.localVar "raw_slot_1") (.localVar "_verity_slice_tmp_3"),
        .letVar "amount" (.structMember "withdrawable" .caller "__solidity_value"),
        .letVar "_verity_slice_tmp_5" (.eq (.localVar "amount") (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_5") [.requireError (.literal 0) "NothingToWithdraw" []] [],
        .letVar "_verity_slice_tmp_6" (.literal 0),
        .setStructMember "withdrawable" .caller "__solidity_value" (.localVar "_verity_slice_tmp_6"),
        .letVar "_verity_slice_tmp_7" (.bitAnd .caller (.literal addrMask)),
        .emit "Withdrawn" [.localVar "_verity_slice_tmp_7", .localVar "amount"],
        .letVar "_verity_slice_tmp_8" (.mload (.literal 64)),
        .letVar "_verity_slice_tmp_9" (.add (.localVar "_verity_slice_tmp_8") (.literal 0)),
        .ite (.le (.localVar "_verity_slice_tmp_9") (.literal u64Mask)) [] [.panicCode (.literal 65)],
        .ite (.ge (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_8")) [] [.panicCode (.literal 65)],
        .mstore (.literal 64) (.localVar "_verity_slice_tmp_9"),
        .letVar "emptyData" (.localVar "_verity_slice_tmp_8"),
        .letVar "_verity_slice_tmp_10" (.literal 0),
        .letVar "ok" (.literal 0),
        .ecm (Compiler.ECM.YulMemoryValueCall.module "_verity_slice_tmp_11") [.caller, .localVar "amount", .localVar "emptyData", .localVar "_verity_slice_tmp_10", .literal 0, .literal 0],
        .assignVar "ok" (.bitAnd (.localVar "_verity_slice_tmp_11") (.literal 1)),
        .require (.localVar "ok") "withdraw failed",
        .letVar "_verity_slice_tmp_4" (.literal 1),
        .letVar "raw_slot_2" (.literal rawReentrancyLockSlot),
        .setStorageArrayElement "_verity_raw_storage" (.localVar "raw_slot_2") (.localVar "_verity_slice_tmp_4"),
        .stop ] := rfl

private theorem withdrawFor_body_eq :
    (escrowFn 47).body =
      [ .mstore (.literal 64) (.literal 128),
        .ite (.lt (.calldataload (.literal 4)) (.literal 1461501637330902918203684832716283019655932542976)) [] [.revertEmpty],
        .letVar "raw_slot" (.literal rawReentrancyLockSlot),
        .letVar "_verity_slice_tmp_0" (.storageArrayElement "_verity_raw_storage" (.localVar "raw_slot")),
        .letVar "_verity_slice_tmp_1" (.localVar "_verity_slice_tmp_0"),
        .letVar "_verity_slice_tmp_2" (.eq (.localVar "_verity_slice_tmp_1") (.literal 2)),
        .ite (.localVar "_verity_slice_tmp_2") [.requireError (.literal 0) "ReentrancyGuardReentrantCall" []] [],
        .letVar "_verity_slice_tmp_3" (.literal 2),
        .letVar "raw_slot_1" (.literal rawReentrancyLockSlot),
        .setStorageArrayElement "_verity_raw_storage" (.localVar "raw_slot_1") (.localVar "_verity_slice_tmp_3"),
        .letVar "amount" (.structMember "withdrawable" (.param "to") "__solidity_value"),
        .letVar "_verity_slice_tmp_5" (.eq (.localVar "amount") (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_5") [.requireError (.literal 0) "NothingToWithdraw" []] [],
        .letVar "_verity_slice_tmp_6" (.literal 0),
        .setStructMember "withdrawable" (.param "to") "__solidity_value" (.localVar "_verity_slice_tmp_6"),
        .letVar "_verity_slice_tmp_7" (.bitAnd (.param "to") (.literal addrMask)),
        .emit "Withdrawn" [.localVar "_verity_slice_tmp_7", .localVar "amount"],
        .letVar "_verity_slice_tmp_8" (.mload (.literal 64)),
        .letVar "_verity_slice_tmp_9" (.add (.localVar "_verity_slice_tmp_8") (.literal 0)),
        .ite (.le (.localVar "_verity_slice_tmp_9") (.literal u64Mask)) [] [.panicCode (.literal 65)],
        .ite (.ge (.localVar "_verity_slice_tmp_9") (.localVar "_verity_slice_tmp_8")) [] [.panicCode (.literal 65)],
        .mstore (.literal 64) (.localVar "_verity_slice_tmp_9"),
        .letVar "emptyData" (.localVar "_verity_slice_tmp_8"),
        .letVar "_verity_slice_tmp_10" (.literal 0),
        .letVar "ok" (.literal 0),
        .ecm (Compiler.ECM.YulMemoryValueCall.module "_verity_slice_tmp_11") [.param "to", .localVar "amount", .localVar "emptyData", .localVar "_verity_slice_tmp_10", .literal 0, .literal 0],
        .assignVar "ok" (.bitAnd (.localVar "_verity_slice_tmp_11") (.literal 1)),
        .require (.localVar "ok") "withdraw failed",
        .letVar "_verity_slice_tmp_4" (.literal 1),
        .letVar "raw_slot_2" (.literal rawReentrancyLockSlot),
        .setStorageArrayElement "_verity_raw_storage" (.localVar "raw_slot_2") (.localVar "_verity_slice_tmp_4"),
        .stop ] := rfl

/-- Unified CEI + ReentrancyGuard + Exact Transfer Amount kernel shared by `withdraw()`
    (with `recipientExpr = .caller`) and `withdrawFor(to)` (with `recipientExpr = .param "to"`). -/
private theorem withdrawCore_cei_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (initWorld : Verity.ContractState) (s : DenoteState)
    (recipientExpr : Expr) (recipient : Nat)
    (hrec_lt : recipient < 2 ^ 160)
    (hrec_eval : ∀ w b,
      (∀ k, k = "to" → lookupValue b k = lookupValue s.bindings k) →
      w.sender = s.world.sender →
      evalExpr oracle escrowFields { s with world := w, bindings := b } recipientExpr = some recipient)
    (hmem64_init : (s.world.memory 64).val = 128)
    (result : FrameResult)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s
      [ .letVar "raw_slot" (.literal rawReentrancyLockSlot),
        .letVar "_verity_slice_tmp_0" (.storageArrayElement "_verity_raw_storage" (.localVar "raw_slot")),
        .letVar "_verity_slice_tmp_1" (.localVar "_verity_slice_tmp_0"),
        .letVar "_verity_slice_tmp_2" (.eq (.localVar "_verity_slice_tmp_1") (.literal 2)),
        .ite (.localVar "_verity_slice_tmp_2") [.requireError (.literal 0) "ReentrancyGuardReentrantCall" []] [],
        .letVar "_verity_slice_tmp_3" (.literal 2),
        .letVar "raw_slot_1" (.literal rawReentrancyLockSlot),
        .setStorageArrayElement "_verity_raw_storage" (.localVar "raw_slot_1") (.localVar "_verity_slice_tmp_3"),
        .letVar "amount" (.structMember "withdrawable" recipientExpr "__solidity_value"),
        .letVar "_verity_slice_tmp_5" (.eq (.localVar "amount") (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_5") [.requireError (.literal 0) "NothingToWithdraw" []] [],
        .letVar "_verity_slice_tmp_6" (.literal 0),
        .setStructMember "withdrawable" recipientExpr "__solidity_value" (.localVar "_verity_slice_tmp_6"),
        .letVar "_verity_slice_tmp_7" (.bitAnd recipientExpr (.literal addrMask)),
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
          [recipientExpr, .localVar "amount", .localVar "emptyData", .localVar "_verity_slice_tmp_10", .literal 0, .literal 0],
        .assignVar "ok" (.bitAnd (.localVar "_verity_slice_tmp_11") (.literal 1)),
        .require (.localVar "ok") "withdraw failed",
        .letVar "_verity_slice_tmp_4" (.literal 1),
        .letVar "raw_slot_2" (.literal rawReentrancyLockSlot),
        .setStorageArrayElement "_verity_raw_storage" (.localVar "raw_slot_2") (.localVar "_verity_slice_tmp_4"),
        .stop ]) = .ok result)
    (hsuc : result.success = true) :
    let amount := withdrawableVal oracle s.world recipient
    reentrancyLockVal s.world ≠ 2 ∧
    amount ≠ 0 ∧
    amount ≤ s.world.selfBalance.val ∧
    ∃ adversary gas observed preCallWorld paidWorld,
      s.byteCallAdversary = some adversary ∧
      s.byteCallGas = some gas ∧
      withdrawableVal oracle preCallWorld recipient = 0 ∧
      (∀ a, a < 2 ^ 160 → a ≠ recipient →
        withdrawableVal oracle preCallWorld a = withdrawableVal oracle s.world a) ∧
      reentrancyLockVal preCallWorld = 2 ∧
      preCallWorld.selfBalance = s.world.selfBalance ∧
      (∀ id off, off < 12 → preCallWorld.storage (taskSlot oracle id off) =
        s.world.storage (taskSlot oracle id off)) ∧
      preCallWorld.storage 5 = s.world.storage 5 ∧
      paidWorld = (if recipient % 2 ^ 160 == preCallWorld.thisAddress.val then preCallWorld
        else { preCallWorld with selfBalance := preCallWorld.selfBalance - Uint256.ofNat amount }) ∧
      ByteExternalCall.executeChecked adversary
        { kind := .call, caller := preCallWorld.thisAddress.val,
          target := recipient % 2 ^ 160, value := amount, gas := gas, calldata := [] }
        paidWorld = .ok observed ∧
      observed.success = true ∧
      (∀ slot, result.world.storage slot =
        (observed.world.writePhysicalSlots [rawReentrancyLockSlot] (Uint256.ofNat 1)).storage slot) ∧
      result.world.selfBalance = observed.world.selfBalance := by
  intro amount
  rw [← setWB_self s] at hexec
  let w0 := s.world
  let b0 := s.bindings
  change finishFrame initWorld (execStmtList oracle escrowFields (setWB s w0 b0) _) = .ok result at hexec
  have hnr := nonReverting_of_finishFrame_success hexec hsuc
  have hlock_lt : rawReentrancyLockSlot < 2 ^ 256 := by decide
  have hne_slot : rawReentrancyLockSlot ≠ withdrawableSlot oracle recipient :=
    hcol.scalar_ne_withdrawable rawReentrancyLockSlot recipient (by simp [isScalarSlot])
  -- Step 1: check reentrancy lock ≠ 2
  obtain ⟨b1, hb1_same, hb1_other, hstep⟩ := step_letVar_wb hnr (evalExpr_literal_lt _ _ _ hlock_lt)
  rw [hstep] at hexec hnr
  have hto1 : lookupValue b1 "to" = lookupValue b0 "to" := hb1_other _ (by decide)
  obtain ⟨b2, hb2_same, hb2_other, hstep⟩ := step_letVar_wb hnr
    (evalExpr_rawLockSlot oracle (setWB s w0 b1) (.localVar "raw_slot")
      (by simp only [evalExpr_localVar, setWB_bindings, hb1_same]))
  rw [hstep] at hexec hnr
  have hto2 : lookupValue b2 "to" = lookupValue b0 "to" := by rw [hb2_other _ (by decide), hto1]
  obtain ⟨b3, hb3_same, hb3_other, hstep⟩ := step_letVar_wb hnr (v := reentrancyLockVal w0)
    (by simp only [evalExpr_localVar, setWB_bindings, hb2_same, setWB_world])
  rw [hstep] at hexec hnr
  have hto3 : lookupValue b3 "to" = lookupValue b0 "to" := by rw [hb3_other _ (by decide), hto2]
  obtain ⟨b4, hb4_same, hb4_other, hstep⟩ := step_letVar_wb hnr
    (v := boolWord (decide (reentrancyLockVal w0 = 2)))
    (by rw [evalExpr_eq (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
        wordNormalize_lt 2 (by decide), setWB_bindings, hb3_same])
  rw [hstep] at hexec hnr
  have hto4 : lookupValue b4 "to" = lookupValue b0 "to" := by rw [hb4_other _ (by decide), hto3]
  obtain ⟨hlock_b, hstep⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields (setWB s w0 b4) (.localVar "_verity_slice_tmp_2") =
      some (boolWord (decide (reentrancyLockVal w0 = 2))) by
      simp only [evalExpr_localVar, setWB_bindings, hb4_same]) hnr
  have hnotlock : reentrancyLockVal w0 ≠ 2 := by intro h; simp [h, boolWord] at hlock_b
  rw [hstep] at hexec hnr
  -- Step 2: set lock := 2
  obtain ⟨b5, hb5_same, hb5_other, hstep⟩ := step_letVar_wb hnr (v := 2)
    (by rw [evalExpr_literal, wordNormalize_lt 2 (by decide)])
  rw [hstep] at hexec hnr
  have hto5 : lookupValue b5 "to" = lookupValue b0 "to" := by rw [hb5_other _ (by decide), hto4]
  obtain ⟨b6, hb6_same, hb6_other, hstep⟩ := step_letVar_wb hnr (evalExpr_literal_lt _ _ _ hlock_lt)
  rw [hstep] at hexec hnr
  have hto6 : lookupValue b6 "to" = lookupValue b0 "to" := by rw [hb6_other _ (by decide), hto5]
  have htmp3_6 : lookupValue b6 "_verity_slice_tmp_3" = 2 := by rw [hb6_other _ (by decide), hb5_same]
  let wLocked := w0.writePhysicalSlots [rawReentrancyLockSlot] (Uint256.ofNat 2)
  have hsetLock : ∀ rest,
      execStmtList oracle escrowFields (setWB s w0 b6)
        (.setStorageArrayElement "_verity_raw_storage" (.localVar "raw_slot_1") (.localVar "_verity_slice_tmp_3") :: rest) =
      execStmtList oracle escrowFields (setWB s wLocked b6) rest := by
    intro rest
    simp only [execStmtList, execStmt, evalExpr, setWB_bindings, hb6_same, htmp3_6,
      findFieldWithResolvedSlot_rawStorage, writeMappingTargets, fieldIsTransient,
      List.map_cons, List.map_nil, wordNormalize_lt _ hlock_lt, Bool.false_eq_true, ↓reduceIte]
    rfl
  rw [hsetLock] at hexec hnr
  -- Step 3: read amount := withdrawable[recipient], check amount ≠ 0
  have hw_locked_with : withdrawableVal oracle wLocked recipient = amount := by
    simp only [withdrawableVal, wLocked, writePhysicalSlots_single_preserves_other _ _ _ _ hne_slot]; rfl
  have hrec_locked : evalExpr oracle escrowFields (setWB s wLocked b6) recipientExpr =
      some recipient := hrec_eval wLocked b6 (fun k hk => by subst hk; exact hto6) rfl
  obtain ⟨b7, hb7_same, hb7_other, hstep⟩ := step_letVar_wb hnr (v := amount)
    (by have h := evalExpr_structMember_withdrawable oracle (setWB s wLocked b6) recipientExpr recipient hrec_locked
        simpa only [setWB_world, hw_locked_with] using h)
  rw [hstep] at hexec hnr
  have hto7 : lookupValue b7 "to" = lookupValue b0 "to" := by rw [hb7_other _ (by decide), hto6]
  obtain ⟨b8, hb8_same, hb8_other, hstep⟩ := step_letVar_wb hnr (v := boolWord (decide (amount = 0)))
    (by rw [evalExpr_eq (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
        wordNormalize_lt 0 (by decide), setWB_bindings, hb7_same])
  rw [hstep] at hexec hnr
  have hto8 : lookupValue b8 "to" = lookupValue b0 "to" := by rw [hb8_other _ (by decide), hto7]
  have hamt8 : lookupValue b8 "amount" = amount := by rw [hb8_other _ (by decide), hb7_same]
  obtain ⟨hamt_b, hstep⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields (setWB s wLocked b8) (.localVar "_verity_slice_tmp_5") =
      some (boolWord (decide (amount = 0))) by simp only [evalExpr_localVar, setWB_bindings, hb8_same]) hnr
  have hnonzero : amount ≠ 0 := by intro h; simp [h, boolWord] at hamt_b
  rw [hstep] at hexec hnr
  -- Step 4 (CEI): zero withdrawable[recipient] BEFORE external call
  obtain ⟨b9, hb9_same, hb9_other, hstep⟩ := step_letVar_wb hnr (v := 0)
    (by rw [evalExpr_literal, wordNormalize_lt 0 (by decide)])
  rw [hstep] at hexec hnr
  have hto9 : lookupValue b9 "to" = lookupValue b0 "to" := by rw [hb9_other _ (by decide), hto8]
  have hamt9 : lookupValue b9 "amount" = amount := by rw [hb9_other _ (by decide), hamt8]
  have hrec_locked2 : evalExpr oracle escrowFields (setWB s wLocked b9) recipientExpr = some recipient :=
    hrec_eval wLocked b9 (fun k hk => by subst hk; exact hto9) rfl
  rw [step_setWithdrawable_wb (valExpr := .localVar "_verity_slice_tmp_6") (v := 0)
    hrec_locked2 (by simp only [evalExpr_localVar, setWB_bindings, hb9_same])] at hexec hnr
  let wZeroed := wLocked.writePhysicalSlots [withdrawableSlot oracle recipient] (Uint256.ofNat 0)
  change finishFrame initWorld (execStmtList oracle escrowFields (setWB s wZeroed b9) _) = .ok result at hexec
  change NonRevertingOutcome (execStmtList oracle escrowFields (setWB s wZeroed b9) _) at hnr
  have hrec_zeroed : evalExpr oracle escrowFields (setWB s wZeroed b9) recipientExpr = some recipient :=
    hrec_eval wZeroed b9 (fun k hk => by subst hk; exact hto9) rfl
  have hrecm : (Uint256.and (Uint256.ofNat recipient) (Uint256.ofNat addrMask)).val = recipient :=
    bitAnd_addrMask_eq hrec_lt
  obtain ⟨b10, hb10_same, hb10_other, hstep⟩ := step_letVar_wb hnr (v := recipient)
    (by rw [evalExpr_bitAnd hrec_zeroed (evalExpr_literal _ _ _ _),
        wordNormalize_lt addrMask (by decide), hrecm])
  rw [hstep] at hexec hnr
  have hto10 : lookupValue b10 "to" = lookupValue b0 "to" := by rw [hb10_other _ (by decide), hto9]
  have hamt10 : lookupValue b10 "amount" = amount := by rw [hb10_other _ (by decide), hamt9]
  let wEmit : Verity.ContractState := { wZeroed with
    events := wZeroed.events ++
      [{ name := "Withdrawn", args := valuesAsEventArgs [recipient, amount], indexedArgs := [] }] }
  -- Step 5: emit Withdrawn + emptyData memory allocation
  have hemit_step : ∀ rest,
      execStmtList oracle escrowFields (setWB s wZeroed b10)
        (.emit "Withdrawn" [.localVar "_verity_slice_tmp_7", .localVar "amount"] :: rest) =
      execStmtList oracle escrowFields (setWB s wEmit b10) rest := by
    intro rest
    simp only [execStmtList, execStmt, evalExprList, evalExpr_localVar, Bind.bind, Option.bind,
      Pure.pure, setWB_bindings, hb10_same, hamt10]; rfl
  rw [hemit_step] at hexec hnr
  have hmem64_emit : (wEmit.memory 64).val = 128 := hmem64_init
  obtain ⟨b11, hb11_same, hb11_other, hstep⟩ := step_letVar_wb hnr (v := 128)
    (by rw [evalExpr_mload (evalExpr_literal _ _ _ _), wordNormalize_lt 64 (by decide)]; exact congrArg some hmem64_emit)
  rw [hstep] at hexec hnr
  have hto11 : lookupValue b11 "to" = lookupValue b0 "to" := by rw [hb11_other _ (by decide), hto10]
  have hamt11 : lookupValue b11 "amount" = amount := by rw [hb11_other _ (by decide), hamt10]
  obtain ⟨b12, hb12_same, hb12_other, hstep⟩ := step_letVar_wb hnr (v := 128)
    (by rw [evalExpr_add (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
        wordNormalize_lt 0 (by decide), setWB_bindings, hb11_same]
        simp only [Uint256.ofNat_zero, Uint256.add_zero, Uint256.val_ofNat, Uint256.modulus,
          UINT256_MODULUS, Nat.mod_eq_of_lt (show 128 < 2 ^ 256 by decide)])
  rw [hstep] at hexec hnr
  have hto12 : lookupValue b12 "to" = lookupValue b0 "to" := by rw [hb12_other _ (by decide), hto11]
  have hamt12 : lookupValue b12 "amount" = amount := by rw [hb12_other _ (by decide), hamt11]
  have htmp8_12 : lookupValue b12 "_verity_slice_tmp_8" = 128 := by rw [hb12_other _ (by decide), hb11_same]
  obtain ⟨_, hstep⟩ := step_ite_panicCode (v := 1)
    (by rw [evalExpr_le (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
        wordNormalize_lt u64Mask (by decide), setWB_bindings, hb12_same]
        simp only [decide_eq_true (show 128 ≤ u64Mask by decide), boolWord]; rfl) hnr
  rw [hstep] at hexec hnr
  obtain ⟨_, hstep⟩ := step_ite_panicCode (v := 1)
    (by rw [evalExpr_ge (evalExpr_localVar _ _ _ _) (evalExpr_localVar _ _ _ _),
        setWB_bindings, hb12_same, htmp8_12]
        simp only [decide_eq_true (show 128 ≤ 128 by decide), boolWord]; rfl) hnr
  rw [hstep] at hexec hnr
  let wPre := wEmit.writePhysicalMemoryValue 64 (Uint256.ofNat 128)
  have hmstore_step : ∀ rest,
      execStmtList oracle escrowFields (setWB s wEmit b12)
        (.mstore (.literal 64) (.localVar "_verity_slice_tmp_9") :: rest) =
      execStmtList oracle escrowFields (setWB s wPre b12) rest := by
    intro rest
    simp only [execStmtList, execStmt, evalExpr, wordNormalize_lt 64 (by decide),
      setWB_bindings, hb12_same]; rfl
  rw [hmstore_step] at hexec hnr
  obtain ⟨b13, hb13_same, hb13_other, hstep⟩ := step_letVar_wb hnr (v := 128)
    (by simp only [evalExpr_localVar, setWB_bindings, htmp8_12])
  rw [hstep] at hexec hnr
  have hto13 : lookupValue b13 "to" = lookupValue b0 "to" := by rw [hb13_other _ (by decide), hto12]
  have hamt13 : lookupValue b13 "amount" = amount := by rw [hb13_other _ (by decide), hamt12]
  obtain ⟨b14, hb14_same, hb14_other, hstep⟩ := step_letVar_wb hnr (v := 0)
    (by rw [evalExpr_literal, wordNormalize_lt 0 (by decide)])
  rw [hstep] at hexec hnr
  have hto14 : lookupValue b14 "to" = lookupValue b0 "to" := by rw [hb14_other _ (by decide), hto13]
  have hamt14 : lookupValue b14 "amount" = amount := by rw [hb14_other _ (by decide), hamt13]
  have hemp14 : lookupValue b14 "emptyData" = 128 := by rw [hb14_other _ (by decide), hb13_same]
  obtain ⟨b15, _, hb15_other, hstep⟩ := step_letVar_wb hnr (v := 0)
    (by rw [evalExpr_literal, wordNormalize_lt 0 (by decide)])
  rw [hstep] at hexec hnr
  have hto15 : lookupValue b15 "to" = lookupValue b0 "to" := by rw [hb15_other _ (by decide), hto14]
  have hamt15 : lookupValue b15 "amount" = amount := by rw [hb15_other _ (by decide), hamt14]
  have hemp15 : lookupValue b15 "emptyData" = 128 := by rw [hb15_other _ (by decide), hemp14]
  have htmp10_15 : lookupValue b15 "_verity_slice_tmp_10" = 0 := by rw [hb15_other _ (by decide), hb14_same]
  -- Pre-call world invariants (CEI + lock = 2 + framing!)
  have hpre_zero : withdrawableVal oracle wPre recipient = 0 := by
    simp only [withdrawableVal, wPre, storage_writePhysicalMemoryValue,
      wEmit, Verity.ContractState.storage_set_events, wZeroed, writePhysicalSlots_single_same,
      Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.zero_mod]
  have hpre_other : ∀ a, a < 2 ^ 160 → a ≠ recipient →
      withdrawableVal oracle wPre a = withdrawableVal oracle w0 a := by
    intro a ha hne_a
    have hne_w : withdrawableSlot oracle recipient ≠ withdrawableSlot oracle a := by
      intro hEq
      have hmod := hcol.withdrawable_inj recipient a hEq
      rw [Nat.mod_eq_of_lt hrec_lt, Nat.mod_eq_of_lt ha] at hmod
      exact hne_a hmod.symm
    have hne_l : rawReentrancyLockSlot ≠ withdrawableSlot oracle a :=
      hcol.scalar_ne_withdrawable rawReentrancyLockSlot a (by simp [isScalarSlot])
    simp only [withdrawableVal, wPre, storage_writePhysicalMemoryValue,
      wEmit, Verity.ContractState.storage_set_events, wZeroed,
      writePhysicalSlots_single_preserves_other _ _ _ _ hne_w,
      wLocked, writePhysicalSlots_single_preserves_other _ _ _ _ hne_l]
  have hpre_lock : reentrancyLockVal wPre = 2 := by
    simp only [reentrancyLockVal, wPre, storage_writePhysicalMemoryValue,
      wEmit, Verity.ContractState.storage_set_events, wZeroed,
      writePhysicalSlots_single_preserves_other _ _ _ _ hne_slot.symm,
      wLocked, writePhysicalSlots_single_same, Uint256.val_ofNat, Uint256.modulus,
      UINT256_MODULUS, Nat.mod_eq_of_lt (show 2 < 2 ^ 256 by decide)]
  have hpre_tasks : ∀ id off, off < 12 →
      wPre.storage (taskSlot oracle id off) = w0.storage (taskSlot oracle id off) := by
    intro id off hoff
    have hne1 : withdrawableSlot oracle recipient ≠ taskSlot oracle id off :=
      hcol.withdrawable_ne_task recipient id off hoff
    have hne2 : rawReentrancyLockSlot ≠ taskSlot oracle id off :=
      hcol.scalar_ne_task rawReentrancyLockSlot id off (by simp [isScalarSlot]) hoff
    simp only [wPre, storage_writePhysicalMemoryValue,
      wEmit, Verity.ContractState.storage_set_events, wZeroed,
      writePhysicalSlots_single_preserves_other _ _ _ _ hne1,
      wLocked, writePhysicalSlots_single_preserves_other _ _ _ _ hne2]
  have hpre_slot5 : wPre.storage 5 = w0.storage 5 := by
    have hne1 : withdrawableSlot oracle recipient ≠ 5 :=
      (hcol.scalar_ne_withdrawable 5 recipient (by simp [isScalarSlot])).symm
    have hne2 : rawReentrancyLockSlot ≠ 5 := by decide
    simp only [wPre, storage_writePhysicalMemoryValue,
      wEmit, Verity.ContractState.storage_set_events, wZeroed,
      writePhysicalSlots_single_preserves_other _ _ _ _ hne1,
      wLocked, writePhysicalSlots_single_preserves_other _ _ _ _ hne2]
  -- Step 6: External `YulMemoryValueCall`
  have hrec_pre : evalExpr oracle escrowFields (setWB s wPre b15) recipientExpr =
      some recipient := hrec_eval wPre b15 (fun k hk => by subst hk; exact hto15) rfl
  have hecm_args : evalExprList oracle escrowFields (setWB s wPre b15)
      [recipientExpr, .localVar "amount", .localVar "emptyData", .localVar "_verity_slice_tmp_10",
       .literal 0, .literal 0] = some [recipient, amount, 128, 0, 0, 0] := by
    simp only [evalExprList, hrec_pre, evalExpr, Bind.bind, Option.bind, Pure.pure,
      setWB_bindings, hamt15, hemp15, htmp10_15, wordNormalize_lt 0 (by decide)]
  have hmod_tr : (Compiler.ECM.YulMemoryValueCall.module "_verity_slice_tmp_11").byteTransport =
      some (.yulMemoryValueCall "_verity_slice_tmp_11") := rfl
  have hmod_beq : (Compiler.ECM.YulMemoryValueCall.module "_verity_slice_tmp_11" ==
      Compiler.ECM.YulMemoryValueCall.module "_verity_slice_tmp_11") = true := rfl
  have hrange0 : ((decide (0 < 0) && decide (yulMemoryCallRangeLimit < 0 + 128)) ||
      (decide (0 < 0) && decide (yulMemoryCallRangeLimit < 0 + 0))) = false := by decide
  cases hadv : s.byteCallAdversary with
  | none =>
    simp only [execStmtList, execStmt, hmod_tr,
      executeByteYulMemoryValueCall, hmod_beq, setWB_byteCallAdversary, hadv, ↓reduceIte,
      Bind.bind, Except.bind, Pure.pure, Except.pure, throw, throwThe, MonadExceptOf.throw,
      finishFrame] at hexec
    cases hexec
  | some adversary =>
    cases hgas : s.byteCallGas with
    | none =>
      simp only [execStmtList, execStmt, hmod_tr,
        executeByteYulMemoryValueCall, hmod_beq, setWB_byteCallAdversary, setWB_byteCallGas,
        hadv, hgas, ↓reduceIte,
        Bind.bind, Except.bind, Pure.pure, Except.pure, throw, throwThe, MonadExceptOf.throw,
        finishFrame] at hexec
      cases hexec
    | some gas =>
      simp only [execStmtList, execStmt, hmod_tr,
        executeByteYulMemoryValueCall, hmod_beq, setWB_byteCallAdversary, setWB_byteCallGas,
        hadv, hgas, hecm_args, hrange0, ↓reduceIte,
        Bind.bind, Except.bind, Pure.pure, Except.pure] at hexec
      by_cases hbal : wPre.selfBalance.val < amount
      · have h0_and_1 : (Uint256.and (Uint256.ofNat 0) (Uint256.ofNat 1)).val = 0 := by decide
        simp only [setWB_world, hbal, ↓reduceIte, evalExpr, Bind.bind,
          Option.bind, Pure.pure, lookup_bind_same', wordNormalize_lt 1 (by decide), h0_and_1,
          bne_self_eq_false, Bool.false_eq_true, finishFrame, Except.ok.injEq] at hexec
        cases hexec; cases hsuc
      · have hle_bal : amount ≤ w0.selfBalance.val := by
          have : wPre.selfBalance.val = w0.selfBalance.val := rfl
          omega
        simp only [setWB_world, hbal, ↓reduceIte, List.range_zero, List.map_nil] at hexec
        let paid : Verity.ContractState := if recipient % 2 ^ 160 == wPre.thisAddress.val then wPre
          else { wPre with selfBalance := wPre.selfBalance - Uint256.ofNat amount }
        let req : ByteExternalCall.Request :=
          { kind := .call, caller := wPre.thisAddress.val, target := recipient % 2 ^ 160,
            value := amount, gas := gas, calldata := [] }
        cases hchk : ByteExternalCall.executeChecked adversary req paid with
        | error e =>
          rw [show ByteExternalCall.executeChecked adversary _ _ = .error e from hchk] at hexec
          simp only [finishFrame] at hexec
          cases hexec
        | ok observed =>
          rw [show ByteExternalCall.executeChecked adversary _ _ = .ok observed from hchk] at hexec
          cases hobs_suc : observed.success with
          | false =>
            have h0_and_1 : (Uint256.and (Uint256.ofNat 0) (Uint256.ofNat 1)).val = 0 := by decide
            simp only [hobs_suc, Bool.false_eq_true, ↓reduceIte, evalExpr,
              Bind.bind, Option.bind, Pure.pure, lookup_bind_same',
              wordNormalize_lt 1 (by decide), h0_and_1, bne_self_eq_false,
              finishFrame, Except.ok.injEq] at hexec
            cases hexec; cases hsuc
          | true =>
            have h1_and_1 : (Uint256.and (Uint256.ofNat 1) (Uint256.ofNat 1)).val = 1 := by decide
            simp only [hobs_suc, ↓reduceIte, evalExpr, Bind.bind,
              Option.bind, Pure.pure, lookup_bind_same',
              wordNormalize_lt 1 (by decide), h1_and_1,
              bne_iff_ne, ne_eq, one_ne_zero, not_false_eq_true,
              wordNormalize_lt rawReentrancyLockSlot hlock_lt,
              lookup_bind_other' _ "raw_slot_2" "_verity_slice_tmp_4" _ (by decide),
              findFieldWithResolvedSlot_rawStorage, writeMappingTargets, fieldIsTransient,
              List.map_cons, List.map_nil, Bool.false_eq_true,
              finishFrame, Except.ok.injEq] at hexec
            cases hexec
            refine ⟨hnotlock, hnonzero, hle_bal, adversary, gas, observed, wPre, paid,
              rfl, rfl, hpre_zero, hpre_other, hpre_lock, rfl, hpre_tasks, hpre_slot5,
              rfl, hchk, hobs_suc, ?_, ?_⟩
            · intro slot
              by_cases hslot : slot = rawReentrancyLockSlot
              · subst hslot; simp only [writePhysicalSlots_single_same]
              · rw [writePhysicalSlots_single_preserves_other _ _ _ _ (Ne.symm hslot),
                    writePhysicalSlots_single_preserves_other _ _ _ _ (Ne.symm hslot)]
                rfl
            · simp only [Verity.ContractState.selfBalance_writePhysicalSlots,
                Verity.ContractState.copyPhysicalMemory, Verity.ContractState.installPhysicalMemory]

/-- Unified `withdraw()` kernel on arbitrary `DenoteState` (top-level & reentrant). -/
private theorem withdraw_core_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (initWorld : Verity.ContractState) (s : DenoteState) (result : FrameResult)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s (escrowFn 46).body) = .ok result)
    (hsuc : result.success = true) :
    let sender := s.world.sender.val
    let amount := withdrawableVal oracle s.world sender
    reentrancyLockVal s.world ≠ 2 ∧
    amount ≠ 0 ∧
    amount ≤ s.world.selfBalance.val ∧
    ∃ adversary gas observed preCallWorld paidWorld,
      s.byteCallAdversary = some adversary ∧
      s.byteCallGas = some gas ∧
      withdrawableVal oracle preCallWorld sender = 0 ∧
      (∀ a, a < 2 ^ 160 → a ≠ sender →
        withdrawableVal oracle preCallWorld a = withdrawableVal oracle s.world a) ∧
      reentrancyLockVal preCallWorld = 2 ∧
      preCallWorld.selfBalance = s.world.selfBalance ∧
      (∀ id off, off < 12 → preCallWorld.storage (taskSlot oracle id off) =
        s.world.storage (taskSlot oracle id off)) ∧
      preCallWorld.storage 5 = s.world.storage 5 ∧
      paidWorld = (if sender % 2 ^ 160 == preCallWorld.thisAddress.val then preCallWorld
        else { preCallWorld with selfBalance := preCallWorld.selfBalance - Uint256.ofNat amount }) ∧
      ByteExternalCall.executeChecked adversary
        { kind := .call, caller := preCallWorld.thisAddress.val,
          target := sender % 2 ^ 160, value := amount, gas := gas, calldata := [] }
        paidWorld = .ok observed ∧
      observed.success = true ∧
      (∀ slot, result.world.storage slot =
        (observed.world.writePhysicalSlots [rawReentrancyLockSlot] (Uint256.ofNat 1)).storage slot) ∧
      result.world.selfBalance = observed.world.selfBalance := by
  rw [withdraw_body_eq] at hexec
  let w0 := s.world.writePhysicalMemoryValue 64 (Uint256.ofNat 128)
  let s1 := { s with world := w0 }
  have hm0 : execStmtList oracle escrowFields s
      (.mstore (.literal 64) (.literal 128) :: (escrowFn 46).body.drop 1) =
      execStmtList oracle escrowFields s1 ((escrowFn 46).body.drop 1) := by
    simp only [execStmtList, execStmt, evalExpr,
      wordNormalize_lt 64 (by decide), wordNormalize_lt 128 (by decide), s1, w0]
  change finishFrame initWorld (execStmtList oracle escrowFields s
    (.mstore (.literal 64) (.literal 128) :: (escrowFn 46).body.drop 1)) = .ok result at hexec
  rw [hm0] at hexec
  have hmem : (s1.world.memory 64).val = 128 := by
    simp only [s1, w0, Compiler.CompilationModel.PhysicalMemory.writePhysicalMemoryValue_at,
      Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
  have hspec := withdrawCore_cei_spec oracle hcol initWorld s1 .caller s.world.sender.val
    s.world.sender.isLt
    (fun w b _ hsnd => by simp only [evalExpr_caller, hsnd, s1, w0, sender_writePhysicalMemoryValue])
    hmem result hexec hsuc
  simpa only [s1, w0, withdrawableVal, reentrancyLockVal,
    storage_writePhysicalMemoryValue, selfBalance_writePhysicalMemoryValue] using hspec

/-- `withdraw()` CEI + ReentrancyGuard + Exact Transfer Amount theorem on `executeBody`. -/
theorem withdraw_cei_and_exact_transfer (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 46).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hsuc : result.success = true) :
    let sender := before.sender.val
    let amount := withdrawableVal oracle before sender
    reentrancyLockVal before ≠ 2 ∧
    amount ≠ 0 ∧
    amount ≤ before.selfBalance.val ∧
    ∃ adversary gas observed preCallWorld paidWorld,
      byteCalls.adversary = some adversary ∧
      byteCalls.gas = some gas ∧
      withdrawableVal oracle preCallWorld sender = 0 ∧
      (∀ a, a < 2 ^ 160 → a ≠ sender →
        withdrawableVal oracle preCallWorld a = withdrawableVal oracle before a) ∧
      reentrancyLockVal preCallWorld = 2 ∧
      preCallWorld.selfBalance = before.selfBalance ∧
      (∀ id off, off < 12 → preCallWorld.storage (taskSlot oracle id off) =
        before.storage (taskSlot oracle id off)) ∧
      preCallWorld.storage 5 = before.storage 5 ∧
      paidWorld = (if sender % 2 ^ 160 == preCallWorld.thisAddress.val then preCallWorld
        else { preCallWorld with selfBalance := preCallWorld.selfBalance - Uint256.ofNat amount }) ∧
      ByteExternalCall.executeChecked adversary
        { kind := .call, caller := preCallWorld.thisAddress.val,
          target := sender % 2 ^ 160, value := amount, gas := gas, calldata := [] }
        paidWorld = .ok observed ∧
      observed.success = true ∧
      (∀ slot, result.world.storage slot =
        (observed.world.writePhysicalSlots [rawReentrancyLockSlot] (Uint256.ofNat 1)).storage slot) ∧
      result.world.selfBalance = observed.world.selfBalance :=
  withdraw_core_spec oracle hcol (beginTransaction before)
    (initDenoteState (beginTransaction before) bindings byteCalls immutables) result hexec hsuc

/-- `withdraw()` ALWAYS reverts when `reentrancyLockVal == 2` OR `withdrawable[msg.sender] == 0`. -/
theorem withdraw_reverts_if_reentrant_or_zero (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hguard : reentrancyLockVal before = 2 ∨ withdrawableVal oracle before before.sender.val = 0)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 46).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hfail : result.success = false := by
    cases hs : result.success with
    | false => rfl
    | true =>
      have hspec := withdraw_cei_and_exact_transfer oracle hcol before bindings result hexec hs
      rcases hguard with h2 | h0
      · exact False.elim (hspec.1 h2)
      · exact False.elim (hspec.2.1 h0)
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-- Unified `withdrawFor(to)` kernel on arbitrary `DenoteState` (top-level & reentrant). -/
private theorem withdrawFor_core_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (initWorld : Verity.ContractState) (s : DenoteState) (result : FrameResult)
    (hto_lt : lookupValue s.bindings "to" < 2 ^ 160)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s (escrowFn 47).body) = .ok result)
    (hsuc : result.success = true) :
    let recipient := lookupValue s.bindings "to"
    let amount := withdrawableVal oracle s.world recipient
    reentrancyLockVal s.world ≠ 2 ∧
    amount ≠ 0 ∧
    amount ≤ s.world.selfBalance.val ∧
    ∃ adversary gas observed preCallWorld paidWorld,
      s.byteCallAdversary = some adversary ∧
      s.byteCallGas = some gas ∧
      withdrawableVal oracle preCallWorld recipient = 0 ∧
      (∀ a, a < 2 ^ 160 → a ≠ recipient →
        withdrawableVal oracle preCallWorld a = withdrawableVal oracle s.world a) ∧
      reentrancyLockVal preCallWorld = 2 ∧
      preCallWorld.selfBalance = s.world.selfBalance ∧
      (∀ id off, off < 12 → preCallWorld.storage (taskSlot oracle id off) =
        s.world.storage (taskSlot oracle id off)) ∧
      preCallWorld.storage 5 = s.world.storage 5 ∧
      paidWorld = (if recipient % 2 ^ 160 == preCallWorld.thisAddress.val then preCallWorld
        else { preCallWorld with selfBalance := preCallWorld.selfBalance - Uint256.ofNat amount }) ∧
      ByteExternalCall.executeChecked adversary
        { kind := .call, caller := preCallWorld.thisAddress.val,
          target := recipient % 2 ^ 160, value := amount, gas := gas, calldata := [] }
        paidWorld = .ok observed ∧
      observed.success = true ∧
      (∀ slot, result.world.storage slot =
        (observed.world.writePhysicalSlots [rawReentrancyLockSlot] (Uint256.ofNat 1)).storage slot) ∧
      result.world.selfBalance = observed.world.selfBalance := by
  rw [withdrawFor_body_eq] at hexec
  let w0 := s.world.writePhysicalMemoryValue 64 (Uint256.ofNat 128)
  let s1 := { s with world := w0 }
  have hm0 : execStmtList oracle escrowFields s
      (.mstore (.literal 64) (.literal 128) :: (escrowFn 47).body.drop 1) =
      execStmtList oracle escrowFields s1 ((escrowFn 47).body.drop 1) := by
    simp only [execStmtList, execStmt, evalExpr,
      wordNormalize_lt 64 (by decide), wordNormalize_lt 128 (by decide), s1, w0]
  change finishFrame initWorld (execStmtList oracle escrowFields s
    (.mstore (.literal 64) (.literal 128) :: (escrowFn 47).body.drop 1)) = .ok result at hexec
  rw [hm0] at hexec
  have hnr := nonReverting_of_finishFrame_success hexec hsuc
  have hdrop1 : (escrowFn 47).body.drop 1 =
      .ite (.lt (.calldataload (.literal 4)) (.literal 1461501637330902918203684832716283019655932542976)) [] [.revertEmpty] ::
      (escrowFn 47).body.drop 2 := rfl
  rw [hdrop1] at hexec hnr
  obtain ⟨_, hstep⟩ := step_ite_revertEmpty
    (evalExpr_lt (evalExpr_calldataload (evalExpr_literal oracle escrowFields _ 4))
      (evalExpr_literal oracle escrowFields _ 1461501637330902918203684832716283019655932542976)) hnr
  rw [hstep] at hexec
  have hmem : (s1.world.memory 64).val = 128 := by
    simp only [s1, w0, Compiler.CompilationModel.PhysicalMemory.writePhysicalMemoryValue_at,
      Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
  have hspec := withdrawCore_cei_spec oracle hcol initWorld s1 (.param "to")
    (lookupValue s.bindings "to") hto_lt
    (fun _ b hb _ => by simp only [evalExpr_param, hb "to" rfl, s1]) hmem result hexec hsuc
  simpa only [s1, w0, withdrawableVal, reentrancyLockVal,
    storage_writePhysicalMemoryValue, selfBalance_writePhysicalMemoryValue] using hspec

/-- `withdrawFor(to)` CEI + ReentrancyGuard + Exact Transfer Amount theorem on `executeBody`. -/
theorem withdrawFor_cei_and_exact_transfer (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hto_lt : lookupValue bindings "to" < 2 ^ 160)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 47).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hsuc : result.success = true) :
    let recipient := lookupValue bindings "to"
    let amount := withdrawableVal oracle before recipient
    reentrancyLockVal before ≠ 2 ∧
    amount ≠ 0 ∧
    amount ≤ before.selfBalance.val ∧
    ∃ adversary gas observed preCallWorld paidWorld,
      byteCalls.adversary = some adversary ∧
      byteCalls.gas = some gas ∧
      withdrawableVal oracle preCallWorld recipient = 0 ∧
      (∀ a, a < 2 ^ 160 → a ≠ recipient →
        withdrawableVal oracle preCallWorld a = withdrawableVal oracle before a) ∧
      reentrancyLockVal preCallWorld = 2 ∧
      preCallWorld.selfBalance = before.selfBalance ∧
      (∀ id off, off < 12 → preCallWorld.storage (taskSlot oracle id off) =
        before.storage (taskSlot oracle id off)) ∧
      preCallWorld.storage 5 = before.storage 5 ∧
      paidWorld = (if recipient % 2 ^ 160 == preCallWorld.thisAddress.val then preCallWorld
        else { preCallWorld with selfBalance := preCallWorld.selfBalance - Uint256.ofNat amount }) ∧
      ByteExternalCall.executeChecked adversary
        { kind := .call, caller := preCallWorld.thisAddress.val,
          target := recipient % 2 ^ 160, value := amount, gas := gas, calldata := [] }
        paidWorld = .ok observed ∧
      observed.success = true ∧
      (∀ slot, result.world.storage slot =
        (observed.world.writePhysicalSlots [rawReentrancyLockSlot] (Uint256.ofNat 1)).storage slot) ∧
      result.world.selfBalance = observed.world.selfBalance :=
  withdrawFor_core_spec oracle hcol (beginTransaction before)
    (initDenoteState (beginTransaction before) bindings byteCalls immutables) result hto_lt hexec hsuc

/-- `withdrawFor(to)` ALWAYS reverts when `reentrancyLockVal == 2` OR `withdrawable[to] == 0`. -/
theorem withdrawFor_reverts_if_reentrant_or_zero (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hto_lt : lookupValue bindings "to" < 2 ^ 160)
    (hguard : reentrancyLockVal before = 2 ∨
              withdrawableVal oracle before (lookupValue bindings "to") = 0)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 47).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hfail : result.success = false := by
    cases hs : result.success with
    | false => rfl
    | true =>
      have hspec := withdrawFor_cei_and_exact_transfer oracle hcol before bindings result hto_lt hexec hs
      rcases hguard with h2 | h0
      · exact False.elim (hspec.1 h2)
      · exact False.elim (hspec.2.1 h0)
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-- Non-double-withdraw: after a successful `withdraw()` under a storage-preserving callee,
    `withdrawable[sender] = 0`, `reentrancyLockVal = 1`, and a second `withdraw()` ALWAYS reverts. -/
theorem withdraw_no_double_withdraw (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings bindings2 : Env) (res1 res2 : FrameResult)
    {byteCalls1 byteCalls2 : ByteCallEnvironment} {immutables : String → Uint256}
    (hcallee_keeps : ∀ adv req paid obs,
      byteCalls1.adversary = some adv →
      ByteExternalCall.executeChecked adv req paid = .ok obs →
      obs.success = true →
      ∀ slot, obs.world.storage slot = paid.storage slot)
    (hexec1 : executeBody oracle escrowFields before bindings (escrowFn 46).body
      shillbotEscrowModel.errors (byteCalls := byteCalls1) (immutables := immutables) = .ok res1)
    (hsuc1 : res1.success = true)
    (hsame_sender : res1.world.sender = before.sender)
    (hexec2 : executeBody oracle escrowFields res1.world bindings2 (escrowFn 46).body
      shillbotEscrowModel.errors (byteCalls := byteCalls2) (immutables := immutables) = .ok res2) :
    withdrawableVal oracle res1.world before.sender.val = 0 ∧
    reentrancyLockVal res1.world = 1 ∧
    res2.success = false := by
  obtain ⟨_, _, _, adv, gas, obs, preW, paidW, hadv, _, hpre0, _, _, _, _, _,
    hpaid, hchk, hobs_suc, hres_sto, _⟩ :=
    withdraw_cei_and_exact_transfer oracle hcol before bindings res1 hexec1 hsuc1
  have hkeep := hcallee_keeps adv _ paidW obs hadv hchk hobs_suc
  have hw0 : withdrawableVal oracle res1.world before.sender.val = 0 := by
    have hne : rawReentrancyLockSlot ≠ withdrawableSlot oracle before.sender.val :=
      hcol.scalar_ne_withdrawable rawReentrancyLockSlot before.sender.val (by simp [isScalarSlot])
    simp only [withdrawableVal, hres_sto, writePhysicalSlots_single_preserves_other _ _ _ _ hne,
      hkeep, hpaid]
    split
    · exact hpre0
    · exact hpre0
  have hlock1 : reentrancyLockVal res1.world = 1 := by
    simp only [reentrancyLockVal, hres_sto, writePhysicalSlots_single_same,
      Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
      Nat.mod_eq_of_lt (show 1 < 2 ^ 256 by decide)]
  have hrev2 : res2.success = false := by
    have hz : withdrawableVal oracle res1.world res1.world.sender.val = 0 := by
      rw [hsame_sender]; exact hw0
    exact (withdraw_reverts_if_reentrant_or_zero oracle hcol res1.world bindings2 res2
      (Or.inr hz) hexec2).1
  exact ⟨hw0, hlock1, hrev2⟩

/-! =========================================================================
    SECTION 6: Real `executeBody` Specs for All 12 Remaining Lifecycle Functions
    ========================================================================= -/

/-! ### Section 6.0: Shared Algebraic & Symbolic-Execution Combinators -/

/-- `CreditsApplied oracle wStart wEnd credits` asserts that `wEnd` is obtained from `wStart`
    by sequentially crediting `(addr, amt)` (with `addr < 2^160` and no 256-bit overflow)
    to `withdrawable[addr]` via `PullPayment._credit`. Handles arbitrary address aliasing
    (`worker == client`, `treasury == client`, `challenger == client`, etc.) uniformly! -/
inductive CreditsApplied (oracle : DenoteOracle) :
    Verity.ContractState → Verity.ContractState → List (Nat × Nat) → Prop where
  | nil (w : Verity.ContractState) : CreditsApplied oracle w w []
  | cons {w1 w2 w3 : Verity.ContractState} {addr amt : Nat} {rest : List (Nat × Nat)}
      (haddr : addr < 2 ^ 160)
      (hovf : withdrawableVal oracle w1 addr + amt < 2 ^ 256)
      (hw2 : w2 = w1.writePhysicalSlots [withdrawableSlot oracle addr]
        (Uint256.ofNat (withdrawableVal oracle w1 addr + amt)))
      (hrest : CreditsApplied oracle w2 w3 rest) :
      CreditsApplied oracle w1 w3 ((addr, amt) :: rest)

theorem CreditsApplied.preserves_selfBalance {oracle : DenoteOracle}
    {w1 w2 : Verity.ContractState} {credits : List (Nat × Nat)}
    (h : CreditsApplied oracle w1 w2 credits) :
    w2.selfBalance = w1.selfBalance := by
  induction h with
  | nil _ => rfl
  | cons _ _ hw2 _ ih => rw [ih, hw2]; rfl

theorem CreditsApplied.preserves_nextTaskId {oracle : DenoteOracle} (hcol : NoSlotCollision oracle)
    {w1 w2 : Verity.ContractState} {credits : List (Nat × Nat)}
    (h : CreditsApplied oracle w1 w2 credits) :
    nextTaskIdVal w2 = nextTaskIdVal w1 := by
  induction h with
  | nil _ => rfl
  | @cons _ _ _ addr _ _ _ _ hw2 _ ih =>
    rw [ih, hw2]
    have hne : withdrawableSlot oracle addr ≠ 5 :=
      (hcol.scalar_ne_withdrawable 5 addr (by simp [isScalarSlot])).symm
    simp only [nextTaskIdVal, writePhysicalSlots_single_preserves_other _ _ _ _ hne]

theorem CreditsApplied.preserves_taskSlot {oracle : DenoteOracle} (hcol : NoSlotCollision oracle)
    {w1 w2 : Verity.ContractState} {credits : List (Nat × Nat)}
    (h : CreditsApplied oracle w1 w2 credits) (id off : Nat) (hoff : off < 12) :
    w2.storage (taskSlot oracle id off) = w1.storage (taskSlot oracle id off) := by
  induction h with
  | nil _ => rfl
  | @cons _ _ _ addr _ _ _ _ hw2 _ ih =>
    rw [ih, hw2]
    have hne : withdrawableSlot oracle addr ≠ taskSlot oracle id off :=
      hcol.withdrawable_ne_task addr id off hoff
    exact writePhysicalSlots_single_preserves_other _ _ _ _ hne

private theorem step_u64_abi_guard {oracle : DenoteOracle} {s : DenoteState} {rest : List Stmt}
    (hnr : NonRevertingOutcome (execStmtList oracle escrowFields s
      (.ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty] :: rest))) :
    calldataloadWord s.selector s.world.calldata 4 < 2 ^ 64 ∧
    execStmtList oracle escrowFields s
      (.ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty] :: rest) =
      execStmtList oracle escrowFields s rest := by
  have hev : evalExpr oracle escrowFields s
      (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) =
      some (boolWord (decide (calldataloadWord s.selector s.world.calldata 4 < 18446744073709551616))) := by
    rw [evalExpr_lt (evalExpr_calldataload (evalExpr_literal _ _ _ _)) (evalExpr_literal _ _ _ _),
        wordNormalize_lt 4 (by decide), wordNormalize_lt 18446744073709551616 (by decide)]
  obtain ⟨hne, hstep⟩ := step_ite_revertEmpty hev hnr
  have hlt : calldataloadWord s.selector s.world.calldata 4 < 2 ^ 64 := by
    by_contra h
    have hge : ¬(calldataloadWord s.selector s.world.calldata 4 < 18446744073709551616) := by omega
    simp [hge, boolWord] at hne
  exact ⟨hlt, hstep⟩

private theorem step_not_paused_guard {oracle : DenoteOracle} {s : DenoteState}
    {vTmp : String} {rest : List Stmt}
    (hnr : NonRevertingOutcome (execStmtList oracle escrowFields s
      ( .letVar vTmp (.logicalNot (.logicalNot (.storage "_paused"))) ::
        .ite (.localVar vTmp) [.requireError (.literal 0) "EnforcedPause" []] [] ::
        rest ))) :
    pausedVal s.world = 0 ∧
    ∃ b',
      (∀ k, k ≠ vTmp → lookupValue b' k = lookupValue s.bindings k) ∧
      execStmtList oracle escrowFields s
        ( .letVar vTmp (.logicalNot (.logicalNot (.storage "_paused"))) ::
          .ite (.localVar vTmp) [.requireError (.literal 0) "EnforcedPause" []] [] ::
          rest ) =
        execStmtList oracle escrowFields { s with bindings := b' } rest := by
  have hev : evalExpr oracle escrowFields s (.logicalNot (.logicalNot (.storage "_paused"))) =
      some (boolWord (decide (boolWord (decide (pausedVal s.world = 0)) = 0))) := by
    rw [evalExpr_logicalNot (evalExpr_logicalNot (evalExpr_storage_paused oracle s))]
  rw [step_letVar hev] at hnr ⊢
  obtain ⟨hb0, hstep⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields _ (.localVar vTmp) =
      some (boolWord (decide (boolWord (decide (pausedVal s.world = 0)) = 0))) by
      simp only [evalExpr_localVar, lookup_bind_same']) hnr
  have hp0 : pausedVal s.world = 0 := by by_contra h; simp [h, boolWord] at hb0
  exact ⟨hp0, bindValue s.bindings vTmp _, fun k hk => lookup_bind_other' _ _ _ _ (Ne.symm hk), hstep⟩

/-- Shared 7-statement guard `client ≠ 0 ∧ state == expectedState` emitted across 9 entry points
    (`claimTask`, `reclaimExpiredClaim`, `submitWork`, `approveTask`, `submitCommittedWork`,
    `challengeTask`, `resolveChallenge`, `defaultResolve`, `finalizeTask`). -/
private theorem step_task_exists_and_state_eq {oracle : DenoteOracle} {s : DenoteState}
    {tidExpr : Expr} {tid expectedState : Nat} {v0 v1 v2 v3 : String} {rest : List Stmt}
    (hexp_lt : expectedState < 2 ^ 256)
    (htid0 : evalExpr oracle escrowFields s tidExpr = some tid)
    (htid1 : ∀ x, evalExpr oracle escrowFields { s with bindings := bindValue s.bindings v0 x } tidExpr = some tid)
    (hnr : NonRevertingOutcome (execStmtList oracle escrowFields s
      ( .letVar v0 (.eq (.bitAnd (.structMember "_tasks" tidExpr "client") (.literal addrMask)) (.literal 0)) ::
        .ite (.localVar v0) [.requireError (.literal 0) "InvalidStatus" []] [] ::
        .letVar v1 (.structMember "_tasks" tidExpr "state") ::
        .ite (.lt (.localVar v1) (.literal 9)) [] [.panicCode (.literal 33)] ::
        .letVar v2 (.bitAnd (.localVar v1) (.literal 255)) ::
        .letVar v3 (.logicalNot (.eq (.localVar v2) (.literal expectedState))) ::
        .ite (.localVar v3) [.requireError (.literal 0) "InvalidStatus" []] [] ::
        rest ))) :
    taskClient oracle s.world tid ≠ 0 ∧
    taskState oracle s.world tid = expectedState ∧
    ∃ b',
      (∀ k, k ≠ v0 → k ≠ v1 → k ≠ v2 → k ≠ v3 → lookupValue b' k = lookupValue s.bindings k) ∧
      execStmtList oracle escrowFields s
        ( .letVar v0 (.eq (.bitAnd (.structMember "_tasks" tidExpr "client") (.literal addrMask)) (.literal 0)) ::
          .ite (.localVar v0) [.requireError (.literal 0) "InvalidStatus" []] [] ::
          .letVar v1 (.structMember "_tasks" tidExpr "state") ::
          .ite (.lt (.localVar v1) (.literal 9)) [] [.panicCode (.literal 33)] ::
          .letVar v2 (.bitAnd (.localVar v1) (.literal 255)) ::
          .letVar v3 (.logicalNot (.eq (.localVar v2) (.literal expectedState))) ::
          .ite (.localVar v3) [.requireError (.literal 0) "InvalidStatus" []] [] ::
          rest ) =
        execStmtList oracle escrowFields { s with bindings := b' } rest := by
  have hcm : (Uint256.and (Uint256.ofNat (taskClient oracle s.world tid)) (Uint256.ofNat addrMask)).val =
      taskClient oracle s.world tid := bitAnd_addrMask_eq (taskClient_lt oracle s.world tid)
  have hsm : (Uint256.and (Uint256.ofNat (taskState oracle s.world tid)) (Uint256.ofNat 255)).val =
      taskState oracle s.world tid := bitAnd_u8Mask_eq (taskState_lt oracle s.world tid)
  have hev0 : evalExpr oracle escrowFields s
      (.eq (.bitAnd (.structMember "_tasks" tidExpr "client") (.literal addrMask)) (.literal 0)) =
      some (boolWord (decide (taskClient oracle s.world tid = 0))) := by
    rw [evalExpr_eq
      (evalExpr_bitAnd (evalExpr_structMember_tasks_client oracle s tidExpr tid htid0) (evalExpr_literal _ _ _ _))
      (evalExpr_literal _ _ _ _), wordNormalize_lt addrMask (by decide), wordNormalize_lt 0 (by decide), hcm]
  rw [step_letVar hev0] at hnr ⊢
  let s1 := { s with bindings := bindValue s.bindings v0 (boolWord (decide (taskClient oracle s.world tid = 0))) }
  obtain ⟨hb0, hs1⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields s1 (.localVar v0) =
      some (boolWord (decide (taskClient oracle s.world tid = 0))) by
      simp only [evalExpr_localVar, s1, lookup_bind_same']) hnr
  have hclient_ne0 : taskClient oracle s.world tid ≠ 0 := by intro h; simp [h, boolWord] at hb0
  rw [hs1] at hnr ⊢
  have hev1 : evalExpr oracle escrowFields s1 (.structMember "_tasks" tidExpr "state") =
      some (taskState oracle s.world tid) :=
    evalExpr_structMember_tasks_state oracle s1 tidExpr tid (htid1 _)
  rw [step_letVar hev1] at hnr ⊢
  let s2 := { s1 with bindings := bindValue s1.bindings v1 (taskState oracle s.world tid) }
  obtain ⟨_, hs2⟩ := step_ite_panicCode
    (evalExpr_lt (evalExpr_localVar oracle escrowFields s2 v1) (evalExpr_literal oracle escrowFields s2 9)) hnr
  rw [hs2] at hnr ⊢
  have hev2 : evalExpr oracle escrowFields s2 (.bitAnd (.localVar v1) (.literal 255)) =
      some (taskState oracle s.world tid) := by
    rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
        wordNormalize_lt 255 (by decide), show lookupValue s2.bindings v1 = taskState oracle s.world tid from lookup_bind_same' _ _ _, hsm]
  rw [step_letVar hev2] at hnr ⊢
  let s3 := { s2 with bindings := bindValue s2.bindings v2 (taskState oracle s.world tid) }
  have hev3 : evalExpr oracle escrowFields s3 (.logicalNot (.eq (.localVar v2) (.literal expectedState))) =
      some (boolWord (decide (boolWord (decide (taskState oracle s.world tid = expectedState)) = 0))) := by
    rw [evalExpr_logicalNot (evalExpr_eq (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _)),
        wordNormalize_lt expectedState hexp_lt, show lookupValue s3.bindings v2 = taskState oracle s.world tid from lookup_bind_same' _ _ _]
  rw [step_letVar hev3] at hnr ⊢
  let v3val := boolWord (decide (boolWord (decide (taskState oracle s.world tid = expectedState)) = 0))
  let s4 := { s3 with bindings := bindValue s3.bindings v3 v3val }
  obtain ⟨hb3, hs3⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields s4 (.localVar v3) = some v3val by
      simp only [evalExpr_localVar, s4, lookup_bind_same']) hnr
  have hst : taskState oracle s.world tid = expectedState := by by_contra h; simp [v3val, h, boolWord] at hb3
  refine ⟨hclient_ne0, hst, s4.bindings, ?_, hs3⟩
  intro k hk0 hk1 hk2 hk3
  simp only [s4, s3, s2, s1,
    lookup_bind_other' _ _ _ _ (Ne.symm hk3),
    lookup_bind_other' _ _ _ _ (Ne.symm hk2),
    lookup_bind_other' _ _ _ _ (Ne.symm hk1),
    lookup_bind_other' _ _ _ _ (Ne.symm hk0)]

/-- Shared postcondition extractor for any frame that writes `taskState tid := newState`
    (with `newState < 256`) and finishes with a solvency-inert tail. -/
private theorem finishFrame_setTaskState_then_inert {oracle : DenoteOracle} (hcol : NoSlotCollision oracle)
    {initWorld : Verity.ContractState} {s : DenoteState} {tidExpr : Expr} {tid newState : Nat}
    {tail : List Stmt} {res : FrameResult}
    (htid_lt : tid < 2 ^ 64) (hnew_lt : newState < 2 ^ 8)
    (htid : evalExpr oracle escrowFields s tidExpr = some tid)
    (htail_inert : isSolvencyInertList tail = true)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s
      (.setStructMember "_tasks" tidExpr "state" (.literal newState) :: tail)) = .ok res)
    (hsuc : res.success = true) :
    taskState oracle res.world tid = newState ∧
    (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle res.world id = taskState oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskClient oracle res.world id = taskClient oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskEscrow oracle res.world id = taskEscrow oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskBond oracle res.world id = taskBond oracle s.world id) ∧
    (∀ a, a < 2 ^ 160 → withdrawableVal oracle res.world a = withdrawableVal oracle s.world a) ∧
    nextTaskIdVal res.world = nextTaskIdVal s.world ∧
    res.world.selfBalance = s.world.selfBalance := by
  have hnew256 : newState < 2 ^ 256 := Nat.lt_trans hnew_lt (Nat.pow_lt_pow_right (by decide) (by decide))
  rw [step_setTaskState htid (by rw [evalExpr_literal, wordNormalize_lt newState hnew256])] at hexec
  obtain ⟨w1, hw1_def⟩ : ∃ w1, w1 = s.world.modifyPhysicalSlots [taskSlot oracle tid 1]
      (fun current => Uint256.ofNat (packedWordWrite current.val newState { offset := 160, width := 8 })) := ⟨_, rfl⟩
  rw [← hw1_def] at hexec
  have htail : SolvencyStateEq oracle w1 res.world :=
    finishFrame_inert_solvency hcol htail_inert hexec hsuc
  have hw1_bal : w1.selfBalance = s.world.selfBalance := by rw [hw1_def]; rfl
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, htail.selfBalance_eq.symm.trans hw1_bal⟩
  · have hlt : ∀ x, packedWordWrite x newState { offset := 160, width := 8 } < 2 ^ 256 :=
      fun _ => (Uint256.or _ _).isLt
    rw [← htail.state_eq tid htid_lt, hw1_def]
    simp only [taskState, modifyPhysicalSlots_single_same, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
    rw [Nat.mod_eq_of_lt (hlt _),
        readPacked_packedWordWrite_same _ newState { offset := 160, width := 8 } (by decide)]
    exact Nat.mod_eq_of_lt hnew_lt
  · intro id hid hne_id
    rw [← htail.state_eq id hid, hw1_def]
    have hne : taskSlot oracle tid 1 ≠ taskSlot oracle id 1 := by
      intro hEq
      have hmod := (hcol.task_inj tid id 1 1 (by decide) (by decide) hEq).1
      rw [Nat.mod_eq_of_lt htid_lt, Nat.mod_eq_of_lt hid] at hmod
      exact hne_id hmod.symm
    simp only [taskState, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne]
  · intro id hid
    rw [← htail.client_eq id hid, hw1_def]
    have hne : taskSlot oracle tid 1 ≠ taskSlot oracle id 0 := fun h =>
      (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid id 1 0 (by decide) (by decide) h).2
    simp only [taskClient, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne]
  · intro id hid
    rw [← htail.escrow_eq id hid, hw1_def]
    have hne : taskSlot oracle tid 1 ≠ taskSlot oracle id 2 := fun h =>
      (by decide : (1 : Nat) ≠ 2) (hcol.task_inj tid id 1 2 (by decide) (by decide) h).2
    simp only [taskEscrow, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne]
  · intro id hid
    rw [← htail.bond_eq id hid, hw1_def]
    have hne : taskSlot oracle tid 1 ≠ taskSlot oracle id 11 := fun h =>
      (by decide : (1 : Nat) ≠ 11) (hcol.task_inj tid id 1 11 (by decide) (by decide) h).2
    simp only [taskBond, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne]
  · intro a ha
    rw [← htail.withdrawable_eq a ha, hw1_def]
    have hne : taskSlot oracle tid 1 ≠ withdrawableSlot oracle a :=
      (hcol.withdrawable_ne_task a tid 1 (by decide)).symm
    simp only [withdrawableVal, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne]
  · rw [← htail.nextTaskId_eq, hw1_def]
    have hne : taskSlot oracle tid 1 ≠ 5 :=
      (hcol.scalar_ne_task 5 tid 1 (by simp [isScalarSlot]) (by decide)).symm
    simp only [nextTaskIdVal, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne]

/-- Helper for `ite c (pre ++ [.stop]) [] :: rest` when `c ≠ 0` (taken branch terminates!). -/
private theorem execStmtList_ite_stop_true {oracle : DenoteOracle} {fields : List Field}
    {s : DenoteState} {c : Expr} {pre rest : List Stmt} {cv : Nat}
    (hc : evalExpr oracle fields s c = some cv) (hcv : cv ≠ 0) :
    execStmtList oracle fields s (.ite c (pre ++ [.stop]) [] :: rest) =
      execStmtList oracle fields s (pre ++ [.stop]) := by
  have hbne : (cv != 0) = true := bne_iff_ne.mpr hcv
  simp only [execStmtList, execStmt, hc, hbne, ↓reduceIte]
  rw [execStmtList_append]
  cases execStmtList oracle fields s pre <;> simp [execStmtList, execStmt]

private theorem execStmtList_ite_false {oracle : DenoteOracle} {fields : List Field}
    {s : DenoteState} {c : Expr} {t rest : List Stmt}
    (hc : evalExpr oracle fields s c = some 0) :
    execStmtList oracle fields s (.ite c t [] :: rest) =
      execStmtList oracle fields s rest := by
  simp only [execStmtList, execStmt, hc, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte]

/-! ### Section 6.1: `claimTask(taskId)` (`0 → 1`, PR #115 + Arms-Length Guard) -/

private theorem claimTask_split1 :
    (escrowFn 24).body = (escrowFn 24).body.take 10 ++ (escrowFn 24).body.drop 10 :=
  (List.take_append_drop 10 _).symm

private theorem claimTask_pre10 :
    (escrowFn 24).body.take 10 =
      [ .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty],
        .letVar "_verity_slice_tmp_0" (.logicalNot (.logicalNot (.storage "_paused"))),
        .ite (.localVar "_verity_slice_tmp_0") [.requireError (.literal 0) "EnforcedPause" []] [],
        .letVar "_verity_slice_tmp_1" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_1") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_2" (.structMember "_tasks" (.param "taskId") "state"),
        .ite (.lt (.localVar "_verity_slice_tmp_2") (.literal 9)) [] [.panicCode (.literal 33)],
        .letVar "_verity_slice_tmp_3" (.bitAnd (.localVar "_verity_slice_tmp_2") (.literal 255)),
        .letVar "_verity_slice_tmp_4" (.logicalNot (.eq (.localVar "_verity_slice_tmp_3") (.literal 0))),
        .ite (.localVar "_verity_slice_tmp_4") [.requireError (.literal 0) "InvalidStatus" []] [] ] := rfl

private theorem claimTask_split2 :
    (escrowFn 24).body.drop 10 =
      ((escrowFn 24).body.drop 10).take 41 ++
      (.setStructMember "_tasks" (.param "taskId") "state" (.literal 1) :: (escrowFn 24).body.drop 52) := rfl

private theorem claimTask_mid_inert :
    isSolvencyInertList (((escrowFn 24).body.drop 10).take 41) = true ∧
    noEarlyExitList (((escrowFn 24).body.drop 10).take 41) = true ∧
    varUnmodifiedList "taskId" (((escrowFn 24).body.drop 10).take 41) = true := by decide

private theorem claimTask_tail_inert :
    isSolvencyInertList ((escrowFn 24).body.drop 52) = true := by decide

/-- Unified `claimTask(taskId)` kernel on arbitrary `DenoteState` (top-level & reentrant). -/
private theorem claimTask_core_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (initWorld : Verity.ContractState) (s : DenoteState) (result : FrameResult)
    (htid_lt : lookupValue s.bindings "taskId" < 2 ^ 64)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s (escrowFn 24).body) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue s.bindings "taskId"
    pausedVal s.world = 0 ∧
    taskClient oracle s.world tid ≠ 0 ∧
    taskState oracle s.world tid = 0 ∧
    taskState oracle result.world tid = 1 ∧
    (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle result.world id = taskState oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskClient oracle result.world id = taskClient oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskEscrow oracle result.world id = taskEscrow oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskBond oracle result.world id = taskBond oracle s.world id) ∧
    (∀ a, a < 2 ^ 160 → withdrawableVal oracle result.world a = withdrawableVal oracle s.world a) ∧
    nextTaskIdVal result.world = nextTaskIdVal s.world ∧
    result.world.selfBalance = s.world.selfBalance := by
  intro tid
  rw [claimTask_split1, claimTask_pre10] at hexec
  simp only [List.cons_append, List.nil_append] at hexec
  have hnr := nonReverting_of_finishFrame_success hexec hsuc
  obtain ⟨_, hs0⟩ := step_u64_abi_guard hnr
  rw [hs0] at hexec hnr
  obtain ⟨hp0, b1, hb1_other, hs1⟩ := step_not_paused_guard hnr
  rw [hs1] at hexec hnr
  have htid1 : lookupValue b1 "taskId" = tid := hb1_other "taskId" (by simp)
  obtain ⟨hc_ne0, hst0, b2, hb2_other, hs2⟩ := step_task_exists_and_state_eq
    (tidExpr := .param "taskId") (tid := tid) (expectedState := 0) (by decide)
    (by simp only [evalExpr_param, htid1])
    (fun x => by simp only [evalExpr_param]; rw [lookup_bind_other' _ _ _ _ (by simp), htid1]) hnr
  rw [hs2] at hexec hnr
  have htid2 : lookupValue b2 "taskId" = tid := by
    rw [hb2_other "taskId" (by simp) (by simp) (by simp) (by simp), htid1]
  rw [claimTask_split2] at hexec hnr
  obtain ⟨sMid, hmid_eq, hmid_sol, _, hmid_var⟩ := step_inert_prefix hcol
    claimTask_mid_inert.1 claimTask_mid_inert.2.1 hnr
  rw [hmid_eq] at hexec
  have htid_mid : lookupValue sMid.bindings "taskId" = tid := by
    rw [hmid_var "taskId" claimTask_mid_inert.2.2, htid2]
  obtain ⟨hfin_st, hfin_ost, hfin_cli, hfin_esc, hfin_bond, hfin_w, hfin_nxt, hfin_bal⟩ :=
    finishFrame_setTaskState_then_inert hcol htid_lt (by decide)
      (show evalExpr oracle escrowFields sMid (.param "taskId") = some tid by
        simp only [evalExpr_param, htid_mid])
      claimTask_tail_inert hexec hsuc
  refine ⟨hp0, hc_ne0, hst0, hfin_st,
    fun id hid hne => (hfin_ost id hid hne).trans (hmid_sol.state_eq id hid).symm,
    fun id hid => (hfin_cli id hid).trans (hmid_sol.client_eq id hid).symm,
    fun id hid => (hfin_esc id hid).trans (hmid_sol.escrow_eq id hid).symm,
    fun id hid => (hfin_bond id hid).trans (hmid_sol.bond_eq id hid).symm,
    fun a ha => (hfin_w a ha).trans (hmid_sol.withdrawable_eq a ha).symm,
    hfin_nxt.trans hmid_sol.nextTaskId_eq.symm,
    hfin_bal.trans hmid_sol.selfBalance_eq.symm⟩

/-- `claimTask(taskId)` real `executeBody` transition & framing theorem: requires unpaused,
    existing `Open (0)` task; transitions `state: 0 → 1` (`Claimed`) with zero ETH/withdrawable/escrow/bond drift. -/
theorem claimTask_success_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (htid_lt : lookupValue bindings "taskId" < 2 ^ 64)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 24).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue bindings "taskId"
    pausedVal before = 0 ∧
    taskClient oracle before tid ≠ 0 ∧
    taskState oracle before tid = 0 ∧
    taskState oracle result.world tid = 1 ∧
    (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle result.world id = taskState oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskClient oracle result.world id = taskClient oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskEscrow oracle result.world id = taskEscrow oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskBond oracle result.world id = taskBond oracle before id) ∧
    (∀ a, a < 2 ^ 160 → withdrawableVal oracle result.world a = withdrawableVal oracle before a) ∧
    nextTaskIdVal result.world = nextTaskIdVal before ∧
    result.world.selfBalance = before.selfBalance :=
  claimTask_core_spec oracle hcol (beginTransaction before)
    (initDenoteState (beginTransaction before) bindings byteCalls immutables) result htid_lt hexec hsuc

/-- `claimTask(taskId)` ALWAYS reverts when paused, task nonexistent, or `state ≠ Open (0)`. -/
theorem claimTask_reverts_if_paused_or_not_open (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (htid_lt : lookupValue bindings "taskId" < 2 ^ 64)
    (hguard : pausedVal before ≠ 0 ∨
              taskClient oracle before (lookupValue bindings "taskId") = 0 ∨
              taskState oracle before (lookupValue bindings "taskId") ≠ 0)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 24).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hfail : result.success = false := by
    cases hs : result.success with
    | false => rfl
    | true =>
      have hspec := claimTask_success_spec oracle hcol before bindings result htid_lt hexec hs
      rcases hguard with hp | hc | hst
      · exact False.elim (hp hspec.1)
      · exact False.elim (hspec.2.1 hc)
      · exact False.elim (hst hspec.2.2.1)
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-! ### Section 6.2: `reclaimExpiredClaim(taskId)` (`1 → 0`) -/

private theorem reclaimExpiredClaim_split1 :
    (escrowFn 25).body = (escrowFn 25).body.take 8 ++ (escrowFn 25).body.drop 8 :=
  (List.take_append_drop 8 _).symm

private theorem reclaimExpiredClaim_pre8 :
    (escrowFn 25).body.take 8 =
      [ .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty],
        .letVar "_verity_slice_tmp_0" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_0") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_1" (.structMember "_tasks" (.param "taskId") "state"),
        .ite (.lt (.localVar "_verity_slice_tmp_1") (.literal 9)) [] [.panicCode (.literal 33)],
        .letVar "_verity_slice_tmp_2" (.bitAnd (.localVar "_verity_slice_tmp_1") (.literal 255)),
        .letVar "_verity_slice_tmp_3" (.logicalNot (.eq (.localVar "_verity_slice_tmp_2") (.literal 1))),
        .ite (.localVar "_verity_slice_tmp_3") [.requireError (.literal 0) "InvalidStatus" []] [] ] := rfl

private theorem reclaimExpiredClaim_split2 :
    (escrowFn 25).body.drop 8 =
      ((escrowFn 25).body.drop 8).take 24 ++
      (.setStructMember "_tasks" (.param "taskId") "state" (.literal 0) :: (escrowFn 25).body.drop 33) := rfl

private theorem reclaimExpiredClaim_mid_inert :
    isSolvencyInertList (((escrowFn 25).body.drop 8).take 24) = true ∧
    noEarlyExitList (((escrowFn 25).body.drop 8).take 24) = true ∧
    varUnmodifiedList "taskId" (((escrowFn 25).body.drop 8).take 24) = true := by decide

private theorem reclaimExpiredClaim_tail_inert :
    isSolvencyInertList ((escrowFn 25).body.drop 33) = true := by decide

/-- Unified `reclaimExpiredClaim(taskId)` kernel (`1 → 0`, active→active, zero ETH drift). -/
private theorem reclaimExpiredClaim_core_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (initWorld : Verity.ContractState) (s : DenoteState) (result : FrameResult)
    (htid_lt : lookupValue s.bindings "taskId" < 2 ^ 64)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s (escrowFn 25).body) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue s.bindings "taskId"
    taskClient oracle s.world tid ≠ 0 ∧
    taskState oracle s.world tid = 1 ∧
    taskState oracle result.world tid = 0 ∧
    (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle result.world id = taskState oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskClient oracle result.world id = taskClient oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskEscrow oracle result.world id = taskEscrow oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskBond oracle result.world id = taskBond oracle s.world id) ∧
    (∀ a, a < 2 ^ 160 → withdrawableVal oracle result.world a = withdrawableVal oracle s.world a) ∧
    nextTaskIdVal result.world = nextTaskIdVal s.world ∧
    result.world.selfBalance = s.world.selfBalance := by
  intro tid
  rw [reclaimExpiredClaim_split1, reclaimExpiredClaim_pre8] at hexec
  simp only [List.cons_append, List.nil_append] at hexec
  have hnr := nonReverting_of_finishFrame_success hexec hsuc
  obtain ⟨_, hs0⟩ := step_u64_abi_guard hnr
  rw [hs0] at hexec hnr
  obtain ⟨hc_ne0, hst1, b1, hb1_other, hs1⟩ := step_task_exists_and_state_eq
    (tidExpr := .param "taskId") (tid := tid) (expectedState := 1) (by decide) rfl
    (fun x => by simp only [evalExpr_param]; rw [lookup_bind_other' _ _ _ _ (by simp)]) hnr
  rw [hs1] at hexec hnr
  have htid1 : lookupValue b1 "taskId" = tid := hb1_other "taskId" (by simp) (by simp) (by simp) (by simp)
  rw [reclaimExpiredClaim_split2] at hexec hnr
  obtain ⟨sMid, hmid_eq, hmid_sol, _, hmid_var⟩ := step_inert_prefix hcol
    reclaimExpiredClaim_mid_inert.1 reclaimExpiredClaim_mid_inert.2.1 hnr
  rw [hmid_eq] at hexec
  have htid_mid : lookupValue sMid.bindings "taskId" = tid := by
    rw [hmid_var "taskId" reclaimExpiredClaim_mid_inert.2.2, htid1]
  obtain ⟨hfin_st, hfin_ost, hfin_cli, hfin_esc, hfin_bond, hfin_w, hfin_nxt, hfin_bal⟩ :=
    finishFrame_setTaskState_then_inert hcol htid_lt (by decide)
      (show evalExpr oracle escrowFields sMid (.param "taskId") = some tid by
        simp only [evalExpr_param, htid_mid])
      reclaimExpiredClaim_tail_inert hexec hsuc
  refine ⟨hc_ne0, hst1, hfin_st,
    fun id hid hne => (hfin_ost id hid hne).trans (hmid_sol.state_eq id hid).symm,
    fun id hid => (hfin_cli id hid).trans (hmid_sol.client_eq id hid).symm,
    fun id hid => (hfin_esc id hid).trans (hmid_sol.escrow_eq id hid).symm,
    fun id hid => (hfin_bond id hid).trans (hmid_sol.bond_eq id hid).symm,
    fun a ha => (hfin_w a ha).trans (hmid_sol.withdrawable_eq a ha).symm,
    hfin_nxt.trans hmid_sol.nextTaskId_eq.symm,
    hfin_bal.trans hmid_sol.selfBalance_eq.symm⟩

/-- `reclaimExpiredClaim(taskId)` real `executeBody` transition theorem (`Claimed (1) → Open (0)`). -/
theorem reclaimExpiredClaim_success_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (htid_lt : lookupValue bindings "taskId" < 2 ^ 64)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 25).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue bindings "taskId"
    taskClient oracle before tid ≠ 0 ∧
    taskState oracle before tid = 1 ∧
    taskState oracle result.world tid = 0 ∧
    (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle result.world id = taskState oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskClient oracle result.world id = taskClient oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskEscrow oracle result.world id = taskEscrow oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskBond oracle result.world id = taskBond oracle before id) ∧
    (∀ a, a < 2 ^ 160 → withdrawableVal oracle result.world a = withdrawableVal oracle before a) ∧
    nextTaskIdVal result.world = nextTaskIdVal before ∧
    result.world.selfBalance = before.selfBalance :=
  reclaimExpiredClaim_core_spec oracle hcol (beginTransaction before)
    (initDenoteState (beginTransaction before) bindings byteCalls immutables) result htid_lt hexec hsuc

/-! ### Section 6.3: `submitWork(taskId, contentIdHash, artifactHash)` (`1 → 2`, Worker Guard) -/

private theorem submitWork_split1 :
    (escrowFn 28).body = (escrowFn 28).body.take 12 ++ (escrowFn 28).body.drop 12 :=
  (List.take_append_drop 12 _).symm

private theorem submitWork_pre12 :
    (escrowFn 28).body.take 12 =
      [ .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty],
        .letVar "_verity_slice_tmp_0" (.logicalNot (.logicalNot (.storage "_paused"))),
        .ite (.localVar "_verity_slice_tmp_0") [.requireError (.literal 0) "EnforcedPause" []] [],
        .letVar "_verity_slice_tmp_1" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_1") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_2" (.structMember "_tasks" (.param "taskId") "state"),
        .ite (.lt (.localVar "_verity_slice_tmp_2") (.literal 9)) [] [.panicCode (.literal 33)],
        .letVar "_verity_slice_tmp_3" (.bitAnd (.localVar "_verity_slice_tmp_2") (.literal 255)),
        .letVar "_verity_slice_tmp_4" (.logicalNot (.eq (.localVar "_verity_slice_tmp_3") (.literal 1))),
        .ite (.localVar "_verity_slice_tmp_4") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_5" (.logicalNot (.eq (.bitAnd .caller (.literal addrMask)) (.bitAnd (.structMember "_tasks" (.param "taskId") "worker") (.literal addrMask)))),
        .ite (.localVar "_verity_slice_tmp_5") [.requireError (.literal 0) "NotParticipant" []] [] ] := rfl

private theorem submitWork_split2 :
    (escrowFn 28).body.drop 12 =
      ((escrowFn 28).body.drop 12).take 20 ++
      (.setStructMember "_tasks" (.param "taskId") "state" (.literal 2) :: (escrowFn 28).body.drop 33) := rfl

private theorem submitWork_mid_inert :
    isSolvencyInertList (((escrowFn 28).body.drop 12).take 20) = true ∧
    noEarlyExitList (((escrowFn 28).body.drop 12).take 20) = true ∧
    varUnmodifiedList "taskId" (((escrowFn 28).body.drop 12).take 20) = true := by decide

private theorem submitWork_tail_inert :
    isSolvencyInertList ((escrowFn 28).body.drop 33) = true := by decide

/-- Unified `submitWork` kernel (`Claimed (1) → Submitted (2)`, worker-only, zero ETH drift). -/
private theorem submitWork_core_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (initWorld : Verity.ContractState) (s : DenoteState) (result : FrameResult)
    (htid_lt : lookupValue s.bindings "taskId" < 2 ^ 64)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s (escrowFn 28).body) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue s.bindings "taskId"
    pausedVal s.world = 0 ∧
    taskClient oracle s.world tid ≠ 0 ∧
    taskState oracle s.world tid = 1 ∧
    s.world.sender.val = taskWorker oracle s.world tid ∧
    taskState oracle result.world tid = 2 ∧
    (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle result.world id = taskState oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskClient oracle result.world id = taskClient oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskEscrow oracle result.world id = taskEscrow oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskBond oracle result.world id = taskBond oracle s.world id) ∧
    (∀ a, a < 2 ^ 160 → withdrawableVal oracle result.world a = withdrawableVal oracle s.world a) ∧
    nextTaskIdVal result.world = nextTaskIdVal s.world ∧
    result.world.selfBalance = s.world.selfBalance := by
  intro tid
  rw [submitWork_split1, submitWork_pre12] at hexec
  simp only [List.cons_append, List.nil_append] at hexec
  have hnr := nonReverting_of_finishFrame_success hexec hsuc
  obtain ⟨_, hs0⟩ := step_u64_abi_guard hnr
  rw [hs0] at hexec hnr
  obtain ⟨hp0, b1, hb1_other, hs1⟩ := step_not_paused_guard hnr
  rw [hs1] at hexec hnr
  have htid1 : lookupValue b1 "taskId" = tid := hb1_other "taskId" (by simp)
  obtain ⟨hc_ne0, hst1, b2, hb2_other, hs2⟩ := step_task_exists_and_state_eq
    (tidExpr := .param "taskId") (tid := tid) (expectedState := 1) (by decide)
    (by simp only [evalExpr_param, htid1])
    (fun x => by simp only [evalExpr_param]; rw [lookup_bind_other' _ _ _ _ (by simp), htid1]) hnr
  rw [hs2] at hexec hnr
  have htid2 : lookupValue b2 "taskId" = tid := by
    rw [hb2_other "taskId" (by simp) (by simp) (by simp) (by simp), htid1]
  -- msg.sender == task.worker guard
  have hwm : (Uint256.and (Uint256.ofNat (taskWorker oracle s.world tid)) (Uint256.ofNat addrMask)).val =
      taskWorker oracle s.world tid := bitAnd_addrMask_eq (readPacked_lt _ _)
  have hsm : (Uint256.and (Uint256.ofNat s.world.sender.val) (Uint256.ofNat addrMask)).val =
      s.world.sender.val := bitAnd_addrMask_eq s.world.sender.isLt
  have hev5 : evalExpr oracle escrowFields { s with bindings := b2 }
      (.logicalNot (.eq (.bitAnd .caller (.literal addrMask))
        (.bitAnd (.structMember "_tasks" (.param "taskId") "worker") (.literal addrMask)))) =
      some (boolWord (decide (boolWord (decide (s.world.sender.val = taskWorker oracle s.world tid)) = 0))) := by
    rw [evalExpr_logicalNot (evalExpr_eq
      (evalExpr_bitAnd (evalExpr_caller _ _ _) (evalExpr_literal _ _ _ _))
      (evalExpr_bitAnd (evalExpr_structMember_tasks_worker oracle _ (.param "taskId") tid
        (by simp only [evalExpr_param, htid2])) (evalExpr_literal _ _ _ _))),
      wordNormalize_lt addrMask (by decide), hsm, hwm]
  rw [step_letVar hev5] at hexec hnr
  obtain ⟨hb5, hs5⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields _ (.localVar "_verity_slice_tmp_5") =
      some (boolWord (decide (boolWord (decide (s.world.sender.val = taskWorker oracle s.world tid)) = 0))) by
      simp only [evalExpr_localVar, lookup_bind_same']) hnr
  have hworker_eq : s.world.sender.val = taskWorker oracle s.world tid := by
    by_contra h; simp [h, boolWord] at hb5
  rw [hs5] at hexec hnr
  rw [submitWork_split2] at hexec hnr
  obtain ⟨sMid, hmid_eq, hmid_sol, _, hmid_var⟩ := step_inert_prefix hcol
    submitWork_mid_inert.1 submitWork_mid_inert.2.1 hnr
  rw [hmid_eq] at hexec
  have htid_mid : lookupValue sMid.bindings "taskId" = tid := by
    rw [hmid_var "taskId" submitWork_mid_inert.2.2,
        lookup_bind_other' b2 "_verity_slice_tmp_5" "taskId" _ (by simp), htid2]
  obtain ⟨hfin_st, hfin_ost, hfin_cli, hfin_esc, hfin_bond, hfin_w, hfin_nxt, hfin_bal⟩ :=
    finishFrame_setTaskState_then_inert hcol htid_lt (by decide)
      (show evalExpr oracle escrowFields sMid (.param "taskId") = some tid by
        simp only [evalExpr_param, htid_mid])
      submitWork_tail_inert hexec hsuc
  refine ⟨hp0, hc_ne0, hst1, hworker_eq, hfin_st,
    fun id hid hne => (hfin_ost id hid hne).trans (hmid_sol.state_eq id hid).symm,
    fun id hid => (hfin_cli id hid).trans (hmid_sol.client_eq id hid).symm,
    fun id hid => (hfin_esc id hid).trans (hmid_sol.escrow_eq id hid).symm,
    fun id hid => (hfin_bond id hid).trans (hmid_sol.bond_eq id hid).symm,
    fun a ha => (hfin_w a ha).trans (hmid_sol.withdrawable_eq a ha).symm,
    hfin_nxt.trans hmid_sol.nextTaskId_eq.symm,
    hfin_bal.trans hmid_sol.selfBalance_eq.symm⟩

/-- `submitWork` real `executeBody` theorem: enforces `msg.sender == task.worker` & `state == Claimed (1)`,
    and transitions `state: 1 → 2` (`Submitted`). -/
theorem submitWork_success_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (htid_lt : lookupValue bindings "taskId" < 2 ^ 64)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 28).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue bindings "taskId"
    pausedVal before = 0 ∧
    taskClient oracle before tid ≠ 0 ∧
    taskState oracle before tid = 1 ∧
    before.sender.val = taskWorker oracle before tid ∧
    taskState oracle result.world tid = 2 ∧
    (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle result.world id = taskState oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskClient oracle result.world id = taskClient oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskEscrow oracle result.world id = taskEscrow oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskBond oracle result.world id = taskBond oracle before id) ∧
    (∀ a, a < 2 ^ 160 → withdrawableVal oracle result.world a = withdrawableVal oracle before a) ∧
    nextTaskIdVal result.world = nextTaskIdVal before ∧
    result.world.selfBalance = before.selfBalance :=
  submitWork_core_spec oracle hcol (beginTransaction before)
    (initDenoteState (beginTransaction before) bindings byteCalls immutables) result htid_lt hexec hsuc

/-- `submitWork` ALWAYS reverts when `msg.sender ≠ task.worker` OR `state ≠ Claimed (1)`. -/
theorem submitWork_reverts_if_not_worker_or_not_claimed (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (htid_lt : lookupValue bindings "taskId" < 2 ^ 64)
    (hguard : before.sender.val ≠ taskWorker oracle before (lookupValue bindings "taskId") ∨
              taskState oracle before (lookupValue bindings "taskId") ≠ 1)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 28).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hfail : result.success = false := by
    cases hs : result.success with
    | false => rfl
    | true =>
      have hspec := submitWork_success_spec oracle hcol before bindings result htid_lt hexec hs
      rcases hguard with hw | hst
      · exact False.elim (hw hspec.2.2.2.1)
      · exact False.elim (hst hspec.2.2.1)
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-! ### Section 6.4: `approveTask(taskId)` (`2 → 7`, Client-Only + `requiresApproval`) -/

private theorem approveTask_split1 :
    (escrowFn 29).body = (escrowFn 29).body.take 14 ++ (escrowFn 29).body.drop 14 :=
  (List.take_append_drop 14 _).symm

private theorem approveTask_pre14 :
    (escrowFn 29).body.take 14 =
      [ .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty],
        .letVar "_verity_slice_tmp_0" (.logicalNot (.logicalNot (.storage "_paused"))),
        .ite (.localVar "_verity_slice_tmp_0") [.requireError (.literal 0) "EnforcedPause" []] [],
        .letVar "_verity_slice_tmp_1" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_1") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_2" (.structMember "_tasks" (.param "taskId") "state"),
        .ite (.lt (.localVar "_verity_slice_tmp_2") (.literal 9)) [] [.panicCode (.literal 33)],
        .letVar "_verity_slice_tmp_3" (.bitAnd (.localVar "_verity_slice_tmp_2") (.literal 255)),
        .letVar "_verity_slice_tmp_4" (.logicalNot (.eq (.localVar "_verity_slice_tmp_3") (.literal 2))),
        .ite (.localVar "_verity_slice_tmp_4") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_5" (.logicalNot (.logicalNot (.logicalNot (.structMember "_tasks" (.param "taskId") "requiresApproval")))),
        .ite (.localVar "_verity_slice_tmp_5") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_6" (.logicalNot (.eq (.bitAnd .caller (.literal addrMask)) (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)))),
        .ite (.localVar "_verity_slice_tmp_6") [.requireError (.literal 0) "NotParticipant" []] [] ] := rfl

private theorem approveTask_split2 :
    (escrowFn 29).body.drop 14 =
      ((escrowFn 29).body.drop 14).take 7 ++
      (.setStructMember "_tasks" (.param "taskId") "state" (.literal 7) :: (escrowFn 29).body.drop 22) := rfl

private theorem approveTask_mid_inert :
    isSolvencyInertList (((escrowFn 29).body.drop 14).take 7) = true ∧
    noEarlyExitList (((escrowFn 29).body.drop 14).take 7) = true ∧
    varUnmodifiedList "taskId" (((escrowFn 29).body.drop 14).take 7) = true := by decide

private theorem approveTask_tail_inert :
    isSolvencyInertList ((escrowFn 29).body.drop 22) = true := by decide

/-- Unified `approveTask(taskId)` kernel (`Submitted (2) → Approved (7)`, client-only & `requiresApproval ≠ 0`). -/
private theorem approveTask_core_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (initWorld : Verity.ContractState) (s : DenoteState) (result : FrameResult)
    (htid_lt : lookupValue s.bindings "taskId" < 2 ^ 64)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s (escrowFn 29).body) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue s.bindings "taskId"
    pausedVal s.world = 0 ∧
    taskClient oracle s.world tid ≠ 0 ∧
    taskState oracle s.world tid = 2 ∧
    taskRequiresApproval oracle s.world tid ≠ 0 ∧
    s.world.sender.val = taskClient oracle s.world tid ∧
    taskState oracle result.world tid = 7 ∧
    (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle result.world id = taskState oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskClient oracle result.world id = taskClient oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskEscrow oracle result.world id = taskEscrow oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskBond oracle result.world id = taskBond oracle s.world id) ∧
    (∀ a, a < 2 ^ 160 → withdrawableVal oracle result.world a = withdrawableVal oracle s.world a) ∧
    nextTaskIdVal result.world = nextTaskIdVal s.world ∧
    result.world.selfBalance = s.world.selfBalance := by
  intro tid
  rw [approveTask_split1, approveTask_pre14] at hexec
  simp only [List.cons_append, List.nil_append] at hexec
  have hnr := nonReverting_of_finishFrame_success hexec hsuc
  obtain ⟨_, hs0⟩ := step_u64_abi_guard hnr
  rw [hs0] at hexec hnr
  obtain ⟨hp0, b1, hb1_other, hs1⟩ := step_not_paused_guard hnr
  rw [hs1] at hexec hnr
  have htid1 : lookupValue b1 "taskId" = tid := hb1_other "taskId" (by simp)
  obtain ⟨hc_ne0, hst2, b2, hb2_other, hs2⟩ := step_task_exists_and_state_eq
    (tidExpr := .param "taskId") (tid := tid) (expectedState := 2) (by decide)
    (by simp only [evalExpr_param, htid1])
    (fun x => by simp only [evalExpr_param]; rw [lookup_bind_other' _ _ _ _ (by simp), htid1]) hnr
  rw [hs2] at hexec hnr
  have htid2 : lookupValue b2 "taskId" = tid := by
    rw [hb2_other "taskId" (by simp) (by simp) (by simp) (by simp), htid1]
  -- requiresApproval ≠ 0 guard
  have hev5 : evalExpr oracle escrowFields { s with bindings := b2 }
      (.logicalNot (.logicalNot (.logicalNot (.structMember "_tasks" (.param "taskId") "requiresApproval")))) =
      some (boolWord (decide (boolWord (decide (boolWord (decide (taskRequiresApproval oracle s.world tid = 0)) = 0)) = 0))) := by
    rw [evalExpr_logicalNot (evalExpr_logicalNot (evalExpr_logicalNot
      (evalExpr_structMember_tasks_requiresApproval oracle _ (.param "taskId") tid
        (by simp only [evalExpr_param, htid2]))))]
  rw [step_letVar hev5] at hexec hnr
  obtain ⟨hb5, hs5⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields _ (.localVar "_verity_slice_tmp_5") =
      some (boolWord (decide (boolWord (decide (boolWord (decide (taskRequiresApproval oracle s.world tid = 0)) = 0)) = 0))) by
      simp only [evalExpr_localVar, lookup_bind_same']) hnr
  have hreq : taskRequiresApproval oracle s.world tid ≠ 0 := by intro h; simp [h, boolWord] at hb5
  rw [hs5] at hexec hnr
  let b3 := bindValue b2 "_verity_slice_tmp_5"
    (boolWord (decide (boolWord (decide (boolWord (decide (taskRequiresApproval oracle s.world tid = 0)) = 0)) = 0)))
  have htid3 : lookupValue b3 "taskId" = tid := by
    rw [lookup_bind_other' b2 "_verity_slice_tmp_5" "taskId" _ (by simp), htid2]
  -- msg.sender == client guard
  have hcm : (Uint256.and (Uint256.ofNat (taskClient oracle s.world tid)) (Uint256.ofNat addrMask)).val =
      taskClient oracle s.world tid := bitAnd_addrMask_eq (taskClient_lt oracle s.world tid)
  have hsm : (Uint256.and (Uint256.ofNat s.world.sender.val) (Uint256.ofNat addrMask)).val =
      s.world.sender.val := bitAnd_addrMask_eq s.world.sender.isLt
  have hev6 : evalExpr oracle escrowFields { s with bindings := b3 }
      (.logicalNot (.eq (.bitAnd .caller (.literal addrMask))
        (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)))) =
      some (boolWord (decide (boolWord (decide (s.world.sender.val = taskClient oracle s.world tid)) = 0))) := by
    rw [evalExpr_logicalNot (evalExpr_eq
      (evalExpr_bitAnd (evalExpr_caller _ _ _) (evalExpr_literal _ _ _ _))
      (evalExpr_bitAnd (evalExpr_structMember_tasks_client oracle _ (.param "taskId") tid
        (by simp only [evalExpr_param, htid3])) (evalExpr_literal _ _ _ _))),
      wordNormalize_lt addrMask (by decide), hsm, hcm]
  rw [step_letVar hev6] at hexec hnr
  obtain ⟨hb6, hs6⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields _ (.localVar "_verity_slice_tmp_6") =
      some (boolWord (decide (boolWord (decide (s.world.sender.val = taskClient oracle s.world tid)) = 0))) by
      simp only [evalExpr_localVar, lookup_bind_same']) hnr
  have hclient_eq : s.world.sender.val = taskClient oracle s.world tid := by
    by_contra h; simp [h, boolWord] at hb6
  rw [hs6] at hexec hnr
  rw [approveTask_split2] at hexec hnr
  obtain ⟨sMid, hmid_eq, hmid_sol, _, hmid_var⟩ := step_inert_prefix hcol
    approveTask_mid_inert.1 approveTask_mid_inert.2.1 hnr
  rw [hmid_eq] at hexec
  have htid_mid : lookupValue sMid.bindings "taskId" = tid := by
    rw [hmid_var "taskId" approveTask_mid_inert.2.2,
        lookup_bind_other' b3 "_verity_slice_tmp_6" "taskId" _ (by simp), htid3]
  obtain ⟨hfin_st, hfin_ost, hfin_cli, hfin_esc, hfin_bond, hfin_w, hfin_nxt, hfin_bal⟩ :=
    finishFrame_setTaskState_then_inert hcol htid_lt (by decide)
      (show evalExpr oracle escrowFields sMid (.param "taskId") = some tid by
        simp only [evalExpr_param, htid_mid])
      approveTask_tail_inert hexec hsuc
  refine ⟨hp0, hc_ne0, hst2, hreq, hclient_eq, hfin_st,
    fun id hid hne => (hfin_ost id hid hne).trans (hmid_sol.state_eq id hid).symm,
    fun id hid => (hfin_cli id hid).trans (hmid_sol.client_eq id hid).symm,
    fun id hid => (hfin_esc id hid).trans (hmid_sol.escrow_eq id hid).symm,
    fun id hid => (hfin_bond id hid).trans (hmid_sol.bond_eq id hid).symm,
    fun a ha => (hfin_w a ha).trans (hmid_sol.withdrawable_eq a ha).symm,
    hfin_nxt.trans hmid_sol.nextTaskId_eq.symm,
    hfin_bal.trans hmid_sol.selfBalance_eq.symm⟩

/-- `approveTask(taskId)` real `executeBody` theorem: enforces client-only, `requiresApproval ≠ 0`,
    and `state == Submitted (2)`, transitioning `state: 2 → 7` (`Approved`). -/
theorem approveTask_success_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (htid_lt : lookupValue bindings "taskId" < 2 ^ 64)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 29).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue bindings "taskId"
    pausedVal before = 0 ∧
    taskClient oracle before tid ≠ 0 ∧
    taskState oracle before tid = 2 ∧
    taskRequiresApproval oracle before tid ≠ 0 ∧
    before.sender.val = taskClient oracle before tid ∧
    taskState oracle result.world tid = 7 ∧
    (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle result.world id = taskState oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskClient oracle result.world id = taskClient oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskEscrow oracle result.world id = taskEscrow oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskBond oracle result.world id = taskBond oracle before id) ∧
    (∀ a, a < 2 ^ 160 → withdrawableVal oracle result.world a = withdrawableVal oracle before a) ∧
    nextTaskIdVal result.world = nextTaskIdVal before ∧
    result.world.selfBalance = before.selfBalance :=
  approveTask_core_spec oracle hcol (beginTransaction before)
    (initDenoteState (beginTransaction before) bindings byteCalls immutables) result htid_lt hexec hsuc

/-- `approveTask(taskId)` ALWAYS reverts when `msg.sender ≠ client`, `requiresApproval == 0`,
    or `state ≠ Submitted (2)`. -/
theorem approveTask_reverts_if_unauthorized_or_invalid (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (htid_lt : lookupValue bindings "taskId" < 2 ^ 64)
    (hguard : before.sender.val ≠ taskClient oracle before (lookupValue bindings "taskId") ∨
              taskRequiresApproval oracle before (lookupValue bindings "taskId") = 0 ∨
              taskState oracle before (lookupValue bindings "taskId") ≠ 2)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 29).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hfail : result.success = false := by
    cases hs : result.success with
    | false => rfl
    | true =>
      have hspec := approveTask_success_spec oracle hcol before bindings result htid_lt hexec hs
      rcases hguard with hc | hr | hst
      · exact False.elim (hc hspec.2.2.2.2.1)
      · exact False.elim (hspec.2.2.2.1 hr)
      · exact False.elim (hst hspec.2.2.1)
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-! ### Section 6.5: `submitCommittedWork` (173 stmts incl. `ecrecover` `STATICCALL` + keccak + `.forEach`, `0 → 3`) -/

private theorem scw_split0 :
    (escrowFn 27).body =
      [ .mstore (.literal 64) (.literal 128),
        .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty],
        .letVar "_verity_slice_tmp_4" (.calldataload (.literal 4)) ] ++
      (escrowFn 27).body.drop 3 := rfl

private theorem scw_split1 :
    (escrowFn 27).body.drop 3 =
      ((escrowFn 27).body.drop 3).take 16 ++ (escrowFn 27).body.drop 19 := rfl

private theorem scw_pre1_inert :
    isSolvencyInertList (((escrowFn 27).body.drop 3).take 16) = true ∧
    noEarlyExitList (((escrowFn 27).body.drop 3).take 16) = true ∧
    varUnmodifiedList "_verity_slice_tmp_4" (((escrowFn 27).body.drop 3).take 16) = true := by decide

private theorem scw_split2 :
    (escrowFn 27).body.drop 19 =
      [ .letVar "_verity_slice_tmp_10" (.eq (.bitAnd (.structMember "_tasks" (.localVar "_verity_slice_tmp_4") "client") (.literal addrMask)) (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_10") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_11" (.structMember "_tasks" (.localVar "_verity_slice_tmp_4") "state"),
        .ite (.lt (.localVar "_verity_slice_tmp_11") (.literal 9)) [] [.panicCode (.literal 33)],
        .letVar "_verity_slice_tmp_12" (.bitAnd (.localVar "_verity_slice_tmp_11") (.literal 255)),
        .letVar "_verity_slice_tmp_13" (.logicalNot (.eq (.localVar "_verity_slice_tmp_12") (.literal 0))),
        .ite (.localVar "_verity_slice_tmp_13") [.requireError (.literal 0) "InvalidStatus" []] [] ] ++
      (escrowFn 27).body.drop 26 := rfl

private theorem setWB_bindVar (s : DenoteState) (w : Verity.ContractState) (b : Env) (k : String) (v : Nat) :
    { setWB s w b with bindings := bindValue (setWB s w b).bindings k v } =
      setWB s w (bindValue b k v) := rfl

private theorem state_bindings_eq_setWB (s : DenoteState) (b : Env) :
    { s with bindings := b } = setWB s s.world b := rfl

private theorem state_wb_eq_setWB (s : DenoteState) (w : Verity.ContractState) (b : Env) :
    { s with world := w, bindings := b } = setWB s w b := rfl

private theorem step_ite_assign_lit {oracle : DenoteOracle} {s : DenoteState}
    {c : Expr} {out : String} {a b cv : Nat} {rest : List Stmt}
    (hc : evalExpr oracle escrowFields s c = some cv)
    (ha : a < 2 ^ 256) (hb : b < 2 ^ 256) :
    execStmtList oracle escrowFields s
      (.ite c [.assignVar out (.literal a)] [.assignVar out (.literal b)] :: rest) =
      execStmtList oracle escrowFields
        { s with bindings := bindValue s.bindings out (if cv ≠ 0 then a else b) } rest := by
  by_cases hcv : cv ≠ 0
  · have hbne : (cv != 0) = true := bne_iff_ne.mpr hcv
    rw [if_pos hcv]
    conv_lhs => rw [execStmtList]; simp only [execStmt, hc, hbne, ↓reduceIte]
    conv_lhs => rw [execStmtList]; simp only [execStmt, evalExpr, wordNormalize_lt a ha]
    rfl
  · have hcv0 : cv = 0 := Classical.not_not.mp hcv
    rw [if_neg hcv]
    conv_lhs => rw [execStmtList]; simp only [execStmt, hc, hcv0, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte]
    conv_lhs => rw [execStmtList]; simp only [execStmt, evalExpr, wordNormalize_lt b hb]
    rfl

private theorem step_ite_empty_then_assign {oracle : DenoteOracle} {s : DenoteState}
    {c e : Expr} {out : String} {cv ev : Nat} {rest : List Stmt}
    (hc : evalExpr oracle escrowFields s c = some cv)
    (he : cv = 0 → evalExpr oracle escrowFields s e = some ev) :
    execStmtList oracle escrowFields s (.ite c [] [.assignVar out e] :: rest) =
      execStmtList oracle escrowFields
        (if cv ≠ 0 then s else { s with bindings := bindValue s.bindings out ev }) rest := by
  by_cases hcv : cv ≠ 0
  · have hbne : (cv != 0) = true := bne_iff_ne.mpr hcv
    rw [if_pos hcv]
    conv_lhs => rw [execStmtList]; simp only [execStmt, hc, hbne, ↓reduceIte]
    rfl
  · have hcv0 : cv = 0 := Classical.not_not.mp hcv
    rw [if_neg hcv]
    conv_lhs => rw [execStmtList]; simp only [execStmt, hc, hcv0, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte]
    conv_lhs => rw [execStmtList]; simp only [execStmt, he hcv0]
    rfl

set_option maxRecDepth 4096 in
private theorem scw_drop161 :
    (escrowFn 27).body.drop 161 =
      .setStructMember "_tasks" (.localVar "_verity_slice_tmp_4") "state" (.literal 3) ::
      (escrowFn 27).body.drop 162 := rfl

private theorem scw_split3 :
    (escrowFn 27).body.drop 26 =
      ((escrowFn 27).body.drop 26).take 135 ++
      (.setStructMember "_tasks" (.localVar "_verity_slice_tmp_4") "state" (.literal 3) :: (escrowFn 27).body.drop 162) := by
  rw [← scw_drop161]
  simpa [List.drop_drop] using (List.take_append_drop 135 ((escrowFn 27).body.drop 26)).symm

private theorem list_take_split {α : Type} (xs : List α) (m n : Nat) :
    xs.take (m + n) = xs.take m ++ (xs.drop m).take n := by
  have h1 := List.take_append_drop m (xs.take (m + n))
  rw [List.take_take, Nat.min_eq_left (Nat.le_add_right m n), List.drop_take] at h1
  simpa [Nat.add_sub_cancel_left] using h1.symm

private theorem scw_mid_split :
    ((escrowFn 27).body.drop 26).take 135 =
      ((escrowFn 27).body.drop 26).take 35 ++
      (((escrowFn 27).body.drop 61).take 35 ++
      (((escrowFn 27).body.drop 96).take 35 ++
       ((escrowFn 27).body.drop 131).take 30)) := by
  have h1 := list_take_split ((escrowFn 27).body.drop 26) 35 100
  have h2 := list_take_split ((escrowFn 27).body.drop 61) 35 65
  have h3 := list_take_split ((escrowFn 27).body.drop 96) 35 30
  simp only [List.drop_drop] at h1 h2 h3
  rw [h1, h2, h3]

private theorem scw_mid_c1 :
    isSolvencyInertList (((escrowFn 27).body.drop 26).take 35) = true ∧
    noEarlyExitList (((escrowFn 27).body.drop 26).take 35) = true ∧
    varUnmodifiedList "_verity_slice_tmp_4" (((escrowFn 27).body.drop 26).take 35) = true := by decide

set_option maxRecDepth 8192 in
private theorem scw_mid_c2 :
    isSolvencyInertList (((escrowFn 27).body.drop 61).take 35) = true ∧
    noEarlyExitList (((escrowFn 27).body.drop 61).take 35) = true ∧
    varUnmodifiedList "_verity_slice_tmp_4" (((escrowFn 27).body.drop 61).take 35) = true := by decide

set_option maxRecDepth 8192 in
private theorem scw_mid_c3 :
    isSolvencyInertList (((escrowFn 27).body.drop 96).take 35) = true ∧
    noEarlyExitList (((escrowFn 27).body.drop 96).take 35) = true ∧
    varUnmodifiedList "_verity_slice_tmp_4" (((escrowFn 27).body.drop 96).take 35) = true := by decide

private theorem scw_mid_c4 :
    isSolvencyInertList (((escrowFn 27).body.drop 131).take 30) = true ∧
    noEarlyExitList (((escrowFn 27).body.drop 131).take 30) = true ∧
    varUnmodifiedList "_verity_slice_tmp_4" (((escrowFn 27).body.drop 131).take 30) = true := by decide

private theorem scw_mid_inert :
    isSolvencyInertList (((escrowFn 27).body.drop 26).take 135) = true ∧
    noEarlyExitList (((escrowFn 27).body.drop 26).take 135) = true ∧
    varUnmodifiedList "_verity_slice_tmp_4" (((escrowFn 27).body.drop 26).take 135) = true := by
  rw [scw_mid_split]
  simp only [isSolvencyInertList_append, noEarlyExitList_append, varUnmodifiedList_append,
    scw_mid_c1.1, scw_mid_c1.2.1, scw_mid_c1.2.2,
    scw_mid_c2.1, scw_mid_c2.2.1, scw_mid_c2.2.2,
    scw_mid_c3.1, scw_mid_c3.2.1, scw_mid_c3.2.2,
    scw_mid_c4.1, scw_mid_c4.2.1, scw_mid_c4.2.2, Bool.and_self, and_self]

private theorem scw_tail_inert :
    isSolvencyInertList ((escrowFn 27).body.drop 162) = true := by decide

/-- Unified `submitCommittedWork` kernel across the full 173-statement body (including
    ECDSA `ecrecover` `STATICCALL`, keccak256 digest & commit verification, and `.forEach`
    calldata-to-memory signature copy): proves `tid = calldataload 4 < 2^64`, `client ≠ 0`,
    `state: 0 → 3` (`Verified`), and zero drift on all other solvency fields. -/
private theorem submitCommittedWork_core_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (initWorld : Verity.ContractState) (s : DenoteState) (result : FrameResult)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s (escrowFn 27).body) = .ok result)
    (hsuc : result.success = true) :
    let tid := calldataloadWord s.selector s.world.calldata 4
    tid < 2 ^ 64 ∧
    taskClient oracle s.world tid ≠ 0 ∧
    taskState oracle s.world tid = 0 ∧
    taskState oracle result.world tid = 3 ∧
    (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle result.world id = taskState oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskClient oracle result.world id = taskClient oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskEscrow oracle result.world id = taskEscrow oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskBond oracle result.world id = taskBond oracle s.world id) ∧
    (∀ a, a < 2 ^ 160 → withdrawableVal oracle result.world a = withdrawableVal oracle s.world a) ∧
    nextTaskIdVal result.world = nextTaskIdVal s.world ∧
    result.world.selfBalance = s.world.selfBalance := by
  intro tid
  rw [scw_split0] at hexec
  simp only [List.cons_append, List.nil_append] at hexec
  -- Step 1: mstore 64 128
  let w0 := s.world.writePhysicalMemoryValue 64 (Uint256.ofNat 128)
  let s0 := { s with world := w0 }
  have hm0 : execStmtList oracle escrowFields s
      (.mstore (.literal 64) (.literal 128) ::
        .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty] ::
        .letVar "_verity_slice_tmp_4" (.calldataload (.literal 4)) :: (escrowFn 27).body.drop 3) =
      execStmtList oracle escrowFields s0
        (.ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty] ::
         .letVar "_verity_slice_tmp_4" (.calldataload (.literal 4)) :: (escrowFn 27).body.drop 3) := by
    simp only [execStmtList, execStmt, evalExpr, wordNormalize_lt 64 (by decide),
      wordNormalize_lt 128 (by decide), s0, w0]
  rw [hm0] at hexec
  have hnr := nonReverting_of_finishFrame_success hexec hsuc
  -- Step 2: ABI guard calldataload 4 < 2^64 + letVar "_verity_slice_tmp_4"
  obtain ⟨htid_lt, hs_abi⟩ := step_u64_abi_guard hnr
  rw [hs_abi] at hexec hnr
  have htid_eq : calldataloadWord s0.selector s0.world.calldata 4 = tid := rfl
  rw [htid_eq] at htid_lt
  have hv4 : evalExpr oracle escrowFields s0 (.calldataload (.literal 4)) = some tid := by
    rw [evalExpr_calldataload (evalExpr_literal _ _ _ _), wordNormalize_lt 4 (by decide)]; rfl
  rw [step_letVar hv4] at hexec hnr
  -- Step 3: Skip 16-stmt ABI prelude via reflection
  rw [scw_split1] at hexec hnr
  obtain ⟨sPre, hpre_eq, hpre_sol, _, hpre_var⟩ := step_inert_prefix hcol
    scw_pre1_inert.1 scw_pre1_inert.2.1 hnr
  rw [hpre_eq] at hexec hnr
  have htid_pre : lookupValue sPre.bindings "_verity_slice_tmp_4" = tid := by
    rw [hpre_var "_verity_slice_tmp_4" scw_pre1_inert.2.2, lookup_bind_same']
  -- Step 4: client ≠ 0 ∧ state == 0
  rw [scw_split2] at hexec hnr
  simp only [List.cons_append, List.nil_append] at hexec hnr
  obtain ⟨hc_ne0_pre, hst0_pre, b2, hb2_other, hs2⟩ := step_task_exists_and_state_eq
    (tidExpr := .localVar "_verity_slice_tmp_4") (tid := tid) (expectedState := 0) (by decide)
    (by simp only [evalExpr_localVar, htid_pre])
    (fun x => by simp only [evalExpr_localVar]; rw [lookup_bind_other' _ _ _ _ (by simp), htid_pre]) hnr
  rw [hs2] at hexec hnr
  have htid2 : lookupValue b2 "_verity_slice_tmp_4" = tid := by
    rw [hb2_other "_verity_slice_tmp_4" (by simp) (by simp) (by simp) (by simp), htid_pre]
  -- Step 5: Skip 135-stmt ecrecover STATICCALL + keccak + .forEach + payout middle via reflection!
  rw [scw_split3] at hexec hnr
  obtain ⟨sMid, hmid_eq, hmid_sol, _, hmid_var⟩ := step_inert_prefix hcol
    scw_mid_inert.1 scw_mid_inert.2.1 hnr
  rw [hmid_eq] at hexec
  have htid_mid : lookupValue sMid.bindings "_verity_slice_tmp_4" = tid := by
    rw [hmid_var "_verity_slice_tmp_4" scw_mid_inert.2.2, htid2]
  -- Step 6: state := 3 + inert 3-event tail!
  obtain ⟨hfin_st, hfin_ost, hfin_cli, hfin_esc, hfin_bond, hfin_w, hfin_nxt, hfin_bal⟩ :=
    finishFrame_setTaskState_then_inert hcol htid_lt (by decide)
      (show evalExpr oracle escrowFields sMid (.localVar "_verity_slice_tmp_4") = some tid by
        simp only [evalExpr_localVar, htid_mid])
      scw_tail_inert hexec hsuc
  have hsol0 : SolvencyStateEq oracle s.world s0.world :=
    SolvencyStateEq.of_storage_eq rfl (fun _ => rfl)
  have hsol_all : SolvencyStateEq oracle s.world sMid.world :=
    (hsol0.trans hpre_sol).trans hmid_sol
  have hsol_pre : SolvencyStateEq oracle s.world sPre.world := hsol0.trans hpre_sol
  refine ⟨htid_lt,
    by rw [hsol_pre.client_eq tid htid_lt]; exact hc_ne0_pre,
    by rw [hsol_pre.state_eq tid htid_lt]; exact hst0_pre,
    hfin_st,
    fun id hid hne => (hfin_ost id hid hne).trans (hsol_all.state_eq id hid).symm,
    fun id hid => (hfin_cli id hid).trans (hsol_all.client_eq id hid).symm,
    fun id hid => (hfin_esc id hid).trans (hsol_all.escrow_eq id hid).symm,
    fun id hid => (hfin_bond id hid).trans (hsol_all.bond_eq id hid).symm,
    fun a ha => (hfin_w a ha).trans (hsol_all.withdrawable_eq a ha).symm,
    hfin_nxt.trans hsol_all.nextTaskId_eq.symm,
    hfin_bal.trans hsol_all.selfBalance_eq.symm⟩

/-- `submitCommittedWork` real `executeBody` theorem (with full `ecrecover` `STATICCALL` +
    keccak256 + `.forEach` memory copy semantics): requires existing `Open (0)` task and
    transitions `state: 0 → 3` (`Verified`) with zero ETH/withdrawable/escrow/bond drift. -/
theorem submitCommittedWork_success_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 27).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hsuc : result.success = true) :
    let tid := calldataloadWord before.selector before.calldata 4
    tid < 2 ^ 64 ∧
    taskClient oracle before tid ≠ 0 ∧
    taskState oracle before tid = 0 ∧
    taskState oracle result.world tid = 3 ∧
    (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle result.world id = taskState oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskClient oracle result.world id = taskClient oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskEscrow oracle result.world id = taskEscrow oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskBond oracle result.world id = taskBond oracle before id) ∧
    (∀ a, a < 2 ^ 160 → withdrawableVal oracle result.world a = withdrawableVal oracle before a) ∧
    nextTaskIdVal result.world = nextTaskIdVal before ∧
    result.world.selfBalance = before.selfBalance :=
  submitCommittedWork_core_spec oracle hcol (beginTransaction before)
    (initDenoteState (beginTransaction before) bindings byteCalls immutables) result hexec hsuc

/-! ### Section 6.6: `verifyTaskAttested` (151 stmts incl. `ecrecover` `STATICCALL`, 3 Branches!) -/

private def iteThen : Stmt → List Stmt | .ite _ t _ => t | _ => []

private theorem vta_split0 :
    (escrowFn 30).body =
      [ .mstore (.literal 64) (.literal 128),
        .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty],
        .letVar "_verity_slice_tmp_4" (.calldataload (.literal 4)) ] ++
      (escrowFn 30).body.drop 3 := rfl

private theorem vta_split1 :
    (escrowFn 30).body.drop 3 =
      ((escrowFn 30).body.drop 3).take 13 ++ (escrowFn 30).body.drop 16 := rfl

private theorem vta_pre1_inert :
    isSolvencyInertList (((escrowFn 30).body.drop 3).take 13) = true ∧
    noEarlyExitList (((escrowFn 30).body.drop 3).take 13) = true ∧
    varUnmodifiedList "_verity_slice_tmp_4" (((escrowFn 30).body.drop 3).take 13) = true := by decide

private theorem vta_split2 :
    (escrowFn 30).body.drop 16 =
      [ .letVar "_verity_slice_tmp_7" (.eq (.bitAnd (.structMember "_tasks" (.localVar "_verity_slice_tmp_4") "client") (.literal addrMask)) (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_7") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_8" (.logicalNot (.logicalNot (.structMember "_tasks" (.localVar "_verity_slice_tmp_4") "requiresApproval"))),
        .letVar "_verity_slice_tmp_9" (.literal 0),
        .ite (.localVar "_verity_slice_tmp_8") [.assignVar "_verity_slice_tmp_9" (.literal 7)] [.assignVar "_verity_slice_tmp_9" (.literal 2)],
        .letVar "required" (.localVar "_verity_slice_tmp_9"),
        .letVar "_verity_slice_tmp_10" (.structMember "_tasks" (.localVar "_verity_slice_tmp_4") "state"),
        .ite (.lt (.localVar "_verity_slice_tmp_10") (.literal 9)) [] [.panicCode (.literal 33)],
        .letVar "_verity_slice_tmp_11" (.bitAnd (.localVar "_verity_slice_tmp_10") (.literal 255)),
        .letVar "_verity_slice_tmp_12" (.bitAnd (.localVar "required") (.literal 255)),
        .letVar "_verity_slice_tmp_13" (.logicalNot (.eq (.localVar "_verity_slice_tmp_11") (.localVar "_verity_slice_tmp_12"))),
        .ite (.localVar "_verity_slice_tmp_13") [.requireError (.literal 0) "InvalidStatus" []] [] ] ++
      (escrowFn 30).body.drop 28 := rfl

private theorem vta_split3 :
    (escrowFn 30).body.drop 28 =
      ((escrowFn 30).body.drop 28).take 84 ++ (escrowFn 30).body.drop 112 := by
  simpa [List.drop_drop] using (List.take_append_drop 84 ((escrowFn 30).body.drop 28)).symm

private theorem vta_mid1_split :
    ((escrowFn 30).body.drop 28).take 84 =
      ((escrowFn 30).body.drop 28).take 28 ++
      (((escrowFn 30).body.drop 56).take 28 ++
       ((escrowFn 30).body.drop 84).take 28) := by
  have h1 := list_take_split ((escrowFn 30).body.drop 28) 28 56
  have h2 := list_take_split ((escrowFn 30).body.drop 56) 28 28
  simp only [List.drop_drop] at h1 h2
  rw [h1, h2]

private theorem vta_mid1_c1 :
    isSolvencyInertList (((escrowFn 30).body.drop 28).take 28) = true ∧
    noEarlyExitList (((escrowFn 30).body.drop 28).take 28) = true ∧
    varUnmodifiedList "_verity_slice_tmp_4" (((escrowFn 30).body.drop 28).take 28) = true := by decide

set_option maxRecDepth 8192 in
private theorem vta_mid1_c2 :
    isSolvencyInertList (((escrowFn 30).body.drop 56).take 28) = true ∧
    noEarlyExitList (((escrowFn 30).body.drop 56).take 28) = true ∧
    varUnmodifiedList "_verity_slice_tmp_4" (((escrowFn 30).body.drop 56).take 28) = true := by decide

private theorem vta_mid1_c3 :
    isSolvencyInertList (((escrowFn 30).body.drop 84).take 28) = true ∧
    noEarlyExitList (((escrowFn 30).body.drop 84).take 28) = true ∧
    varUnmodifiedList "_verity_slice_tmp_4" (((escrowFn 30).body.drop 84).take 28) = true := by decide

private theorem vta_mid1_inert :
    isSolvencyInertList (((escrowFn 30).body.drop 28).take 84) = true ∧
    noEarlyExitList (((escrowFn 30).body.drop 28).take 84) = true ∧
    varUnmodifiedList "_verity_slice_tmp_4" (((escrowFn 30).body.drop 28).take 84) = true := by
  rw [vta_mid1_split]
  simp only [isSolvencyInertList_append, noEarlyExitList_append, varUnmodifiedList_append,
    vta_mid1_c1.1, vta_mid1_c1.2.1, vta_mid1_c1.2.2,
    vta_mid1_c2.1, vta_mid1_c2.2.1, vta_mid1_c2.2.2,
    vta_mid1_c3.1, vta_mid1_c3.2.1, vta_mid1_c3.2.2, Bool.and_self, and_self]

set_option maxRecDepth 4096 in
private def vtaBranchA : List Stmt := iteThen ((escrowFn 30).body[112]'(by decide))
set_option maxRecDepth 4096 in
private def vtaBranchB : List Stmt := iteThen ((escrowFn 30).body[136]'(by decide))

private theorem vta_split_iteA :
    (escrowFn 30).body.drop 112 =
      .ite (.localVar "_verity_slice_tmp_81") (vtaBranchA.dropLast ++ [.stop]) [] ::
      (escrowFn 30).body.drop 113 := rfl

private theorem vta_branchA_split :
    vtaBranchA.dropLast ++ [.stop] =
      vtaBranchA.take 9 ++
      (.setStructMember "_tasks" (.localVar "_verity_slice_tmp_4") "state" (.literal 0) :: vtaBranchA.drop 10) := rfl

private theorem vta_branchA_inert :
    isSolvencyInertList (vtaBranchA.take 9) = true ∧
    noEarlyExitList (vtaBranchA.take 9) = true ∧
    varUnmodifiedList "_verity_slice_tmp_4" (vtaBranchA.take 9) = true ∧
    isSolvencyInertList (vtaBranchA.drop 10) = true := by decide

set_option maxRecDepth 4096 in
private theorem vta_split_afterA :
    (escrowFn 30).body.drop 113 =
      .letVar "escrow" (.structMember "_tasks" (.localVar "_verity_slice_tmp_4") "escrowWei") ::
      .letVar "client" (.structMember "_tasks" (.localVar "_verity_slice_tmp_4") "client") ::
      (((escrowFn 30).body.drop 115).take 21 ++
       (.ite (.localVar "_verity_slice_tmp_124") (vtaBranchB.dropLast ++ [.stop]) [] ::
        (((escrowFn 30).body.drop 137).take 7 ++
         (.setStructMember "_tasks" (.localVar "_verity_slice_tmp_4") "state" (.literal 3) ::
          (escrowFn 30).body.drop 145)))) := rfl

private theorem vta_mid2_inert :
    isSolvencyInertList (((escrowFn 30).body.drop 115).take 21) = true ∧
    noEarlyExitList (((escrowFn 30).body.drop 115).take 21) = true ∧
    varUnmodifiedList "_verity_slice_tmp_4" (((escrowFn 30).body.drop 115).take 21) = true ∧
    varUnmodifiedList "escrow" (((escrowFn 30).body.drop 115).take 21) = true ∧
    varUnmodifiedList "client" (((escrowFn 30).body.drop 115).take 21) = true := by decide

private theorem vta_branchB_split :
    vtaBranchB.dropLast ++ [.stop] =
      [vtaBranchB[0]'(by decide)] ++
      (.setStructMember "_tasks" (.localVar "_verity_slice_tmp_4") "state" (.literal 4) ::
       .letVar "_verity_slice_tmp_125" (.bitAnd (.localVar "escrow") (.literal u128Mask)) ::
       .letVar "_verity_slice_tmp_127" (.localVar "_verity_slice_tmp_125") ::
       .letVar "_verity_slice_tmp_126" (.bitAnd (.localVar "client") (.literal addrMask)) ::
       .letVar "_verity_slice_tmp_128" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_126") "__solidity_value") ::
       .letVar "_verity_slice_tmp_129" (.literal 0) ::
       .ite (.lt (.add (.localVar "_verity_slice_tmp_128") (.localVar "_verity_slice_tmp_127")) (.localVar "_verity_slice_tmp_128"))
         [.panic .arithmeticOverflow]
         [.assignVar "_verity_slice_tmp_129" (.add (.localVar "_verity_slice_tmp_128") (.localVar "_verity_slice_tmp_127"))] ::
       .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_126") "__solidity_value" (.localVar "_verity_slice_tmp_129") ::
       vtaBranchB.drop 9) := rfl

private theorem vta_branchB_inert :
    isSolvencyInertList [vtaBranchB[0]'(by decide)] = true ∧
    noEarlyExitList [vtaBranchB[0]'(by decide)] = true ∧
    varUnmodifiedList "_verity_slice_tmp_4" [vtaBranchB[0]'(by decide)] = true ∧
    varUnmodifiedList "escrow" [vtaBranchB[0]'(by decide)] = true ∧
    varUnmodifiedList "client" [vtaBranchB[0]'(by decide)] = true ∧
    isSolvencyInertList (vtaBranchB.drop 9) = true := by decide

private theorem vta_branchC_inert :
    isSolvencyInertList (((escrowFn 30).body.drop 137).take 7) = true ∧
    noEarlyExitList (((escrowFn 30).body.drop 137).take 7) = true ∧
    varUnmodifiedList "_verity_slice_tmp_4" (((escrowFn 30).body.drop 137).take 7) = true ∧
    isSolvencyInertList ((escrowFn 30).body.drop 145) = true := by decide

/-- Unified `verifyTaskAttested` kernel across the full 151-statement body (including
    `ecrecover` `STATICCALL`, keccak256, `.forEach`, and all 3 settlement branches):
    - Requires existing task in `Submitted (2)` (if `requiresApproval == 0`) or `Approved (7)` (if `≠ 0`).
    - On success, executes exactly one of:
      1. **Reopen on zero score:** `state → 0` (`Open`), zero ETH/withdrawable drift;
      2. **Zero-payout immediate finalization:** `state → 4` (`Finalized`), `withdrawable[client] += escrow` (exact conservation via `CreditsApplied`);
      3. **Normal verified:** `state → 3` (`Verified`), zero ETH/withdrawable drift. -/
private theorem verifyTaskAttested_core_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (initWorld : Verity.ContractState) (s : DenoteState) (result : FrameResult)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s (escrowFn 30).body) = .ok result)
    (hsuc : result.success = true) :
    let tid := calldataloadWord s.selector s.world.calldata 4
    let client := taskClient oracle s.world tid
    let escrow := taskEscrow oracle s.world tid
    tid < 2 ^ 64 ∧
    client ≠ 0 ∧
    (taskState oracle s.world tid = 2 ∨ taskState oracle s.world tid = 7) ∧
    ( ( (taskState oracle result.world tid = 0 ∨ taskState oracle result.world tid = 3) ∧
        (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle result.world id = taskState oracle s.world id) ∧
        (∀ id, id < 2 ^ 64 → taskClient oracle result.world id = taskClient oracle s.world id) ∧
        (∀ id, id < 2 ^ 64 → taskEscrow oracle result.world id = taskEscrow oracle s.world id) ∧
        (∀ id, id < 2 ^ 64 → taskBond oracle result.world id = taskBond oracle s.world id) ∧
        (∀ a, a < 2 ^ 160 → withdrawableVal oracle result.world a = withdrawableVal oracle s.world a) ∧
        nextTaskIdVal result.world = nextTaskIdVal s.world ∧
        result.world.selfBalance = s.world.selfBalance ) ∨
      ( taskState oracle result.world tid = 4 ∧
        (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle result.world id = taskState oracle s.world id) ∧
        (∀ id, id < 2 ^ 64 → taskClient oracle result.world id = taskClient oracle s.world id) ∧
        (∀ id, id < 2 ^ 64 → taskEscrow oracle result.world id = taskEscrow oracle s.world id) ∧
        (∀ id, id < 2 ^ 64 → taskBond oracle result.world id = taskBond oracle s.world id) ∧
        withdrawableVal oracle s.world client + escrow < 2 ^ 256 ∧
        withdrawableVal oracle result.world client = withdrawableVal oracle s.world client + escrow ∧
        (∀ a, a < 2 ^ 160 → a ≠ client → withdrawableVal oracle result.world a = withdrawableVal oracle s.world a) ∧
        nextTaskIdVal result.world = nextTaskIdVal s.world ∧
        result.world.selfBalance = s.world.selfBalance ) ) := by
  intro tid client escrow
  rw [vta_split0] at hexec
  simp only [List.cons_append, List.nil_append] at hexec
  let w0 := s.world.writePhysicalMemoryValue 64 (Uint256.ofNat 128)
  let s0 := { s with world := w0 }
  have hm0 : execStmtList oracle escrowFields s
      (.mstore (.literal 64) (.literal 128) ::
        .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty] ::
        .letVar "_verity_slice_tmp_4" (.calldataload (.literal 4)) :: (escrowFn 30).body.drop 3) =
      execStmtList oracle escrowFields s0
        (.ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty] ::
         .letVar "_verity_slice_tmp_4" (.calldataload (.literal 4)) :: (escrowFn 30).body.drop 3) := by
    simp only [execStmtList, execStmt, evalExpr, wordNormalize_lt 64 (by decide),
      wordNormalize_lt 128 (by decide), s0, w0]
  rw [hm0] at hexec
  have hnr := nonReverting_of_finishFrame_success hexec hsuc
  obtain ⟨htid_lt, hs_abi⟩ := step_u64_abi_guard hnr
  rw [hs_abi] at hexec hnr
  have htid_eq : calldataloadWord s0.selector s0.world.calldata 4 = tid := rfl
  rw [htid_eq] at htid_lt
  have hv4 : evalExpr oracle escrowFields s0 (.calldataload (.literal 4)) = some tid := by
    rw [evalExpr_calldataload (evalExpr_literal _ _ _ _), wordNormalize_lt 4 (by decide)]; rfl
  rw [step_letVar hv4] at hexec hnr
  rw [vta_split1] at hexec hnr
  obtain ⟨sPre, hpre_eq, hpre_sol, _, hpre_var⟩ := step_inert_prefix hcol
    vta_pre1_inert.1 vta_pre1_inert.2.1 hnr
  rw [hpre_eq] at hexec hnr
  have htid_pre : lookupValue sPre.bindings "_verity_slice_tmp_4" = tid := by
    rw [hpre_var "_verity_slice_tmp_4" vta_pre1_inert.2.2, lookup_bind_same']
  have hsol0 : SolvencyStateEq oracle s.world s0.world := SolvencyStateEq.of_storage_eq rfl (fun _ => rfl)
  have hsol_pre : SolvencyStateEq oracle s.world sPre.world := hsol0.trans hpre_sol
  -- Guard block: client ≠ 0 ∧ state ∈ {2, 7}
  rw [vta_split2] at hexec hnr
  simp only [List.cons_append, List.nil_append] at hexec hnr
  have hcm_pre : (Uint256.and (Uint256.ofNat (taskClient oracle sPre.world tid)) (Uint256.ofNat addrMask)).val =
      taskClient oracle sPre.world tid := bitAnd_addrMask_eq (taskClient_lt oracle sPre.world tid)
  have hev7 : evalExpr oracle escrowFields sPre
      (.eq (.bitAnd (.structMember "_tasks" (.localVar "_verity_slice_tmp_4") "client") (.literal addrMask)) (.literal 0)) =
      some (boolWord (decide (taskClient oracle sPre.world tid = 0))) := by
    rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_structMember_tasks_client oracle sPre _ tid
      (by simp only [evalExpr_localVar, htid_pre])) (evalExpr_literal _ _ _ _)) (evalExpr_literal _ _ _ _),
      wordNormalize_lt addrMask (by decide), wordNormalize_lt 0 (by decide), hcm_pre]
  rw [step_letVar hev7] at hexec hnr
  obtain ⟨hb7, hs7⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields _ (.localVar "_verity_slice_tmp_7") =
      some (boolWord (decide (taskClient oracle sPre.world tid = 0))) by
      simp only [evalExpr_localVar, lookup_bind_same']) hnr
  have hc_ne0_pre : taskClient oracle sPre.world tid ≠ 0 := by intro h; simp [h, boolWord] at hb7
  have hc_ne0 : client ≠ 0 := by dsimp only [client]; rw [hsol_pre.client_eq tid htid_lt]; exact hc_ne0_pre
  rw [hs7] at hexec hnr
  let v7val := boolWord (decide (taskClient oracle sPre.world tid = 0))
  let sA1 := { sPre with bindings := bindValue sPre.bindings "_verity_slice_tmp_7" v7val }
  have htidA1 : lookupValue sA1.bindings "_verity_slice_tmp_4" = tid := by
    rw [lookup_bind_other' _ _ _ _ (by simp), htid_pre]
  let vReqBool := boolWord (decide (boolWord (decide (taskRequiresApproval oracle sPre.world tid = 0)) = 0))
  have hev8 : evalExpr oracle escrowFields sA1
      (.logicalNot (.logicalNot (.structMember "_tasks" (.localVar "_verity_slice_tmp_4") "requiresApproval"))) =
      some vReqBool := by
    rw [evalExpr_logicalNot (evalExpr_logicalNot (evalExpr_structMember_tasks_requiresApproval oracle sA1 _ tid
      (by simp only [evalExpr_localVar, htidA1])))]
  rw [step_letVar hev8] at hexec hnr
  let sA2 := { sA1 with bindings := bindValue sA1.bindings "_verity_slice_tmp_8" vReqBool }
  rw [step_letVar (show evalExpr oracle escrowFields sA2 (.literal 0) = some 0 by rfl)] at hexec hnr
  let sA3 := { sA2 with bindings := bindValue sA2.bindings "_verity_slice_tmp_9" 0 }
  let reqSt := if vReqBool ≠ 0 then 7 else 2
  have hv8 : evalExpr oracle escrowFields sA3 (.localVar "_verity_slice_tmp_8") = some vReqBool := by
    simp only [evalExpr_localVar, sA3, sA2]
    rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_same']
  rw [step_ite_assign_lit hv8 (by decide) (by decide)] at hexec hnr
  let sA4 := { sA3 with bindings := bindValue sA3.bindings "_verity_slice_tmp_9" reqSt }
  rw [step_letVar (show evalExpr oracle escrowFields sA4 (.localVar "_verity_slice_tmp_9") = some reqSt by
    simp only [evalExpr_localVar, sA4, lookup_bind_same'])] at hexec hnr
  let sA5 := { sA4 with bindings := bindValue sA4.bindings "required" reqSt }
  have htidA5 : lookupValue sA5.bindings "_verity_slice_tmp_4" = tid := by
    dsimp only [sA5, sA4, sA3, sA2]
    rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp),
        lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), htidA1]
  rw [step_letVar (evalExpr_structMember_tasks_state oracle sA5 _ tid
    (by simp only [evalExpr_localVar, htidA5]))] at hexec hnr
  let sA6 := { sA5 with bindings := bindValue sA5.bindings "_verity_slice_tmp_10" (taskState oracle sPre.world tid) }
  obtain ⟨_, hs_lt9⟩ := step_ite_panicCode
    (evalExpr_lt (evalExpr_localVar oracle escrowFields sA6 "_verity_slice_tmp_10")
      (evalExpr_literal oracle escrowFields sA6 9)) hnr
  rw [hs_lt9] at hexec hnr
  have hsm_pre : (Uint256.and (Uint256.ofNat (taskState oracle sPre.world tid)) (Uint256.ofNat 255)).val =
      taskState oracle sPre.world tid := bitAnd_u8Mask_eq (taskState_lt oracle sPre.world tid)
  have hrm_pre : (Uint256.and (Uint256.ofNat reqSt) (Uint256.ofNat 255)).val = reqSt :=
    bitAnd_u8Mask_eq (by dsimp only [reqSt]; split <;> decide)
  rw [step_letVar (show evalExpr oracle escrowFields sA6 (.bitAnd (.localVar "_verity_slice_tmp_10") (.literal 255)) =
    some (taskState oracle sPre.world tid) by
    rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
      wordNormalize_lt 255 (by decide), show lookupValue sA6.bindings "_verity_slice_tmp_10" = _ from lookup_bind_same' _ _ _, hsm_pre])] at hexec hnr
  let sA7 := { sA6 with bindings := bindValue sA6.bindings "_verity_slice_tmp_11" (taskState oracle sPre.world tid) }
  rw [step_letVar (show evalExpr oracle escrowFields sA7 (.bitAnd (.localVar "required") (.literal 255)) =
    some reqSt by
    rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
      wordNormalize_lt 255 (by decide),
      show lookupValue sA7.bindings "required" = reqSt by
        dsimp only [sA7, sA6, sA5]
        rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), lookup_bind_same'], hrm_pre])] at hexec hnr
  let sA8 := { sA7 with bindings := bindValue sA7.bindings "_verity_slice_tmp_12" reqSt }
  rw [step_letVar (show evalExpr oracle escrowFields sA8
    (.logicalNot (.eq (.localVar "_verity_slice_tmp_11") (.localVar "_verity_slice_tmp_12"))) =
    some (boolWord (decide (boolWord (decide (taskState oracle sPre.world tid = reqSt)) = 0))) by
    rw [evalExpr_logicalNot (evalExpr_eq (evalExpr_localVar _ _ _ _) (evalExpr_localVar _ _ _ _)),
      show lookupValue sA8.bindings "_verity_slice_tmp_11" = taskState oracle sPre.world tid by
        dsimp only [sA8, sA7]
        rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_same'],
      show lookupValue sA8.bindings "_verity_slice_tmp_12" = reqSt from lookup_bind_same' _ _ _])] at hexec hnr
  obtain ⟨hb13, hs13⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields _ (.localVar "_verity_slice_tmp_13") =
      some (boolWord (decide (boolWord (decide (taskState oracle sPre.world tid = reqSt)) = 0))) by
      simp only [evalExpr_localVar, lookup_bind_same']) hnr
  have hst_eq_req : taskState oracle sPre.world tid = reqSt := by by_contra h; simp [h, boolWord] at hb13
  have hst_27 : taskState oracle s.world tid = 2 ∨ taskState oracle s.world tid = 7 := by
    rw [hsol_pre.state_eq tid htid_lt, hst_eq_req]
    dsimp only [reqSt]; split
    · exact Or.inr rfl
    · exact Or.inl rfl
  rw [hs13] at hexec hnr
  -- Skip 84-stmt ecrecover STATICCALL + keccak + .forEach + shouldReopenOnZero middle!
  rw [vta_split3] at hexec hnr
  obtain ⟨sM1, hm1_eq, hm1_sol, _, hm1_var⟩ := step_inert_prefix hcol
    vta_mid1_inert.1 vta_mid1_inert.2.1 hnr
  rw [hm1_eq] at hexec hnr
  have htid_m1 : lookupValue sM1.bindings "_verity_slice_tmp_4" = tid := by
    rw [hm1_var "_verity_slice_tmp_4" vta_mid1_inert.2.2]
    dsimp only [sA8, sA7, sA6]
    rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp),
        lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), htidA5]
  have hsol_m1 : SolvencyStateEq oracle s.world sM1.world := hsol_pre.trans hm1_sol
  -- Branch split A: ite _verity_slice_tmp_81 (reopen on zero score)
  rw [vta_split_iteA] at hexec hnr
  by_cases hbrA : lookupValue sM1.bindings "_verity_slice_tmp_81" ≠ 0
  · -- Branch A: Reopen (`state → 0`)
    rw [execStmtList_ite_stop_true (evalExpr_localVar oracle escrowFields sM1 "_verity_slice_tmp_81") hbrA] at hexec hnr
    rw [vta_branchA_split] at hexec hnr
    obtain ⟨sA_mid, ha_eq, ha_sol, _, ha_var⟩ := step_inert_prefix hcol
      vta_branchA_inert.1 vta_branchA_inert.2.1 hnr
    rw [ha_eq] at hexec
    have htid_a : lookupValue sA_mid.bindings "_verity_slice_tmp_4" = tid := by
      rw [ha_var "_verity_slice_tmp_4" vta_branchA_inert.2.2.1, htid_m1]
    obtain ⟨hfin_st, hfin_ost, hfin_cli, hfin_esc, hfin_bond, hfin_w, hfin_nxt, hfin_bal⟩ :=
      finishFrame_setTaskState_then_inert hcol htid_lt (by decide)
        (show evalExpr oracle escrowFields sA_mid (.localVar "_verity_slice_tmp_4") = some tid by
          simp only [evalExpr_localVar, htid_a])
        vta_branchA_inert.2.2.2 hexec hsuc
    have hsol_a : SolvencyStateEq oracle s.world sA_mid.world := hsol_m1.trans ha_sol
    refine ⟨htid_lt, hc_ne0, hst_27, Or.inl ⟨Or.inl hfin_st,
      fun id hid hne => (hfin_ost id hid hne).trans (hsol_a.state_eq id hid).symm,
      fun id hid => (hfin_cli id hid).trans (hsol_a.client_eq id hid).symm,
      fun id hid => (hfin_esc id hid).trans (hsol_a.escrow_eq id hid).symm,
      fun id hid => (hfin_bond id hid).trans (hsol_a.bond_eq id hid).symm,
      fun a ha => (hfin_w a ha).trans (hsol_a.withdrawable_eq a ha).symm,
      hfin_nxt.trans hsol_a.nextTaskId_eq.symm,
      hfin_bal.trans hsol_a.selfBalance_eq.symm⟩⟩
  · -- Not Branch A: read `escrow`, `client`, skip 21-stmt payout calculation
    have hbrA0 : lookupValue sM1.bindings "_verity_slice_tmp_81" = 0 := Classical.not_not.mp hbrA
    rw [execStmtList_ite_false (by simp only [evalExpr_localVar, hbrA0])] at hexec hnr
    rw [vta_split_afterA] at hexec hnr
    have hesc_m1 : taskEscrow oracle sM1.world tid = escrow := (hsol_m1.escrow_eq tid htid_lt).symm
    have hcli_m1 : taskClient oracle sM1.world tid = client := (hsol_m1.client_eq tid htid_lt).symm
    rw [step_letVar (by rw [evalExpr_structMember_tasks_escrowWei oracle sM1 _ tid
      (by simp only [evalExpr_localVar, htid_m1]), hesc_m1])] at hexec hnr
    let sB1 := { sM1 with bindings := bindValue sM1.bindings "escrow" escrow }
    have htid_b1 : lookupValue sB1.bindings "_verity_slice_tmp_4" = tid := by
      rw [lookup_bind_other' _ _ _ _ (by simp), htid_m1]
    rw [step_letVar (by rw [evalExpr_structMember_tasks_client oracle sB1 _ tid
      (by simp only [evalExpr_localVar, htid_b1]), hcli_m1])] at hexec hnr
    let sB2 := { sB1 with bindings := bindValue sB1.bindings "client" client }
    obtain ⟨sM2, hm2_eq, hm2_sol, _, hm2_var⟩ := step_inert_prefix hcol
      vta_mid2_inert.1 vta_mid2_inert.2.1 hnr
    rw [hm2_eq] at hexec hnr
    have htid_m2 : lookupValue sM2.bindings "_verity_slice_tmp_4" = tid := by
      rw [hm2_var "_verity_slice_tmp_4" vta_mid2_inert.2.2.1,
          lookup_bind_other' _ _ _ _ (by simp), htid_b1]
    have hesc_m2 : lookupValue sM2.bindings "escrow" = escrow := by
      rw [hm2_var "escrow" vta_mid2_inert.2.2.2.1,
          lookup_bind_other' _ _ _ _ (by simp), lookup_bind_same']
    have hcli_m2 : lookupValue sM2.bindings "client" = client := by
      rw [hm2_var "client" vta_mid2_inert.2.2.2.2, lookup_bind_same']
    have hsol_m2 : SolvencyStateEq oracle s.world sM2.world := hsol_m1.trans hm2_sol
    -- Branch split B: ite _verity_slice_tmp_124 (zero-payout immediate finalize vs verified)
    by_cases hbrB : lookupValue sM2.bindings "_verity_slice_tmp_124" ≠ 0
    · -- Branch B: Zero payout (`state → 4`, `withdrawable[client] += escrow`)
      rw [execStmtList_ite_stop_true (evalExpr_localVar oracle escrowFields sM2 "_verity_slice_tmp_124") hbrB] at hexec hnr
      rw [vta_branchB_split] at hexec hnr
      obtain ⟨sB_pre, hbp_eq, hbp_sol, _, hbp_var⟩ := step_inert_prefix hcol
        vta_branchB_inert.1 vta_branchB_inert.2.1 hnr
      rw [hbp_eq] at hexec hnr
      have htid_bp : lookupValue sB_pre.bindings "_verity_slice_tmp_4" = tid := by
        rw [hbp_var "_verity_slice_tmp_4" vta_branchB_inert.2.2.1, htid_m2]
      have hesc_bp : lookupValue sB_pre.bindings "escrow" = escrow := by
        rw [hbp_var "escrow" vta_branchB_inert.2.2.2.1, hesc_m2]
      have hcli_bp : lookupValue sB_pre.bindings "client" = client := by
        rw [hbp_var "client" vta_branchB_inert.2.2.2.2.1, hcli_m2]
      have hsol_bp : SolvencyStateEq oracle s.world sB_pre.world := hsol_m2.trans hbp_sol
      -- Set state := 4
      rw [step_setTaskState (show evalExpr oracle escrowFields sB_pre (.localVar "_verity_slice_tmp_4") = some tid by
            simp only [evalExpr_localVar, htid_bp])
          (by rw [evalExpr_literal, wordNormalize_lt 4 (by decide)])] at hexec hnr
      obtain ⟨w1, hw1_def⟩ : ∃ w1, w1 = sB_pre.world.modifyPhysicalSlots [taskSlot oracle tid 1]
          (fun current => Uint256.ofNat (packedWordWrite current.val 4 { offset := 160, width := 8 })) := ⟨_, rfl⟩
      rw [← hw1_def] at hexec hnr
      have hem : (Uint256.and (Uint256.ofNat escrow) (Uint256.ofNat u128Mask)).val = escrow :=
        bitAnd_u128Mask_eq (taskEscrow_lt oracle s.world tid)
      have hcm : (Uint256.and (Uint256.ofNat client) (Uint256.ofNat addrMask)).val = client :=
        bitAnd_addrMask_eq (taskClient_lt oracle s.world tid)
      rw [step_letVar (show evalExpr oracle escrowFields { sB_pre with world := w1 }
        (.bitAnd (.localVar "escrow") (.literal u128Mask)) = some escrow by
        rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
            wordNormalize_lt u128Mask (by decide), hesc_bp, hem])] at hexec hnr
      let bC1 := bindValue sB_pre.bindings "_verity_slice_tmp_125" escrow
      rw [step_letVar (show evalExpr oracle escrowFields { sB_pre with world := w1, bindings := bC1 }
        (.localVar "_verity_slice_tmp_125") = some escrow by
        simp only [evalExpr_localVar, bC1, lookup_bind_same'])] at hexec hnr
      let bC2 := bindValue bC1 "_verity_slice_tmp_127" escrow
      rw [state_wb_eq_setWB sB_pre w1 bC2] at hexec hnr
      have h127 : lookupValue bC2 "_verity_slice_tmp_127" = escrow := lookup_bind_same' _ _ _
      have hcli_c2 : lookupValue bC2 "client" = client := by
        rw [lookup_bind_other' bC1 "_verity_slice_tmp_127" "client" _ (by simp),
            lookup_bind_other' sB_pre.bindings "_verity_slice_tmp_125" "client" _ (by simp), hcli_bp]
      have hamt_lt : lookupValue bC2 "_verity_slice_tmp_127" < 2 ^ 256 := by
        rw [h127]; exact Nat.lt_trans (taskEscrow_lt oracle s.world tid) (Nat.pow_lt_pow_right (by decide) (by decide))
      obtain ⟨_, hsum_lt, bC3, _, hcred_eq⟩ := step_credit_block_wb
        (vAddr := "client") (vAmt := "_verity_slice_tmp_127")
        (vMask := "_verity_slice_tmp_126") (vCur := "_verity_slice_tmp_128")
        (vNew := "_verity_slice_tmp_129")
        (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) hamt_lt hnr
      have haddr_c2 : (Uint256.and (Uint256.ofNat (lookupValue bC2 "client")) (Uint256.ofNat addrMask)).val = client := by
        rw [hcli_c2, hcm]
      have hw1_with : withdrawableVal oracle w1 client = withdrawableVal oracle s.world client := by
        have hne : taskSlot oracle tid 1 ≠ withdrawableSlot oracle client :=
          (hcol.withdrawable_ne_task client tid 1 (by decide)).symm
        rw [hw1_def]
        simp only [withdrawableVal, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne]
        exact (hsol_bp.withdrawable_eq client (taskClient_lt oracle s.world tid)).symm
      rw [haddr_c2, h127, hw1_with] at hsum_lt hcred_eq
      rw [hcred_eq] at hexec
      obtain ⟨w2, hw2_def⟩ : ∃ w2, w2 = w1.writePhysicalSlots [withdrawableSlot oracle client]
          (Uint256.ofNat (withdrawableVal oracle s.world client + escrow)) := ⟨_, rfl⟩
      rw [← hw2_def] at hexec
      have htail : SolvencyStateEq oracle w2 result.world :=
        finishFrame_inert_solvency hcol vta_branchB_inert.2.2.2.2.2 hexec hsuc
      have hw2_bal : w2.selfBalance = s.world.selfBalance := by
        rw [hw2_def, hw1_def]; exact hsol_bp.selfBalance_eq.symm
      refine ⟨htid_lt, hc_ne0, hst_27, Or.inr ⟨?_, ?_, ?_, ?_, ?_, hsum_lt, ?_, ?_, ?_,
        htail.selfBalance_eq.symm.trans hw2_bal⟩⟩
      · have hne : withdrawableSlot oracle client ≠ taskSlot oracle tid 1 :=
          hcol.withdrawable_ne_task client tid 1 (by decide)
        have hlt4 : ∀ x, packedWordWrite x 4 { offset := 160, width := 8 } < 2 ^ 256 :=
          fun _ => (Uint256.or _ _).isLt
        rw [← htail.state_eq tid htid_lt, hw2_def]
        simp only [taskState, writePhysicalSlots_single_preserves_other _ _ _ _ hne]
        rw [hw1_def, modifyPhysicalSlots_single_same]
        simp only [Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
        rw [Nat.mod_eq_of_lt (hlt4 _),
            readPacked_packedWordWrite_same _ 4 { offset := 160, width := 8 } (by decide)]
        decide
      · intro id hid hne_id
        rw [← htail.state_eq id hid, hw2_def]
        have hne_w : withdrawableSlot oracle client ≠ taskSlot oracle id 1 :=
          hcol.withdrawable_ne_task client id 1 (by decide)
        have hne_t : taskSlot oracle tid 1 ≠ taskSlot oracle id 1 := by
          intro hEq
          have hmod := (hcol.task_inj tid id 1 1 (by decide) (by decide) hEq).1
          rw [Nat.mod_eq_of_lt htid_lt, Nat.mod_eq_of_lt hid] at hmod
          exact hne_id hmod.symm
        simp only [taskState, writePhysicalSlots_single_preserves_other _ _ _ _ hne_w]
        rw [hw1_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_t]
        exact (hsol_bp.state_eq id hid).symm
      · intro id hid
        rw [← htail.client_eq id hid, hw2_def]
        have hne_w : withdrawableSlot oracle client ≠ taskSlot oracle id 0 :=
          hcol.withdrawable_ne_task client id 0 (by decide)
        have hne_t : taskSlot oracle tid 1 ≠ taskSlot oracle id 0 := fun h =>
          (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid id 1 0 (by decide) (by decide) h).2
        simp only [taskClient, writePhysicalSlots_single_preserves_other _ _ _ _ hne_w]
        rw [hw1_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_t]
        exact (hsol_bp.client_eq id hid).symm
      · intro id hid
        rw [← htail.escrow_eq id hid, hw2_def]
        have hne_w : withdrawableSlot oracle client ≠ taskSlot oracle id 2 :=
          hcol.withdrawable_ne_task client id 2 (by decide)
        have hne_t : taskSlot oracle tid 1 ≠ taskSlot oracle id 2 := fun h =>
          (by decide : (1 : Nat) ≠ 2) (hcol.task_inj tid id 1 2 (by decide) (by decide) h).2
        simp only [taskEscrow, writePhysicalSlots_single_preserves_other _ _ _ _ hne_w]
        rw [hw1_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_t]
        exact (hsol_bp.escrow_eq id hid).symm
      · intro id hid
        rw [← htail.bond_eq id hid, hw2_def]
        have hne_w : withdrawableSlot oracle client ≠ taskSlot oracle id 11 :=
          hcol.withdrawable_ne_task client id 11 (by decide)
        have hne_t : taskSlot oracle tid 1 ≠ taskSlot oracle id 11 := fun h =>
          (by decide : (1 : Nat) ≠ 11) (hcol.task_inj tid id 1 11 (by decide) (by decide) h).2
        simp only [taskBond, writePhysicalSlots_single_preserves_other _ _ _ _ hne_w]
        rw [hw1_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_t]
        exact (hsol_bp.bond_eq id hid).symm
      · rw [← htail.withdrawable_eq client (taskClient_lt oracle s.world tid), hw2_def]
        simp only [withdrawableVal, writePhysicalSlots_single_same,
          Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
        exact Nat.mod_eq_of_lt hsum_lt
      · intro a ha hne_a
        rw [← htail.withdrawable_eq a ha, hw2_def]
        have hne_w : withdrawableSlot oracle client ≠ withdrawableSlot oracle a := by
          intro hEq
          have hmod := hcol.withdrawable_inj client a hEq
          rw [Nat.mod_eq_of_lt (taskClient_lt oracle s.world tid), Nat.mod_eq_of_lt ha] at hmod
          exact hne_a hmod.symm
        have hne_t : taskSlot oracle tid 1 ≠ withdrawableSlot oracle a :=
          (hcol.withdrawable_ne_task a tid 1 (by decide)).symm
        simp only [withdrawableVal, writePhysicalSlots_single_preserves_other _ _ _ _ hne_w]
        rw [hw1_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_t]
        exact (hsol_bp.withdrawable_eq a ha).symm
      · rw [← htail.nextTaskId_eq, hw2_def]
        have hne_w : withdrawableSlot oracle client ≠ 5 :=
          (hcol.scalar_ne_withdrawable 5 client (by simp [isScalarSlot])).symm
        have hne_t : taskSlot oracle tid 1 ≠ 5 :=
          (hcol.scalar_ne_task 5 tid 1 (by simp [isScalarSlot]) (by decide)).symm
        simp only [nextTaskIdVal, writePhysicalSlots_single_preserves_other _ _ _ _ hne_w]
        rw [hw1_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_t]
        exact hsol_bp.nextTaskId_eq.symm
    · -- Branch C: Normal verified (`state → 3`, zero ETH/withdrawable drift)
      have hbrB0 : lookupValue sM2.bindings "_verity_slice_tmp_124" = 0 := Classical.not_not.mp hbrB
      rw [execStmtList_ite_false (by simp only [evalExpr_localVar, hbrB0])] at hexec hnr
      obtain ⟨sC_mid, hc_eq, hc_sol, _, hc_var⟩ := step_inert_prefix hcol
        vta_branchC_inert.1 vta_branchC_inert.2.1 hnr
      rw [hc_eq] at hexec
      have htid_c : lookupValue sC_mid.bindings "_verity_slice_tmp_4" = tid := by
        rw [hc_var "_verity_slice_tmp_4" vta_branchC_inert.2.2.1, htid_m2]
      obtain ⟨hfin_st, hfin_ost, hfin_cli, hfin_esc, hfin_bond, hfin_w, hfin_nxt, hfin_bal⟩ :=
        finishFrame_setTaskState_then_inert hcol htid_lt (by decide)
          (show evalExpr oracle escrowFields sC_mid (.localVar "_verity_slice_tmp_4") = some tid by
            simp only [evalExpr_localVar, htid_c])
          vta_branchC_inert.2.2.2 hexec hsuc
      have hsol_c : SolvencyStateEq oracle s.world sC_mid.world := hsol_m2.trans hc_sol
      refine ⟨htid_lt, hc_ne0, hst_27, Or.inl ⟨Or.inr hfin_st,
        fun id hid hne => (hfin_ost id hid hne).trans (hsol_c.state_eq id hid).symm,
        fun id hid => (hfin_cli id hid).trans (hsol_c.client_eq id hid).symm,
        fun id hid => (hfin_esc id hid).trans (hsol_c.escrow_eq id hid).symm,
        fun id hid => (hfin_bond id hid).trans (hsol_c.bond_eq id hid).symm,
        fun a ha => (hfin_w a ha).trans (hsol_c.withdrawable_eq a ha).symm,
        hfin_nxt.trans hsol_c.nextTaskId_eq.symm,
        hfin_bal.trans hsol_c.selfBalance_eq.symm⟩⟩

/-- `verifyTaskAttested` real `executeBody` 3-branch theorem (with full `ecrecover` `STATICCALL`
    + keccak256 + `.forEach` semantics): requires `state ∈ {Submitted (2), Approved (7)}` and
    either transitions to `Open (0)`/`Verified (3)` with zero ETH drift, OR transitions to
    `Finalized (4)` with exact refund `withdrawable[client] += escrow`. -/
theorem verifyTaskAttested_success_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 30).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hsuc : result.success = true) :
    let tid := calldataloadWord before.selector before.calldata 4
    let client := taskClient oracle before tid
    let escrow := taskEscrow oracle before tid
    tid < 2 ^ 64 ∧
    client ≠ 0 ∧
    (taskState oracle before tid = 2 ∨ taskState oracle before tid = 7) ∧
    ( ( (taskState oracle result.world tid = 0 ∨ taskState oracle result.world tid = 3) ∧
        (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle result.world id = taskState oracle before id) ∧
        (∀ id, id < 2 ^ 64 → taskClient oracle result.world id = taskClient oracle before id) ∧
        (∀ id, id < 2 ^ 64 → taskEscrow oracle result.world id = taskEscrow oracle before id) ∧
        (∀ id, id < 2 ^ 64 → taskBond oracle result.world id = taskBond oracle before id) ∧
        (∀ a, a < 2 ^ 160 → withdrawableVal oracle result.world a = withdrawableVal oracle before a) ∧
        nextTaskIdVal result.world = nextTaskIdVal before ∧
        result.world.selfBalance = before.selfBalance ) ∨
      ( taskState oracle result.world tid = 4 ∧
        (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle result.world id = taskState oracle before id) ∧
        (∀ id, id < 2 ^ 64 → taskClient oracle result.world id = taskClient oracle before id) ∧
        (∀ id, id < 2 ^ 64 → taskEscrow oracle result.world id = taskEscrow oracle before id) ∧
        (∀ id, id < 2 ^ 64 → taskBond oracle result.world id = taskBond oracle before id) ∧
        withdrawableVal oracle before client + escrow < 2 ^ 256 ∧
        withdrawableVal oracle result.world client = withdrawableVal oracle before client + escrow ∧
        (∀ a, a < 2 ^ 160 → a ≠ client → withdrawableVal oracle result.world a = withdrawableVal oracle before a) ∧
        nextTaskIdVal result.world = nextTaskIdVal before ∧
        result.world.selfBalance = before.selfBalance ) ) :=
  verifyTaskAttested_core_spec oracle hcol (beginTransaction before)
    (initDenoteState (beginTransaction before) bindings byteCalls immutables) result hexec hsuc

/-! ### Section 6.7–6.12: Shared Arithmetic & Multi-Credit Combinators -/

private theorem checked_sub_val {a b : Nat} (ha : a < 2 ^ 256) (hba : b ≤ a) :
    (Uint256.ofNat a - Uint256.ofNat b).val = a - b := by
  have hb : b < 2 ^ 256 := Nat.lt_of_le_of_lt hba ha
  have h1 : (Uint256.ofNat a).val = a := by
    simp only [Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt ha]
  have h2 : (Uint256.ofNat b).val = b := by
    simp only [Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt hb]
  change (Uint256.sub (Uint256.ofNat a) (Uint256.ofNat b)).val = a - b
  simp only [Uint256.sub, h1, h2, hba, ↓reduceIte, Uint256.val_ofNat, Uint256.modulus,
    UINT256_MODULUS, Nat.mod_eq_of_lt (by omega : a - b < 2 ^ 256)]

/-- Forward-stepping lemma for Solidity 0.8 checked subtraction:
    `vOut := 0; if vA < vB panic(0x11) else vOut := vA - vB; vAlias := vOut`.
    Requires only `va < 2^256` (`vb ≤ va` is deduced automatically from `¬(va < vb)`!). -/
private theorem step_checked_sub {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {vA vB vOut vAlias : String} {va vb : Nat}
    {rest : List Stmt}
    (hA : lookupValue b vA = va) (hB : lookupValue b vB = vb)
    (hva : va < 2 ^ 256)
    (hneOutA : vOut ≠ vA) (hneOutB : vOut ≠ vB)
    (hnr : NonRevertingOutcome (execStmtList oracle escrowFields (setWB s w b)
      ( .letVar vOut (.literal 0) ::
        .ite (.lt (.localVar vA) (.localVar vB)) [.panic .arithmeticOverflow]
          [.assignVar vOut (.sub (.localVar vA) (.localVar vB))] ::
        .letVar vAlias (.localVar vOut) :: rest ))) :
    vb ≤ va ∧
    ∃ b',
      lookupValue b' vAlias = va - vb ∧
      (∀ k, k ≠ vOut → k ≠ vAlias → lookupValue b' k = lookupValue b k) ∧
      execStmtList oracle escrowFields (setWB s w b)
        ( .letVar vOut (.literal 0) ::
          .ite (.lt (.localVar vA) (.localVar vB)) [.panic .arithmeticOverflow]
            [.assignVar vOut (.sub (.localVar vA) (.localVar vB))] ::
          .letVar vAlias (.localVar vOut) :: rest ) =
        execStmtList oracle escrowFields (setWB s w b') rest := by
  rw [step_letVar (evalExpr_literal_lt oracle escrowFields (setWB s w b) (n := 0) (by decide))] at hnr ⊢
  let b1 := bindValue b vOut 0
  have hA1 : lookupValue b1 vA = va := by rw [lookup_bind_other' b vOut vA 0 hneOutA, hA]
  have hB1 : lookupValue b1 vB = vb := by rw [lookup_bind_other' b vOut vB 0 hneOutB, hB]
  change NonRevertingOutcome (execStmtList oracle escrowFields (setWB s w b1) _) at hnr
  change _ ∧ ∃ b', _ ∧ _ ∧ execStmtList oracle escrowFields (setWB s w b1) _ = _
  have hlt : evalExpr oracle escrowFields (setWB s w b1) (.lt (.localVar vA) (.localVar vB)) =
      some (boolWord (decide (va < vb))) := by
    rw [evalExpr_lt (evalExpr_localVar _ _ _ _) (evalExpr_localVar _ _ _ _)]; simp only [setWB_bindings, hA1, hB1]
  obtain ⟨hb0, hstep1⟩ := step_ite_checked_assign hlt hnr
  have hle : vb ≤ va := by
    by_contra h
    have hlt' : va < vb := by omega
    simp [hlt', boolWord] at hb0
  rw [hstep1] at hnr ⊢
  have hsub : evalExpr oracle escrowFields (setWB s w b1) (.sub (.localVar vA) (.localVar vB)) =
      some (va - vb) := by
    rw [evalExpr_sub (evalExpr_localVar _ _ _ _) (evalExpr_localVar _ _ _ _)]
    simp only [setWB_bindings, hA1, hB1, checked_sub_val hva hle]
  rw [step_assignVar hsub] at hnr ⊢
  let b2 := bindValue b1 vOut (va - vb)
  change _ ∧ ∃ b', _ ∧ _ ∧ execStmtList oracle escrowFields (setWB s w b2) _ = _
  rw [step_letVar (show evalExpr oracle escrowFields (setWB s w b2) (.localVar vOut) = some (va - vb) by
    simp only [evalExpr_localVar, setWB_bindings, b2, lookup_bind_same'])]
  let b3 := bindValue b2 vAlias (va - vb)
  refine ⟨hle, b3, lookup_bind_same' _ _ _, ?_, rfl⟩
  intro k hkOut hkAlias
  simp only [b3, b2, b1,
    lookup_bind_other' _ _ _ _ (Ne.symm hkAlias),
    lookup_bind_other' _ _ _ _ (Ne.symm hkOut)]

/-- Forward-stepping lemma for Solidity 0.8 checked addition:
    `vOut := 0; if vA + vB < vA panic(0x11) else vOut := vA + vB; vAlias := vOut`. -/
private theorem step_checked_add {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env} {vA vB vOut vAlias : String} {va vb : Nat}
    {rest : List Stmt}
    (hA : lookupValue b vA = va) (hB : lookupValue b vB = vb)
    (hva : va < 2 ^ 256) (hvb : vb < 2 ^ 256)
    (hneOutA : vOut ≠ vA) (hneOutB : vOut ≠ vB)
    (hnr : NonRevertingOutcome (execStmtList oracle escrowFields (setWB s w b)
      ( .letVar vOut (.literal 0) ::
        .ite (.lt (.add (.localVar vA) (.localVar vB)) (.localVar vA)) [.panic .arithmeticOverflow]
          [.assignVar vOut (.add (.localVar vA) (.localVar vB))] ::
        .letVar vAlias (.localVar vOut) :: rest ))) :
    va + vb < 2 ^ 256 ∧
    ∃ b',
      lookupValue b' vAlias = va + vb ∧
      (∀ k, k ≠ vOut → k ≠ vAlias → lookupValue b' k = lookupValue b k) ∧
      execStmtList oracle escrowFields (setWB s w b)
        ( .letVar vOut (.literal 0) ::
          .ite (.lt (.add (.localVar vA) (.localVar vB)) (.localVar vA)) [.panic .arithmeticOverflow]
            [.assignVar vOut (.add (.localVar vA) (.localVar vB))] ::
          .letVar vAlias (.localVar vOut) :: rest ) =
        execStmtList oracle escrowFields (setWB s w b') rest := by
  rw [step_letVar (evalExpr_literal_lt oracle escrowFields (setWB s w b) (n := 0) (by decide))] at hnr ⊢
  let b1 := bindValue b vOut 0
  have hA1 : lookupValue b1 vA = va := by rw [lookup_bind_other' b vOut vA 0 hneOutA, hA]
  have hB1 : lookupValue b1 vB = vb := by rw [lookup_bind_other' b vOut vB 0 hneOutB, hB]
  change NonRevertingOutcome (execStmtList oracle escrowFields (setWB s w b1) _) at hnr
  change _ ∧ ∃ b', _ ∧ _ ∧ execStmtList oracle escrowFields (setWB s w b1) _ = _
  have hadd : evalExpr oracle escrowFields (setWB s w b1) (.add (.localVar vA) (.localVar vB)) =
      some (Uint256.ofNat va + Uint256.ofNat vb).val := by
    rw [evalExpr_add (evalExpr_localVar _ _ _ _) (evalExpr_localVar _ _ _ _)]; simp only [setWB_bindings, hA1, hB1]
  have hlt : evalExpr oracle escrowFields (setWB s w b1)
      (.lt (.add (.localVar vA) (.localVar vB)) (.localVar vA)) =
      some (boolWord (decide ((Uint256.ofNat va + Uint256.ofNat vb).val < va))) := by
    rw [evalExpr_lt hadd (evalExpr_localVar _ _ _ _)]; simp only [setWB_bindings, hA1]
  obtain ⟨hb0, hstep1⟩ := step_ite_checked_assign hlt hnr
  have hnotlt : ¬((Uint256.ofNat va + Uint256.ofNat vb).val < va) := by intro h; simp [h, boolWord] at hb0
  obtain ⟨hsum_lt, hsum_eq⟩ := checked_add_no_overflow hva hvb hnotlt
  rw [hstep1] at hnr ⊢
  rw [hsum_eq] at hadd
  rw [step_assignVar hadd] at hnr ⊢
  let b2 := bindValue b1 vOut (va + vb)
  change _ ∧ ∃ b', _ ∧ _ ∧ execStmtList oracle escrowFields (setWB s w b2) _ = _
  rw [step_letVar (show evalExpr oracle escrowFields (setWB s w b2) (.localVar vOut) = some (va + vb) by
    simp only [evalExpr_localVar, setWB_bindings, b2, lookup_bind_same'])]
  let b3 := bindValue b2 vAlias (va + vb)
  refine ⟨hsum_lt, b3, lookup_bind_same' _ _ _, ?_, rfl⟩
  intro k hkOut hkAlias
  simp only [b3, b2, b1,
    lookup_bind_other' _ _ _ _ (Ne.symm hkAlias),
    lookup_bind_other' _ _ _ _ (Ne.symm hkOut)]

/-- 7-statement credit step (`letVar vAddrRaw addrExpr; letVar vAmt (.localVar vAmtSrc); _credit`):
    returns opaque next world `w'` with `CreditsApplied.cons` witness and binding preservation. -/
private theorem step_credit_prep_wb {oracle : DenoteOracle} {s : DenoteState}
    {w : Verity.ContractState} {b : Env}
    {vAddrRaw vAmtSrc vAmt vMask vCur vNew : String} {addrExpr : Expr}
    {addrRaw amt : Nat} {rest : List Stmt}
    (hAddr : evalExpr oracle escrowFields (setWB s w b) addrExpr = some addrRaw)
    (hAmt : lookupValue b vAmtSrc = amt)
    (hamt_lt : amt < 2 ^ 256)
    (hneRawSrc : vAddrRaw ≠ vAmtSrc)
    (hneRawAmt : vAddrRaw ≠ vAmt)
    (hneMaskAmt : vMask ≠ vAmt) (hneCurMask : vCur ≠ vMask) (hneCurAmt : vCur ≠ vAmt)
    (hneNewMask : vNew ≠ vMask) (hneNewCur : vNew ≠ vCur) (hneNewAmt : vNew ≠ vAmt)
    (hnr : NonRevertingOutcome (execStmtList oracle escrowFields (setWB s w b)
      ( .letVar vAddrRaw addrExpr ::
        .letVar vAmt (.localVar vAmtSrc) ::
        .letVar vMask (.bitAnd (.localVar vAddrRaw) (.literal addrMask)) ::
        .letVar vCur (.structMember "withdrawable" (.localVar vMask) "__solidity_value") ::
        .letVar vNew (.literal 0) ::
        .ite (.lt (.add (.localVar vCur) (.localVar vAmt)) (.localVar vCur)) [.panic .arithmeticOverflow]
          [.assignVar vNew (.add (.localVar vCur) (.localVar vAmt))] ::
        .setStructMember "withdrawable" (.localVar vMask) "__solidity_value" (.localVar vNew) ::
        rest ))) :
    let addr := (Uint256.and (Uint256.ofNat addrRaw) (Uint256.ofNat addrMask)).val
    addr < 2 ^ 160 ∧
    withdrawableVal oracle w addr + amt < 2 ^ 256 ∧
    ∃ w' b',
      w' = w.writePhysicalSlots [withdrawableSlot oracle addr]
        (Uint256.ofNat (withdrawableVal oracle w addr + amt)) ∧
      (∀ k, k ≠ vAddrRaw → k ≠ vAmt → k ≠ vMask → k ≠ vCur → k ≠ vNew →
        lookupValue b' k = lookupValue b k) ∧
      execStmtList oracle escrowFields (setWB s w b)
        ( .letVar vAddrRaw addrExpr ::
          .letVar vAmt (.localVar vAmtSrc) ::
          .letVar vMask (.bitAnd (.localVar vAddrRaw) (.literal addrMask)) ::
          .letVar vCur (.structMember "withdrawable" (.localVar vMask) "__solidity_value") ::
          .letVar vNew (.literal 0) ::
          .ite (.lt (.add (.localVar vCur) (.localVar vAmt)) (.localVar vCur)) [.panic .arithmeticOverflow]
            [.assignVar vNew (.add (.localVar vCur) (.localVar vAmt))] ::
          .setStructMember "withdrawable" (.localVar vMask) "__solidity_value" (.localVar vNew) ::
          rest ) =
        execStmtList oracle escrowFields (setWB s w' b') rest := by
  intro addr
  rw [step_letVar hAddr] at hnr ⊢
  let b1 := bindValue b vAddrRaw addrRaw
  change NonRevertingOutcome (execStmtList oracle escrowFields (setWB s w b1) _) at hnr
  change _ ∧ _ ∧ ∃ w' b', _ ∧ _ ∧ execStmtList oracle escrowFields (setWB s w b1) _ = _
  have hAmt1 : evalExpr oracle escrowFields (setWB s w b1) (.localVar vAmtSrc) = some amt := by
    simp only [evalExpr_localVar, setWB_bindings, b1, lookup_bind_other' b vAddrRaw vAmtSrc addrRaw hneRawSrc, hAmt]
  rw [step_letVar hAmt1] at hnr ⊢
  let b2 := bindValue b1 vAmt amt
  change NonRevertingOutcome (execStmtList oracle escrowFields (setWB s w b2) _) at hnr
  change _ ∧ _ ∧ ∃ w' b', _ ∧ _ ∧ execStmtList oracle escrowFields (setWB s w b2) _ = _
  have hRaw2 : lookupValue b2 vAddrRaw = addrRaw := by
    simp only [b2, b1, lookup_bind_other' _ _ _ _ (Ne.symm hneRawAmt), lookup_bind_same']
  have hAmt2 : lookupValue b2 vAmt = amt := lookup_bind_same' _ _ _
  obtain ⟨haddr_lt, hovf, b3, hb3_other, hcred_eq⟩ := step_credit_block_wb
    (vAddr := vAddrRaw) (vAmt := vAmt) (vMask := vMask) (vCur := vCur) (vNew := vNew)
    hneMaskAmt hneCurAmt hneNewAmt hneCurMask hneNewMask hneNewCur
    (by rw [hAmt2]; exact hamt_lt) hnr
  rw [hRaw2] at haddr_lt
  rw [hRaw2, hAmt2] at hovf hcred_eq
  refine ⟨haddr_lt, hovf, _, b3, rfl, ?_, hcred_eq⟩
  intro k hkRaw hkAmt hkMask hkCur hkNew
  rw [hb3_other k hkMask hkCur hkNew]
  simp only [b2, b1,
    lookup_bind_other' _ _ _ _ (Ne.symm hkAmt),
    lookup_bind_other' _ _ _ _ (Ne.symm hkRaw)]

def minEscrowVal (world : Verity.ContractState) : Nat :=
  readPacked (world.storage 9).val { offset := 120, width := 128 }

private theorem evalExpr_storage_minEscrowWei (oracle : DenoteOracle) (s : DenoteState) :
    evalExpr oracle escrowFields s (.storage "minEscrowWei") = some (minEscrowVal s.world) := by
  simp only [evalExpr, findFieldWithResolvedSlot_minEscrowWei, readFieldWord,
    Bool.false_eq_true, ↓reduceIte, wordNormalize_lt 9 (by decide),
    Verity.ContractState.readSlot, minEscrowVal, readPacked]

private theorem taskWorker_after_setState (oracle : DenoteOracle) (w : Verity.ContractState)
    (tid newSt : Nat) :
    taskWorker oracle
      (w.modifyPhysicalSlots [taskSlot oracle tid 1]
        (fun current => Uint256.ofNat (packedWordWrite current.val newSt { offset := 160, width := 8 }))) tid =
      taskWorker oracle w tid := by
  have hlt : ∀ x, packedWordWrite x newSt { offset := 160, width := 8 } < 2 ^ 256 :=
    fun _ => (Uint256.or _ _).isLt
  simp only [taskWorker, modifyPhysicalSlots_single_same, Uint256.val_ofNat, Uint256.modulus,
    UINT256_MODULUS, Nat.mod_eq_of_lt (hlt _)]
  exact readPacked_packedWordWrite_disjoint _ newSt { offset := 160, width := 8 }
    { offset := 0, width := 160 } (by decide) (by decide) (Or.inr (by decide))

private theorem execStmtList_ite_true_append {oracle : DenoteOracle} {s : DenoteState}
    {c : Expr} {t e rest : List Stmt} {cv : Nat}
    (hc : evalExpr oracle escrowFields s c = some cv) (hcv : cv ≠ 0)
    (hno : noEarlyExitList t = true) :
    execStmtList oracle escrowFields s (.ite c t e :: rest) =
      execStmtList oracle escrowFields s (t ++ rest) := by
  have hbne : (cv != 0) = true := bne_iff_ne.mpr hcv
  simp only [execStmtList, execStmt, hc, hbne, ↓reduceIte, execStmtList_append]
  have hne := execStmtList_noEarlyExit_meta oracle s t hno
  cases ht : execStmtList oracle escrowFields s t <;> simp [ht] at hne ⊢

private theorem execStmtList_ite_false_append {oracle : DenoteOracle} {s : DenoteState}
    {c : Expr} {t e rest : List Stmt}
    (hc : evalExpr oracle escrowFields s c = some 0)
    (hno : noEarlyExitList e = true) :
    execStmtList oracle escrowFields s (.ite c t e :: rest) =
      execStmtList oracle escrowFields s (e ++ rest) := by
  simp only [execStmtList, execStmt, hc, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte,
    execStmtList_append]
  have hne := execStmtList_noEarlyExit_meta oracle s e hno
  cases he : execStmtList oracle escrowFields s e <;> simp [he] at hne ⊢

-- World-pure prefix reflection (no storage/memory/event/balance writes at all).
mutual
  def isWorldPureStmt : Stmt → Bool
    | .letVar _ _ | .assignVar _ _ | .require _ _ | .requireError _ _ _
    | .revertEmpty | .revertError _ _ | .panic _ | .panicCode _ => true
    | .ite _ t e => isWorldPureList t && isWorldPureList e
    | _ => false

  def isWorldPureList : List Stmt → Bool
    | [] => true
    | stmt :: rest => isWorldPureStmt stmt && isWorldPureList rest
end

mutual
  private theorem execStmt_worldPure (oracle : DenoteOracle) (s : DenoteState) (stmt : Stmt)
      (hp : isWorldPureStmt stmt = true) :
      match execStmt oracle escrowFields s stmt with
      | .continue next => next.world = s.world
      | .revert | .revertWithData _ => True
      | .stop _ | .return _ _ => False := by
    cases stmt with
    | letVar _ e => cases he : evalExpr oracle escrowFields s e <;> simp [execStmt, he]
    | assignVar _ e => cases he : evalExpr oracle escrowFields s e <;> simp [execStmt, he]
    | require c _ =>
      cases hc : evalExpr oracle escrowFields s c with
      | none => simp [execStmt, hc]
      | some v => by_cases hv : v = 0 <;> simp [execStmt, hc, hv]
    | requireError c errName args =>
      cases hc : evalExpr oracle escrowFields s c with
      | none => simp [execStmt, hc]
      | some v =>
        by_cases hv : v != 0
        · simp [execStmt, hc, hv]
        · cases ha : evalExprList oracle escrowFields s args with
          | none => simp [execStmt, hc, hv, ha]
          | some vs => cases hb : customErrorBytes oracle s.errors errName vs <;> simp [execStmt, hc, hv, ha, hb]
    | revertEmpty => simp [execStmt]
    | revertError errName args =>
      cases ha : evalExprList oracle escrowFields s args with
      | none => simp [execStmt, ha]
      | some vs => cases hb : customErrorBytes oracle s.errors errName vs <;> simp [execStmt, ha, hb]
    | panic _ => simp [execStmt]
    | panicCode c => cases hc : evalExpr oracle escrowFields s c <;> simp [execStmt, hc]
    | ite c t e =>
      simp only [isWorldPureStmt, Bool.and_eq_true] at hp
      cases hc : evalExpr oracle escrowFields s c with
      | none => simp [execStmt, hc]
      | some v =>
        by_cases hv : v = 0
        · simp only [execStmt, hc, hv, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte]
          exact execStmtList_worldPure oracle s e hp.2
        · have hbne : (v != 0) = true := bne_iff_ne.mpr hv
          simp only [execStmt, hc, hbne, ↓reduceIte]
          exact execStmtList_worldPure oracle s t hp.1
    | _ => simp [isWorldPureStmt] at hp

  private theorem execStmtList_worldPure (oracle : DenoteOracle) (s : DenoteState)
      (stmts : List Stmt) (hp : isWorldPureList stmts = true) :
      match execStmtList oracle escrowFields s stmts with
      | .continue next => next.world = s.world
      | .revert | .revertWithData _ => True
      | .stop _ | .return _ _ => False := by
    cases stmts with
    | nil => rfl
    | cons stmt rest =>
      simp only [isWorldPureList, Bool.and_eq_true] at hp
      have h1 := execStmt_worldPure oracle s stmt hp.1
      simp only [execStmtList]
      cases hs : execStmt oracle escrowFields s stmt with
      | «continue» next =>
        rw [hs] at h1; dsimp only
        have h2 := execStmtList_worldPure oracle next rest hp.2
        cases hr : execStmtList oracle escrowFields next rest with
        | «continue» fin => rw [hr] at h2; exact h2.trans h1
        | revert => trivial
        | revertWithData _ => trivial
        | stop _ => rw [hr] at h2; exact h2
        | «return» _ _ => rw [hr] at h2; exact h2
      | revert => trivial
      | revertWithData _ => trivial
      | stop _ => rw [hs] at h1; exact h1
      | «return» _ _ => rw [hs] at h1; exact h1
end

private theorem step_worldPure_prefix {oracle : DenoteOracle} {s : DenoteState}
    {pre rest : List Stmt} (hp : isWorldPureList pre = true) (hno : noEarlyExitList pre = true)
    (hnr : NonRevertingOutcome (execStmtList oracle escrowFields s (pre ++ rest))) :
    ∃ s',
      execStmtList oracle escrowFields s (pre ++ rest) = execStmtList oracle escrowFields s' rest ∧
      s'.world = s.world ∧
      (∀ v, varUnmodifiedList v pre = true → lookupValue s'.bindings v = lookupValue s.bindings v) := by
  have hm := execStmtList_worldPure oracle s pre hp
  have hmeta := execStmtList_noEarlyExit_meta oracle s pre hno
  rw [execStmtList_append] at hnr ⊢
  cases hpre : execStmtList oracle escrowFields s pre with
  | «continue» next =>
    rw [hpre] at hm hmeta
    exact ⟨next, rfl, hm, hmeta.2⟩
  | revert => rw [hpre] at hnr; cases hnr
  | revertWithData _ => rw [hpre] at hnr; cases hnr
  | stop _ => rw [hpre] at hm; exact False.elim hm
  | «return» _ _ => rw [hpre] at hm; exact False.elim hm

/-! ### Section 6.7: `createTask` (Payable, Allocates `nextTaskId`, Locks `escrowWei := msgValue`) -/

private theorem createTask_split0 :
    (escrowFn 22).body = (escrowFn 22).body.take 10 ++ (escrowFn 22).body.drop 10 :=
  (List.take_append_drop 10 _).symm

private theorem createTask_pre0_pure :
    isWorldPureList ((escrowFn 22).body.take 10) = true ∧
    noEarlyExitList ((escrowFn 22).body.take 10) = true := by decide

private theorem createTask_split1 :
    (escrowFn 22).body.drop 10 =
      [ .letVar "_verity_slice_tmp_3" (.lt .msgValue (.bitAnd (.storage "minEscrowWei") (.literal u128Mask))),
        .letVar "_verity_slice_tmp_4" (.localVar "_verity_slice_tmp_3"),
        .ite (.localVar "_verity_slice_tmp_3") [] [.assignVar "_verity_slice_tmp_4" (.gt .msgValue (.bitAnd (.storage "maxEscrowWei") (.literal u128Mask)))],
        .letVar "_verity_slice_tmp_5" (.localVar "_verity_slice_tmp_4"),
        .ite (.localVar "_verity_slice_tmp_5") [.requireError (.literal 0) "BadEscrow" []] [] ] ++
      (((escrowFn 22).body.drop 15).take 10 ++ (escrowFn 22).body.drop 25) := rfl

private theorem createTask_mid1_inert :
    isSolvencyInertList (((escrowFn 22).body.drop 15).take 10) = true ∧
    noEarlyExitList (((escrowFn 22).body.drop 15).take 10) = true := by decide

private theorem createTask_split2 :
    (escrowFn 22).body.drop 25 =
      [ .letVar "_verity_slice_tmp_15" (.storage "nextTaskId"),
        .assignVar "taskId" (.localVar "_verity_slice_tmp_15"),
        .letVar "_verity_slice_tmp_16" (.bitAnd (.localVar "taskId") (.literal u64Mask)),
        .letVar "_verity_slice_tmp_17" (.literal 0),
        .ite (.lt (.literal u64Mask) (.add (.localVar "_verity_slice_tmp_16") (.literal 1)))
          [.panic .arithmeticOverflow]
          [.assignVar "_verity_slice_tmp_17" (.add (.localVar "_verity_slice_tmp_16") (.literal 1))],
        .letVar "_verity_slice_tmp_18" (.localVar "_verity_slice_tmp_17"),
        .setStorage "nextTaskId" (.bitAnd (.localVar "_verity_slice_tmp_18") (.literal u64Mask)),
        .letVar "_verity_slice_tmp_19" (.bitAnd (.localVar "taskId") (.literal u64Mask)),
        .setStructMember "_tasks" (.localVar "_verity_slice_tmp_19") "client" (.bitAnd .caller (.literal addrMask)),
        .setStructMember "_tasks" (.localVar "_verity_slice_tmp_19") "state" (.literal 0) ] ++
      (((escrowFn 22).body.drop 35).take 2 ++
       ([ .letVar "_verity_slice_tmp_20" .msgValue,
          .letVar "_verity_slice_tmp_21" (.bitAnd (.localVar "_verity_slice_tmp_20") (.literal u128Mask)),
          .letVar "_verity_slice_tmp_22" (.localVar "_verity_slice_tmp_21"),
          .setStructMember "_tasks" (.localVar "_verity_slice_tmp_19") "escrowWei" (.bitAnd (.localVar "_verity_slice_tmp_22") (.literal u128Mask)) ] ++
        (escrowFn 22).body.drop 41)) := rfl

private theorem createTask_mid2_inert :
    isSolvencyInertList (((escrowFn 22).body.drop 35).take 2) = true ∧
    noEarlyExitList (((escrowFn 22).body.drop 35).take 2) = true ∧
    varUnmodifiedList "_verity_slice_tmp_19" (((escrowFn 22).body.drop 35).take 2) = true := by decide

private theorem createTask_tail_inert :
    isSolvencyInertList ((escrowFn 22).body.drop 41) = true := by decide

/-- Unified `createTask` kernel (payable): enforces `msgValue ≤ maxEscrowVal < 2^128` and
    `nextTaskId + 1 < 2^64`, increments `nextTaskId`, initializes task `oldNext` with
    `client := sender`, `state := 0` (`Open`), `escrowWei := msgValue`, and leaves all
    other tasks, all `withdrawable` entries, and `selfBalance` untouched. -/
private theorem createTask_core_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (initWorld : Verity.ContractState) (s : DenoteState) (result : FrameResult)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s (escrowFn 22).body) = .ok result)
    (hsuc : result.success = true) :
    let oldNext := nextTaskIdVal s.world
    s.world.msgValue.val ≤ maxEscrowVal s.world ∧
    s.world.msgValue.val < 2 ^ 128 ∧
    oldNext + 1 < 2 ^ 64 ∧
    nextTaskIdVal result.world = oldNext + 1 ∧
    taskClient oracle result.world oldNext = s.world.sender.val ∧
    taskState oracle result.world oldNext = 0 ∧
    taskEscrow oracle result.world oldNext = s.world.msgValue.val ∧
    (∀ id, id < 2 ^ 64 → id ≠ oldNext → taskClient oracle result.world id = taskClient oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → id ≠ oldNext → taskState oracle result.world id = taskState oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → id ≠ oldNext → taskEscrow oracle result.world id = taskEscrow oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → id ≠ oldNext → taskBond oracle result.world id = taskBond oracle s.world id) ∧
    (∀ a, a < 2 ^ 160 → withdrawableVal oracle result.world a = withdrawableVal oracle s.world a) ∧
    result.world.selfBalance = s.world.selfBalance := by
  intro oldNext
  have hnr := nonReverting_of_finishFrame_success hexec hsuc
  rw [createTask_split0] at hexec hnr
  obtain ⟨s1, hs1_eq, hs1_world, _⟩ := step_worldPure_prefix
    createTask_pre0_pure.1 createTask_pre0_pure.2 hnr
  rw [hs1_eq] at hexec hnr
  have hs1_sol : SolvencyStateEq oracle s.world s1.world := by rw [hs1_world]; exact SolvencyStateEq.refl oracle _
  -- Escrow bounds block [10..14]: proves msgValue ≤ maxEscrowVal s.world < 2^128
  rw [createTask_split1] at hexec hnr
  simp only [List.cons_append, List.nil_append] at hexec hnr
  have hmin_lt : minEscrowVal s1.world < 2 ^ 128 := readPacked_lt _ _
  have hmax_lt : maxEscrowVal s1.world < 2 ^ 128 := readPacked_lt _ _
  have hmin_m : (Uint256.and (Uint256.ofNat (minEscrowVal s1.world)) (Uint256.ofNat u128Mask)).val =
      minEscrowVal s1.world := bitAnd_u128Mask_eq hmin_lt
  have hmax_m : (Uint256.and (Uint256.ofNat (maxEscrowVal s1.world)) (Uint256.ofNat u128Mask)).val =
      maxEscrowVal s1.world := bitAnd_u128Mask_eq hmax_lt
  let v3 := boolWord (decide (s1.world.msgValue.val < minEscrowVal s1.world))
  have hev3 : evalExpr oracle escrowFields s1
      (.lt .msgValue (.bitAnd (.storage "minEscrowWei") (.literal u128Mask))) = some v3 := by
    rw [evalExpr_lt (evalExpr_msgValue _ _ _)
      (evalExpr_bitAnd (evalExpr_storage_minEscrowWei oracle s1) (evalExpr_literal _ _ _ _)),
      wordNormalize_lt u128Mask (by decide), hmin_m]
  rw [step_letVar hev3] at hexec hnr
  let s1a := { s1 with bindings := bindValue s1.bindings "_verity_slice_tmp_3" v3 }
  rw [step_letVar (show evalExpr oracle escrowFields s1a (.localVar "_verity_slice_tmp_3") = some v3 by
    simp only [evalExpr_localVar, s1a, lookup_bind_same'])] at hexec hnr
  let s1b := { s1a with bindings := bindValue s1a.bindings "_verity_slice_tmp_4" v3 }
  have hv3_ev : evalExpr oracle escrowFields s1b (.localVar "_verity_slice_tmp_3") = some v3 := by
    simp only [evalExpr_localVar, s1b, s1a]
    rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_same']
  have hv3_zero : v3 = 0 := by
    by_contra hne
    rw [step_ite_empty_then_assign (ev := 0) hv3_ev (fun h0 => False.elim (hne h0))] at hnr
    rw [if_pos hne] at hnr
    have hv4_ev : evalExpr oracle escrowFields s1b (.localVar "_verity_slice_tmp_4") = some v3 := by
      simp only [evalExpr_localVar, s1b, lookup_bind_same']
    rw [step_letVar hv4_ev] at hnr
    obtain ⟨hb5, _⟩ := step_ite_requireError
      (show evalExpr oracle escrowFields _ (.localVar "_verity_slice_tmp_5") = some v3 by
        simp only [evalExpr_localVar, lookup_bind_same']) hnr
    exact hne hb5
  let vMax := boolWord (decide (s1.world.msgValue.val > maxEscrowVal s1.world))
  have hgt_ev : evalExpr oracle escrowFields s1b
      (.gt .msgValue (.bitAnd (.storage "maxEscrowWei") (.literal u128Mask))) = some vMax := by
    rw [evalExpr_gt (evalExpr_msgValue _ _ _)
      (evalExpr_bitAnd (evalExpr_storage_maxEscrowWei oracle s1b) (evalExpr_literal _ _ _ _)),
      wordNormalize_lt u128Mask (by decide), hmax_m]
  rw [step_ite_empty_then_assign (ev := vMax) (by rw [hv3_ev, hv3_zero]) (fun _ => hgt_ev)] at hexec hnr
  simp only [ne_eq, not_true_eq_false, ↓reduceIte] at hexec hnr
  let s1c := { s1b with bindings := bindValue s1b.bindings "_verity_slice_tmp_4" vMax }
  rw [step_letVar (show evalExpr oracle escrowFields s1c (.localVar "_verity_slice_tmp_4") = some vMax by
    simp only [evalExpr_localVar, s1c, lookup_bind_same'])] at hexec hnr
  obtain ⟨hb5, hs_esc⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields _ (.localVar "_verity_slice_tmp_5") = some vMax by
      simp only [evalExpr_localVar, lookup_bind_same']) hnr
  have hle_max1 : s1.world.msgValue.val ≤ maxEscrowVal s1.world := by
    by_contra h; have hgt : s1.world.msgValue.val > maxEscrowVal s1.world := by omega
    simp [vMax, hgt, boolWord] at hb5
  have hmsg_lt128 : s.world.msgValue.val < 2 ^ 128 := by
    rw [← hs1_world]; exact Nat.lt_of_le_of_lt hle_max1 hmax_lt
  have hle_max : s.world.msgValue.val ≤ maxEscrowVal s.world := by
    rw [← hs1_world]; exact hle_max1
  -- Skip [15..24] via reflection
  rw [hs_esc] at hexec hnr
  obtain ⟨s2, hs2_eq, hs2_sol, hs2_ctx, _⟩ := step_inert_prefix hcol
    createTask_mid1_inert.1 createTask_mid1_inert.2 hnr
  rw [hs2_eq] at hexec hnr
  have hsol2 : SolvencyStateEq oracle s.world s2.world := hs1_sol.trans hs2_sol
  have hnxt2 : nextTaskIdVal s2.world = oldNext := hsol2.nextTaskId_eq.symm
  have hnxt_lt64 : oldNext < 2 ^ 64 := nextTaskIdVal_lt s.world
  have hnxt_m : (Uint256.and (Uint256.ofNat oldNext) (Uint256.ofNat u64Mask)).val = oldNext :=
    bitAnd_u64Mask_eq hnxt_lt64
  -- Step [25..34]: nextTaskId++, client := caller, state := 0
  rw [createTask_split2] at hexec hnr
  simp only [List.cons_append, List.nil_append] at hexec hnr
  rw [step_letVar (by rw [evalExpr_storage_nextTaskId oracle s2, hnxt2])] at hexec hnr
  let b2a := bindValue s2.bindings "_verity_slice_tmp_15" oldNext
  rw [step_assignVar (show evalExpr oracle escrowFields { s2 with bindings := b2a }
    (.localVar "_verity_slice_tmp_15") = some oldNext by
    simp only [evalExpr_localVar, b2a, lookup_bind_same'])] at hexec hnr
  let b2b := bindValue b2a "taskId" oldNext
  rw [step_letVar (show evalExpr oracle escrowFields { s2 with bindings := b2b }
    (.bitAnd (.localVar "taskId") (.literal u64Mask)) = some oldNext by
    rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
        wordNormalize_lt u64Mask (by decide), show lookupValue b2b "taskId" = oldNext from lookup_bind_same' _ _ _, hnxt_m])] at hexec hnr
  let b2c := bindValue b2b "_verity_slice_tmp_16" oldNext
  rw [step_letVar (evalExpr_literal_lt oracle escrowFields { s2 with bindings := b2c } (n := 0) (by decide))] at hexec hnr
  let b2d := bindValue b2c "_verity_slice_tmp_17" 0
  have hadd1_lt256 : oldNext + 1 < 2 ^ 256 := Nat.lt_trans (by omega : oldNext + 1 < 2 ^ 65) (Nat.pow_lt_pow_right (by decide) (by decide))
  have hadd1_val : (Uint256.ofNat oldNext + Uint256.ofNat 1).val = oldNext + 1 := by
    change ((oldNext % 2 ^ 256) + (1 % 2 ^ 256)) % 2 ^ 256 = oldNext + 1
    rw [Nat.mod_eq_of_lt (Nat.lt_trans hnxt_lt64 (Nat.pow_lt_pow_right (by decide) (by decide))),
        Nat.mod_eq_of_lt (by decide : 1 < 2 ^ 256), Nat.mod_eq_of_lt hadd1_lt256]
  have hadd1_ev : evalExpr oracle escrowFields { s2 with bindings := b2d }
      (.add (.localVar "_verity_slice_tmp_16") (.literal 1)) = some (oldNext + 1) := by
    rw [evalExpr_add (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
        wordNormalize_lt 1 (by decide),
        show lookupValue b2d "_verity_slice_tmp_16" = oldNext by
          dsimp only [b2d, b2c]; rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_same'],
        hadd1_val]
  obtain ⟨hovf64, hs_ovf64⟩ := step_ite_checked_assign
    (show evalExpr oracle escrowFields { s2 with bindings := b2d }
      (.lt (.literal u64Mask) (.add (.localVar "_verity_slice_tmp_16") (.literal 1))) =
      some (boolWord (decide (u64Mask < oldNext + 1))) by
      rw [evalExpr_lt (evalExpr_literal _ _ _ _) hadd1_ev, wordNormalize_lt u64Mask (by decide)]) hnr
  have hnext_lt64 : oldNext + 1 < 2 ^ 64 := by
    by_contra h; have hgt : u64Mask < oldNext + 1 := by unfold u64Mask; omega
    simp [hgt, boolWord] at hovf64
  rw [hs_ovf64] at hexec hnr
  rw [step_assignVar hadd1_ev] at hexec hnr
  let b2e := bindValue b2d "_verity_slice_tmp_17" (oldNext + 1)
  rw [step_letVar (show evalExpr oracle escrowFields { s2 with bindings := b2e }
    (.localVar "_verity_slice_tmp_17") = some (oldNext + 1) by
    simp only [evalExpr_localVar, b2e, lookup_bind_same'])] at hexec hnr
  let b2f := bindValue b2e "_verity_slice_tmp_18" (oldNext + 1)
  have hnext_m : (Uint256.and (Uint256.ofNat (oldNext + 1)) (Uint256.ofNat u64Mask)).val = oldNext + 1 :=
    bitAnd_u64Mask_eq hnext_lt64
  rw [state_bindings_eq_setWB s2 b2f] at hexec hnr
  rw [step_setNextTaskId_wb (show evalExpr oracle escrowFields (setWB s2 s2.world b2f)
    (.bitAnd (.localVar "_verity_slice_tmp_18") (.literal u64Mask)) = some (oldNext + 1) by
    rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
        wordNormalize_lt u64Mask (by decide), setWB_bindings,
        show lookupValue b2f "_verity_slice_tmp_18" = oldNext + 1 from lookup_bind_same' _ _ _, hnext_m])] at hexec hnr
  obtain ⟨wNxt, hwNxt_def⟩ : ∃ wNxt, wNxt = s2.world.modifyPhysicalSlots [5]
      (fun current => Uint256.ofNat (packedWordWrite current.val (oldNext + 1) { offset := 0, width := 64 })) := ⟨_, rfl⟩
  rw [← hwNxt_def] at hexec hnr
  have htid_2f : lookupValue b2f "taskId" = oldNext := by
    dsimp only [b2f, b2e, b2d, b2c, b2b]
    rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp),
        lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), lookup_bind_same']
  rw [step_letVar (show evalExpr oracle escrowFields (setWB s2 wNxt b2f)
    (.bitAnd (.localVar "taskId") (.literal u64Mask)) = some oldNext by
    rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
        wordNormalize_lt u64Mask (by decide), setWB_bindings, htid_2f, hnxt_m])] at hexec hnr
  let b2g := bindValue b2f "_verity_slice_tmp_19" oldNext
  rw [setWB_bindVar s2 wNxt b2f "_verity_slice_tmp_19" oldNext] at hexec hnr
  have hsender_eq : wNxt.sender = s.world.sender := by
    rw [hwNxt_def]; exact hs2_ctx.sender_eq.trans (by rw [hs1_world])
  have hsender_m : (Uint256.and (Uint256.ofNat wNxt.sender.val) (Uint256.ofNat addrMask)).val = s.world.sender.val := by
    rw [hsender_eq]; exact bitAnd_addrMask_eq s.world.sender.isLt
  rw [step_setTaskClient_wb
    (show evalExpr oracle escrowFields (setWB s2 wNxt b2g) (.localVar "_verity_slice_tmp_19") = some oldNext by
      simp only [evalExpr_localVar, setWB_bindings, b2g, lookup_bind_same'])
    (show evalExpr oracle escrowFields (setWB s2 wNxt b2g) (.bitAnd .caller (.literal addrMask)) = some s.world.sender.val by
      rw [evalExpr_bitAnd (evalExpr_caller _ _ _) (evalExpr_literal _ _ _ _),
          wordNormalize_lt addrMask (by decide), setWB_world, hsender_m])] at hexec hnr
  obtain ⟨wCli, hwCli_def⟩ : ∃ wCli, wCli = wNxt.modifyPhysicalSlots [taskSlot oracle oldNext 0]
      (fun current => Uint256.ofNat (packedWordWrite current.val s.world.sender.val { offset := 0, width := 160 })) := ⟨_, rfl⟩
  rw [← hwCli_def] at hexec hnr
  rw [step_setTaskState_wb
    (show evalExpr oracle escrowFields (setWB s2 wCli b2g) (.localVar "_verity_slice_tmp_19") = some oldNext by
      simp only [evalExpr_localVar, setWB_bindings, b2g, lookup_bind_same'])
    (evalExpr_literal_lt oracle escrowFields (setWB s2 wCli b2g) (n := 0) (by decide))] at hexec hnr
  obtain ⟨wSt, hwSt_def⟩ : ∃ wSt, wSt = wCli.modifyPhysicalSlots [taskSlot oracle oldNext 1]
      (fun current => Uint256.ofNat (packedWordWrite current.val 0 { offset := 160, width := 8 })) := ⟨_, rfl⟩
  rw [← hwSt_def] at hexec hnr
  -- Skip [35..36] (verificationKind, requiresApproval) via reflection
  obtain ⟨s3, hs3_eq, hs3_sol, hs3_ctx, hs3_var⟩ := step_inert_prefix hcol
    createTask_mid2_inert.1 createTask_mid2_inert.2.1 hnr
  rw [hs3_eq] at hexec hnr
  have h19_s3 : lookupValue s3.bindings "_verity_slice_tmp_19" = oldNext := by
    rw [hs3_var "_verity_slice_tmp_19" createTask_mid2_inert.2.2, setWB_bindings, lookup_bind_same']
  have hmsg_s3 : s3.world.msgValue.val = s.world.msgValue.val := by
    have h1 : s3.world.msgValue = wSt.msgValue := hs3_ctx.msgValue_eq
    have h2 : wSt.msgValue = s2.world.msgValue := by rw [hwSt_def, hwCli_def, hwNxt_def]; rfl
    rw [h1, h2, hs2_ctx.msgValue_eq, hs1_world]
  have hmsg_m : (Uint256.and (Uint256.ofNat s.world.msgValue.val) (Uint256.ofNat u128Mask)).val =
      s.world.msgValue.val := bitAnd_u128Mask_eq hmsg_lt128
  -- Step [37..40]: escrowWei := msgValue
  rw [step_letVar (show evalExpr oracle escrowFields s3 .msgValue = some s.world.msgValue.val by
    rw [evalExpr_msgValue, hmsg_s3])] at hexec hnr
  let b3a := bindValue s3.bindings "_verity_slice_tmp_20" s.world.msgValue.val
  rw [step_letVar (show evalExpr oracle escrowFields { s3 with bindings := b3a }
    (.bitAnd (.localVar "_verity_slice_tmp_20") (.literal u128Mask)) = some s.world.msgValue.val by
    rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
        wordNormalize_lt u128Mask (by decide), show lookupValue b3a "_verity_slice_tmp_20" = _ from lookup_bind_same' _ _ _, hmsg_m])] at hexec hnr
  let b3b := bindValue b3a "_verity_slice_tmp_21" s.world.msgValue.val
  rw [step_letVar (show evalExpr oracle escrowFields { s3 with bindings := b3b }
    (.localVar "_verity_slice_tmp_21") = some s.world.msgValue.val by
    simp only [evalExpr_localVar, b3b, lookup_bind_same'])] at hexec hnr
  let b3c := bindValue b3b "_verity_slice_tmp_22" s.world.msgValue.val
  rw [state_bindings_eq_setWB s3 b3c] at hexec
  rw [step_setTaskEscrow_wb
    (show evalExpr oracle escrowFields (setWB s3 s3.world b3c) (.localVar "_verity_slice_tmp_19") = some oldNext by
      simp only [evalExpr_localVar, setWB_bindings]
      dsimp only [b3c, b3b, b3a]
      rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp),
          lookup_bind_other' _ _ _ _ (by simp), h19_s3])
    (show evalExpr oracle escrowFields (setWB s3 s3.world b3c)
      (.bitAnd (.localVar "_verity_slice_tmp_22") (.literal u128Mask)) = some s.world.msgValue.val by
      rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
          wordNormalize_lt u128Mask (by decide), setWB_bindings,
          show lookupValue b3c "_verity_slice_tmp_22" = _ from lookup_bind_same' _ _ _, hmsg_m])] at hexec
  obtain ⟨wEsc, hwEsc_def⟩ : ∃ wEsc, wEsc = s3.world.modifyPhysicalSlots [taskSlot oracle oldNext 2]
      (fun current => Uint256.ofNat (packedWordWrite current.val s.world.msgValue.val { offset := 0, width := 128 })) := ⟨_, rfl⟩
  rw [← hwEsc_def] at hexec
  have htail : SolvencyStateEq oracle wEsc result.world :=
    finishFrame_inert_solvency hcol createTask_tail_inert hexec hsuc
  have hwEsc_bal : wEsc.selfBalance = s.world.selfBalance := by
    rw [hwEsc_def]
    change s3.world.selfBalance = s.world.selfBalance
    rw [hs3_sol.selfBalance_eq.symm, hwSt_def, hwCli_def, hwNxt_def]
    exact hsol2.selfBalance_eq.symm
  -- Assemble all postconditions cleanly
  have hslot_ne : ∀ id o1 o2, id < 2 ^ 64 → o1 < 12 → o2 < 12 → (id ≠ oldNext ∨ o1 ≠ o2) →
      taskSlot oracle oldNext o1 ≠ taskSlot oracle id o2 := by
    intro id o1 o2 hid ho1 ho2 hdisj hEq
    have ⟨h1, h2⟩ := hcol.task_inj oldNext id o1 o2 ho1 ho2 hEq
    rw [Nat.mod_eq_of_lt hnxt_lt64, Nat.mod_eq_of_lt hid] at h1
    rcases hdisj with hne | hne
    · exact hne h1.symm
    · exact hne h2
  refine ⟨hle_max, hmsg_lt128, hnext_lt64, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_,
    htail.selfBalance_eq.symm.trans hwEsc_bal⟩
  · -- nextTaskIdVal = oldNext + 1
    have hlt64 : ∀ x, packedWordWrite x (oldNext + 1) { offset := 0, width := 64 } < 2 ^ 256 :=
      fun _ => (Uint256.or _ _).isLt
    have h1 : nextTaskIdVal wEsc = nextTaskIdVal s3.world := by
      simp only [hwEsc_def, nextTaskIdVal, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hcol.scalar_ne_task 5 oldNext 2 (by simp [isScalarSlot]) (by decide)).symm]
    rw [← htail.nextTaskId_eq, h1, ← hs3_sol.nextTaskId_eq]
    change nextTaskIdVal wSt = oldNext + 1
    rw [hwSt_def]
    simp only [nextTaskIdVal, modifyPhysicalSlots_single_preserves_other _ _ _ _
      (hcol.scalar_ne_task 5 oldNext 1 (by simp [isScalarSlot]) (by decide)).symm]
    rw [hwCli_def, modifyPhysicalSlots_single_preserves_other _ _ _ _
      (hcol.scalar_ne_task 5 oldNext 0 (by simp [isScalarSlot]) (by decide)).symm]
    rw [hwNxt_def, modifyPhysicalSlots_single_same]
    simp only [Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt (hlt64 _),
      readPacked_packedWordWrite_same _ (oldNext + 1) { offset := 0, width := 64 } (by decide),
      Nat.mod_eq_of_lt hnext_lt64]
  · -- taskClient oldNext = sender
    have hlt160 : ∀ x, packedWordWrite x s.world.sender.val { offset := 0, width := 160 } < 2 ^ 256 :=
      fun _ => (Uint256.or _ _).isLt
    have h1 : taskClient oracle wEsc oldNext = taskClient oracle s3.world oldNext := by
      simp only [hwEsc_def, taskClient, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hslot_ne oldNext 2 0 hnxt_lt64 (by decide) (by decide) (Or.inr (by decide)))]
    rw [← htail.client_eq oldNext hnxt_lt64, h1, ← hs3_sol.client_eq oldNext hnxt_lt64]
    change taskClient oracle wSt oldNext = s.world.sender.val
    rw [hwSt_def]
    simp only [taskClient, modifyPhysicalSlots_single_preserves_other _ _ _ _
      (hslot_ne oldNext 1 0 hnxt_lt64 (by decide) (by decide) (Or.inr (by decide)))]
    rw [hwCli_def, modifyPhysicalSlots_single_same]
    simp only [Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt (hlt160 _),
      readPacked_packedWordWrite_same _ s.world.sender.val { offset := 0, width := 160 } (by decide)]
    exact Nat.mod_eq_of_lt s.world.sender.isLt
  · -- taskState oldNext = 0
    have hlt8 : ∀ x, packedWordWrite x 0 { offset := 160, width := 8 } < 2 ^ 256 :=
      fun _ => (Uint256.or _ _).isLt
    have h1 : taskState oracle wEsc oldNext = taskState oracle s3.world oldNext := by
      simp only [hwEsc_def, taskState, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hslot_ne oldNext 2 1 hnxt_lt64 (by decide) (by decide) (Or.inr (by decide)))]
    rw [← htail.state_eq oldNext hnxt_lt64, h1, ← hs3_sol.state_eq oldNext hnxt_lt64]
    change taskState oracle wSt oldNext = 0
    rw [hwSt_def]
    simp only [taskState, modifyPhysicalSlots_single_same, Uint256.val_ofNat, Uint256.modulus,
      UINT256_MODULUS, Nat.mod_eq_of_lt (hlt8 _),
      readPacked_packedWordWrite_same _ 0 { offset := 160, width := 8 } (by decide)]
    decide
  · -- taskEscrow oldNext = msgValue
    have hlt128 : ∀ x, packedWordWrite x s.world.msgValue.val { offset := 0, width := 128 } < 2 ^ 256 :=
      fun _ => (Uint256.or _ _).isLt
    rw [← htail.escrow_eq oldNext hnxt_lt64, hwEsc_def]
    simp only [taskEscrow, modifyPhysicalSlots_single_same, Uint256.val_ofNat, Uint256.modulus,
      UINT256_MODULUS, Nat.mod_eq_of_lt (hlt128 _),
      readPacked_packedWordWrite_same _ s.world.msgValue.val { offset := 0, width := 128 } (by decide),
      Nat.mod_eq_of_lt hmsg_lt128]
  · -- other client unchanged
    intro id hid hne
    have h1 : taskClient oracle wEsc id = taskClient oracle s3.world id := by
      simp only [hwEsc_def, taskClient, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hslot_ne id 2 0 hid (by decide) (by decide) (Or.inl hne))]
    have h2 : taskClient oracle wSt id = taskClient oracle s2.world id := by
      simp only [taskClient, hwSt_def, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hslot_ne id 1 0 hid (by decide) (by decide) (Or.inl hne)),
        hwCli_def, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hslot_ne id 0 0 hid (by decide) (by decide) (Or.inl hne)),
        hwNxt_def, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hcol.scalar_ne_task 5 id 0 (by simp [isScalarSlot]) (by decide))]
    rw [← htail.client_eq id hid, h1, ← hs3_sol.client_eq id hid]
    exact h2.trans (hsol2.client_eq id hid).symm
  · -- other state unchanged
    intro id hid hne
    have h1 : taskState oracle wEsc id = taskState oracle s3.world id := by
      simp only [hwEsc_def, taskState, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hslot_ne id 2 1 hid (by decide) (by decide) (Or.inl hne))]
    have h2 : taskState oracle wSt id = taskState oracle s2.world id := by
      simp only [taskState, hwSt_def, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hslot_ne id 1 1 hid (by decide) (by decide) (Or.inl hne)),
        hwCli_def, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hslot_ne id 0 1 hid (by decide) (by decide) (Or.inl hne)),
        hwNxt_def, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hcol.scalar_ne_task 5 id 1 (by simp [isScalarSlot]) (by decide))]
    rw [← htail.state_eq id hid, h1, ← hs3_sol.state_eq id hid]
    exact h2.trans (hsol2.state_eq id hid).symm
  · -- other escrow unchanged
    intro id hid hne
    have h1 : taskEscrow oracle wEsc id = taskEscrow oracle s3.world id := by
      simp only [hwEsc_def, taskEscrow, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hslot_ne id 2 2 hid (by decide) (by decide) (Or.inl hne))]
    have h2 : taskEscrow oracle wSt id = taskEscrow oracle s2.world id := by
      simp only [taskEscrow, hwSt_def, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hslot_ne id 1 2 hid (by decide) (by decide) (Or.inl hne)),
        hwCli_def, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hslot_ne id 0 2 hid (by decide) (by decide) (Or.inl hne)),
        hwNxt_def, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hcol.scalar_ne_task 5 id 2 (by simp [isScalarSlot]) (by decide))]
    rw [← htail.escrow_eq id hid, h1, ← hs3_sol.escrow_eq id hid]
    exact h2.trans (hsol2.escrow_eq id hid).symm
  · -- other bond unchanged
    intro id hid hne
    have h1 : taskBond oracle wEsc id = taskBond oracle s3.world id := by
      simp only [hwEsc_def, taskBond, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hslot_ne id 2 11 hid (by decide) (by decide) (Or.inl hne))]
    have h2 : taskBond oracle wSt id = taskBond oracle s2.world id := by
      simp only [taskBond, hwSt_def, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hslot_ne id 1 11 hid (by decide) (by decide) (Or.inl hne)),
        hwCli_def, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hslot_ne id 0 11 hid (by decide) (by decide) (Or.inl hne)),
        hwNxt_def, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hcol.scalar_ne_task 5 id 11 (by simp [isScalarSlot]) (by decide))]
    rw [← htail.bond_eq id hid, h1, ← hs3_sol.bond_eq id hid]
    exact h2.trans (hsol2.bond_eq id hid).symm
  · -- withdrawable unchanged
    intro a ha
    have h1 : withdrawableVal oracle wEsc a = withdrawableVal oracle s3.world a := by
      simp only [hwEsc_def, withdrawableVal, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hcol.withdrawable_ne_task a oldNext 2 (by decide)).symm]
    have h2 : withdrawableVal oracle wSt a = withdrawableVal oracle s2.world a := by
      simp only [withdrawableVal, hwSt_def, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hcol.withdrawable_ne_task a oldNext 1 (by decide)).symm,
        hwCli_def, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hcol.withdrawable_ne_task a oldNext 0 (by decide)).symm,
        hwNxt_def, modifyPhysicalSlots_single_preserves_other _ _ _ _
        (hcol.scalar_ne_withdrawable 5 a (by simp [isScalarSlot]))]
    rw [← htail.withdrawable_eq a ha, h1, ← hs3_sol.withdrawable_eq a ha]
    exact h2.trans (hsol2.withdrawable_eq a ha).symm

/-- `createTask` real `executeBody` theorem (payable): requires `msgValue ≤ maxEscrowVal < 2^128`
    and `nextTaskId + 1 < 2^64`; allocates task `oldNext` in `Open (0)` state with exact
    `escrowWei := msgValue` and `client := sender`, incrementing `nextTaskId` by 1. -/
theorem createTask_success_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 22).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hsuc : result.success = true) :
    let oldNext := nextTaskIdVal before
    before.msgValue.val ≤ maxEscrowVal before ∧
    before.msgValue.val < 2 ^ 128 ∧
    oldNext + 1 < 2 ^ 64 ∧
    nextTaskIdVal result.world = oldNext + 1 ∧
    taskClient oracle result.world oldNext = before.sender.val ∧
    taskState oracle result.world oldNext = 0 ∧
    taskEscrow oracle result.world oldNext = before.msgValue.val ∧
    (∀ id, id < 2 ^ 64 → id ≠ oldNext → taskClient oracle result.world id = taskClient oracle before id) ∧
    (∀ id, id < 2 ^ 64 → id ≠ oldNext → taskState oracle result.world id = taskState oracle before id) ∧
    (∀ id, id < 2 ^ 64 → id ≠ oldNext → taskEscrow oracle result.world id = taskEscrow oracle before id) ∧
    (∀ id, id < 2 ^ 64 → id ≠ oldNext → taskBond oracle result.world id = taskBond oracle before id) ∧
    (∀ a, a < 2 ^ 160 → withdrawableVal oracle result.world a = withdrawableVal oracle before a) ∧
    result.world.selfBalance = before.selfBalance :=
  createTask_core_spec oracle hcol (beginTransaction before)
    (initDenoteState (beginTransaction before) bindings byteCalls immutables) result hexec hsuc

/-- `createTask` ALWAYS reverts when `msg.value > maxEscrowWei`. -/
theorem createTask_reverts_if_escrow_exceeds_max (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hgt : maxEscrowVal before < before.msgValue.val)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 22).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hfail : result.success = false := by
    cases hs : result.success with
    | false => rfl
    | true =>
      have hspec := createTask_success_spec oracle hcol before bindings result hexec hs
      omega
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-! ### Section 6.8: `challengeTask` (Payable, `3 → 5`, Locks Exact `bondWei := msgValue`) -/

private theorem challengeTask_split0 :
    (escrowFn 31).body = (escrowFn 31).body.take 8 ++ (escrowFn 31).body.drop 8 :=
  (List.take_append_drop 8 _).symm

private theorem challengeTask_pre8 :
    (escrowFn 31).body.take 8 =
      [ .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty],
        .letVar "_verity_slice_tmp_0" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_0") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_1" (.structMember "_tasks" (.param "taskId") "state"),
        .ite (.lt (.localVar "_verity_slice_tmp_1") (.literal 9)) [] [.panicCode (.literal 33)],
        .letVar "_verity_slice_tmp_2" (.bitAnd (.localVar "_verity_slice_tmp_1") (.literal 255)),
        .letVar "_verity_slice_tmp_3" (.logicalNot (.eq (.localVar "_verity_slice_tmp_2") (.literal 3))),
        .ite (.localVar "_verity_slice_tmp_3") [.requireError (.literal 0) "InvalidStatus" []] [] ] := rfl

private theorem challengeTask_split1 :
    (escrowFn 31).body.drop 8 =
      ((escrowFn 31).body.drop 8).take 20 ++
      ([ .letVar "_verity_slice_tmp_16" (.gt (.localVar "bond") (.literal u128Mask)),
         .ite (.localVar "_verity_slice_tmp_16") [.requireError (.literal 0) "BadBond" []] [],
         .letVar "_verity_slice_tmp_17" (.logicalNot (.eq .msgValue (.localVar "bond"))),
         .ite (.localVar "_verity_slice_tmp_17") [.requireError (.literal 0) "BadBond" []] [] ] ++
       (((escrowFn 31).body.drop 32).take 1 ++
        ([ .letVar "_verity_slice_tmp_18" (.bitAnd (.localVar "bond") (.literal u128Mask)),
           .letVar "_verity_slice_tmp_19" (.localVar "_verity_slice_tmp_18"),
           .setStructMember "_tasks" (.param "taskId") "bondWei" (.bitAnd (.localVar "_verity_slice_tmp_19") (.literal u128Mask)) ] ++
         (((escrowFn 31).body.drop 36).take 7 ++
          (.setStructMember "_tasks" (.param "taskId") "state" (.literal 5) :: (escrowFn 31).body.drop 44))))) := rfl

private theorem challengeTask_mid1_inert :
    isSolvencyInertList (((escrowFn 31).body.drop 8).take 20) = true ∧
    noEarlyExitList (((escrowFn 31).body.drop 8).take 20) = true ∧
    varUnmodifiedList "taskId" (((escrowFn 31).body.drop 8).take 20) = true := by decide

private theorem challengeTask_mid2_inert :
    isSolvencyInertList (((escrowFn 31).body.drop 32).take 1) = true ∧
    noEarlyExitList (((escrowFn 31).body.drop 32).take 1) = true ∧
    varUnmodifiedList "taskId" (((escrowFn 31).body.drop 32).take 1) = true ∧
    varUnmodifiedList "bond" (((escrowFn 31).body.drop 32).take 1) = true := by decide

private theorem challengeTask_mid3_inert :
    isSolvencyInertList (((escrowFn 31).body.drop 36).take 7) = true ∧
    noEarlyExitList (((escrowFn 31).body.drop 36).take 7) = true ∧
    varUnmodifiedList "taskId" (((escrowFn 31).body.drop 36).take 7) = true := by decide

private theorem challengeTask_tail_inert :
    isSolvencyInertList ((escrowFn 31).body.drop 44) = true := by decide

/-- Unified `challengeTask(taskId)` kernel (payable): requires existing `Verified (3)` task,
    enforces `msgValue = bond < 2^128`, writes `bondWei := msgValue` and `state := 5`
    (`Challenged`), preserving all escrows, withdrawables, other tasks, and `selfBalance`. -/
private theorem challengeTask_core_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (initWorld : Verity.ContractState) (s : DenoteState) (result : FrameResult)
    (htid_lt : lookupValue s.bindings "taskId" < 2 ^ 64)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s (escrowFn 31).body) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue s.bindings "taskId"
    taskClient oracle s.world tid ≠ 0 ∧
    taskState oracle s.world tid = 3 ∧
    s.world.msgValue.val < 2 ^ 128 ∧
    taskState oracle result.world tid = 5 ∧
    taskBond oracle result.world tid = s.world.msgValue.val ∧
    (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle result.world id = taskState oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → id ≠ tid → taskBond oracle result.world id = taskBond oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskClient oracle result.world id = taskClient oracle s.world id) ∧
    (∀ id, id < 2 ^ 64 → taskEscrow oracle result.world id = taskEscrow oracle s.world id) ∧
    (∀ a, a < 2 ^ 160 → withdrawableVal oracle result.world a = withdrawableVal oracle s.world a) ∧
    nextTaskIdVal result.world = nextTaskIdVal s.world ∧
    result.world.selfBalance = s.world.selfBalance := by
  intro tid
  rw [challengeTask_split0, challengeTask_pre8] at hexec
  simp only [List.cons_append, List.nil_append] at hexec
  have hnr := nonReverting_of_finishFrame_success hexec hsuc
  obtain ⟨_, hs0⟩ := step_u64_abi_guard hnr
  rw [hs0] at hexec hnr
  obtain ⟨hc_ne0, hst3, b1, hb1_other, hs1⟩ := step_task_exists_and_state_eq
    (tidExpr := .param "taskId") (tid := tid) (expectedState := 3) (by decide) rfl
    (fun x => by simp only [evalExpr_param]; rw [lookup_bind_other' _ _ _ _ (by simp)]) hnr
  rw [hs1] at hexec hnr
  have htid1 : lookupValue b1 "taskId" = tid := hb1_other "taskId" (by simp) (by simp) (by simp) (by simp)
  rw [challengeTask_split1] at hexec hnr
  obtain ⟨sM1, hm1_eq, hm1_sol, hm1_ctx, hm1_var⟩ := step_inert_prefix hcol
    challengeTask_mid1_inert.1 challengeTask_mid1_inert.2.1 hnr
  rw [hm1_eq] at hexec hnr
  simp only [List.cons_append, List.nil_append] at hexec hnr
  have htid_m1 : lookupValue sM1.bindings "taskId" = tid := by
    rw [hm1_var "taskId" challengeTask_mid1_inert.2.2, htid1]
  -- Bond bounds & exact msgValue == bond check [28..31]
  let bondVal := lookupValue sM1.bindings "bond"
  have hev16 : evalExpr oracle escrowFields sM1 (.gt (.localVar "bond") (.literal u128Mask)) =
      some (boolWord (decide (bondVal > u128Mask))) := by
    rw [evalExpr_gt (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _), wordNormalize_lt u128Mask (by decide)]
  rw [step_letVar hev16] at hexec hnr
  obtain ⟨hb16, hs16⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields _ (.localVar "_verity_slice_tmp_16") =
      some (boolWord (decide (bondVal > u128Mask))) by
      simp only [evalExpr_localVar, lookup_bind_same']) hnr
  have hbond_lt128 : bondVal < 2 ^ 128 := by
    by_contra h; have hgt : bondVal > u128Mask := by unfold u128Mask; omega
    simp [hgt, boolWord] at hb16
  rw [hs16] at hexec hnr
  let bM1a := bindValue sM1.bindings "_verity_slice_tmp_16" (boolWord (decide (bondVal > u128Mask)))
  have hbond_1a : lookupValue bM1a "bond" = bondVal := lookup_bind_other' _ _ _ _ (by simp)
  have hmsg_m1 : sM1.world.msgValue.val = s.world.msgValue.val := by rw [hm1_ctx.msgValue_eq]
  have hev17 : evalExpr oracle escrowFields { sM1 with bindings := bM1a }
      (.logicalNot (.eq .msgValue (.localVar "bond"))) =
      some (boolWord (decide (boolWord (decide (s.world.msgValue.val = bondVal)) = 0))) := by
    rw [evalExpr_logicalNot (evalExpr_eq (evalExpr_msgValue _ _ _) (evalExpr_localVar _ _ _ _)),
        hmsg_m1, hbond_1a]
  rw [step_letVar hev17] at hexec hnr
  obtain ⟨hb17, hs17⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields _ (.localVar "_verity_slice_tmp_17") =
      some (boolWord (decide (boolWord (decide (s.world.msgValue.val = bondVal)) = 0))) by
      simp only [evalExpr_localVar, lookup_bind_same']) hnr
  have hmsg_eq_bond : s.world.msgValue.val = bondVal := by by_contra h; simp [h, boolWord] at hb17
  have hmsg_lt128 : s.world.msgValue.val < 2 ^ 128 := by rw [hmsg_eq_bond]; exact hbond_lt128
  rw [hs17] at hexec hnr
  -- Skip [32] (challenger := caller)
  obtain ⟨sM2, hm2_eq, hm2_sol, _, hm2_var⟩ := step_inert_prefix hcol
    challengeTask_mid2_inert.1 challengeTask_mid2_inert.2.1 hnr
  rw [hm2_eq] at hexec hnr
  have htid_m2 : lookupValue sM2.bindings "taskId" = tid := by
    rw [hm2_var "taskId" challengeTask_mid2_inert.2.2.1,
        lookup_bind_other' _ _ "taskId" _ (by simp),
        lookup_bind_other' _ _ "taskId" _ (by simp), htid_m1]
  have hbond_m2 : lookupValue sM2.bindings "bond" = s.world.msgValue.val := by
    rw [hm2_var "bond" challengeTask_mid2_inert.2.2.2,
        lookup_bind_other' _ _ "bond" _ (by simp), hbond_1a, hmsg_eq_bond]
  -- Write bondWei := msgValue [33..35]
  have hmsg_m : (Uint256.and (Uint256.ofNat s.world.msgValue.val) (Uint256.ofNat u128Mask)).val =
      s.world.msgValue.val := bitAnd_u128Mask_eq hmsg_lt128
  rw [step_letVar (show evalExpr oracle escrowFields sM2 (.bitAnd (.localVar "bond") (.literal u128Mask)) =
    some s.world.msgValue.val by
    rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
        wordNormalize_lt u128Mask (by decide), hbond_m2, hmsg_m])] at hexec hnr
  let bM2a := bindValue sM2.bindings "_verity_slice_tmp_18" s.world.msgValue.val
  rw [step_letVar (show evalExpr oracle escrowFields { sM2 with bindings := bM2a }
    (.localVar "_verity_slice_tmp_18") = some s.world.msgValue.val by
    simp only [evalExpr_localVar, bM2a, lookup_bind_same'])] at hexec hnr
  let bM2b := bindValue bM2a "_verity_slice_tmp_19" s.world.msgValue.val
  have htid_2b : lookupValue bM2b "taskId" = tid := by
    dsimp only [bM2b, bM2a]
    rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), htid_m2]
  rw [state_bindings_eq_setWB sM2 bM2b] at hexec hnr
  rw [step_setTaskBond_wb
    (show evalExpr oracle escrowFields (setWB sM2 sM2.world bM2b) (.param "taskId") = some tid by
      simp only [evalExpr_param, setWB_bindings, htid_2b])
    (show evalExpr oracle escrowFields (setWB sM2 sM2.world bM2b)
      (.bitAnd (.localVar "_verity_slice_tmp_19") (.literal u128Mask)) = some s.world.msgValue.val by
      rw [evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _),
          wordNormalize_lt u128Mask (by decide), setWB_bindings,
          show lookupValue bM2b "_verity_slice_tmp_19" = _ from lookup_bind_same' _ _ _, hmsg_m])] at hexec hnr
  obtain ⟨wBond, hwBond_def⟩ : ∃ wBond, wBond = sM2.world.modifyPhysicalSlots [taskSlot oracle tid 11]
      (fun current => Uint256.ofNat (packedWordWrite current.val s.world.msgValue.val { offset := 0, width := 128 })) := ⟨_, rfl⟩
  rw [← hwBond_def] at hexec hnr
  -- Skip [36..42] (resolutionDeadline)
  obtain ⟨sM3, hm3_eq, hm3_sol, _, hm3_var⟩ := step_inert_prefix hcol
    challengeTask_mid3_inert.1 challengeTask_mid3_inert.2.1 hnr
  rw [hm3_eq] at hexec
  have htid_m3 : lookupValue sM3.bindings "taskId" = tid := by
    rw [hm3_var "taskId" challengeTask_mid3_inert.2.2, setWB_bindings, htid_2b]
  -- Set state := 5 + inert tail!
  obtain ⟨hfin_st, hfin_ost, hfin_cli, hfin_esc, hfin_bond, hfin_w, hfin_nxt, hfin_bal⟩ :=
    finishFrame_setTaskState_then_inert hcol htid_lt (by decide)
      (show evalExpr oracle escrowFields sM3 (.param "taskId") = some tid by
        simp only [evalExpr_param, htid_m3])
      challengeTask_tail_inert hexec hsuc
  have hsol12 : SolvencyStateEq oracle s.world sM2.world := hm1_sol.trans hm2_sol
  have hwBond_bal : wBond.selfBalance = s.world.selfBalance := by
    rw [hwBond_def]; exact hsol12.selfBalance_eq.symm
  refine ⟨hc_ne0, hst3, hmsg_lt128, hfin_st, ?_, ?_, ?_, ?_, ?_, ?_, ?_,
    hfin_bal.trans (hm3_sol.selfBalance_eq.symm.trans hwBond_bal)⟩
  · -- taskBond tid = msgValue
    have hlt128 : ∀ x, packedWordWrite x s.world.msgValue.val { offset := 0, width := 128 } < 2 ^ 256 :=
      fun _ => (Uint256.or _ _).isLt
    rw [hfin_bond tid htid_lt, ← hm3_sol.bond_eq tid htid_lt]
    change taskBond oracle wBond tid = s.world.msgValue.val
    rw [hwBond_def]
    simp only [taskBond, modifyPhysicalSlots_single_same, Uint256.val_ofNat, Uint256.modulus,
      UINT256_MODULUS, Nat.mod_eq_of_lt (hlt128 _),
      readPacked_packedWordWrite_same _ s.world.msgValue.val { offset := 0, width := 128 } (by decide),
      Nat.mod_eq_of_lt hmsg_lt128]
  · intro id hid hne
    rw [hfin_ost id hid hne, ← hm3_sol.state_eq id hid]
    have hne_s : taskSlot oracle tid 11 ≠ taskSlot oracle id 1 := fun h =>
      (by decide : (11 : Nat) ≠ 1) (hcol.task_inj tid id 11 1 (by decide) (by decide) h).2
    have hstep : taskState oracle (setWB sM2 wBond bM2b).world id = taskState oracle sM2.world id := by
      simp only [setWB_world, hwBond_def, taskState, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_s]
    exact hstep.trans (hsol12.state_eq id hid).symm
  · intro id hid hne
    rw [hfin_bond id hid, ← hm3_sol.bond_eq id hid]
    have hne_s : taskSlot oracle tid 11 ≠ taskSlot oracle id 11 := by
      intro hEq
      have h1 := (hcol.task_inj tid id 11 11 (by decide) (by decide) hEq).1
      rw [Nat.mod_eq_of_lt htid_lt, Nat.mod_eq_of_lt hid] at h1
      exact hne h1.symm
    have hstep : taskBond oracle (setWB sM2 wBond bM2b).world id = taskBond oracle sM2.world id := by
      simp only [setWB_world, hwBond_def, taskBond, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_s]
    exact hstep.trans (hsol12.bond_eq id hid).symm
  · intro id hid
    rw [hfin_cli id hid, ← hm3_sol.client_eq id hid]
    have hne_s : taskSlot oracle tid 11 ≠ taskSlot oracle id 0 := fun h =>
      (by decide : (11 : Nat) ≠ 0) (hcol.task_inj tid id 11 0 (by decide) (by decide) h).2
    have hstep : taskClient oracle (setWB sM2 wBond bM2b).world id = taskClient oracle sM2.world id := by
      simp only [setWB_world, hwBond_def, taskClient, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_s]
    exact hstep.trans (hsol12.client_eq id hid).symm
  · intro id hid
    rw [hfin_esc id hid, ← hm3_sol.escrow_eq id hid]
    have hne_s : taskSlot oracle tid 11 ≠ taskSlot oracle id 2 := fun h =>
      (by decide : (11 : Nat) ≠ 2) (hcol.task_inj tid id 11 2 (by decide) (by decide) h).2
    have hstep : taskEscrow oracle (setWB sM2 wBond bM2b).world id = taskEscrow oracle sM2.world id := by
      simp only [setWB_world, hwBond_def, taskEscrow, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_s]
    exact hstep.trans (hsol12.escrow_eq id hid).symm
  · intro a ha
    rw [hfin_w a ha, ← hm3_sol.withdrawable_eq a ha]
    have hne_s : taskSlot oracle tid 11 ≠ withdrawableSlot oracle a :=
      (hcol.withdrawable_ne_task a tid 11 (by decide)).symm
    have hstep : withdrawableVal oracle (setWB sM2 wBond bM2b).world a = withdrawableVal oracle sM2.world a := by
      simp only [setWB_world, hwBond_def, withdrawableVal, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_s]
    exact hstep.trans (hsol12.withdrawable_eq a ha).symm
  · rw [hfin_nxt, ← hm3_sol.nextTaskId_eq]
    have hne_s : taskSlot oracle tid 11 ≠ 5 :=
      (hcol.scalar_ne_task 5 tid 11 (by simp [isScalarSlot]) (by decide)).symm
    have hstep : nextTaskIdVal (setWB sM2 wBond bM2b).world = nextTaskIdVal sM2.world := by
      simp only [setWB_world, hwBond_def, nextTaskIdVal, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_s]
    exact hstep.trans hsol12.nextTaskId_eq.symm

/-- `challengeTask(taskId)` real `executeBody` theorem (payable): requires existing `Verified (3)`
    task, enforces `msgValue < 2^128` matching required bond, sets `bondWei := msgValue` and
    `state := 5` (`Challenged`), and leaves all escrows/withdrawables untouched. -/
theorem challengeTask_success_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (htid_lt : lookupValue bindings "taskId" < 2 ^ 64)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 31).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue bindings "taskId"
    taskClient oracle before tid ≠ 0 ∧
    taskState oracle before tid = 3 ∧
    before.msgValue.val < 2 ^ 128 ∧
    taskState oracle result.world tid = 5 ∧
    taskBond oracle result.world tid = before.msgValue.val ∧
    (∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle result.world id = taskState oracle before id) ∧
    (∀ id, id < 2 ^ 64 → id ≠ tid → taskBond oracle result.world id = taskBond oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskClient oracle result.world id = taskClient oracle before id) ∧
    (∀ id, id < 2 ^ 64 → taskEscrow oracle result.world id = taskEscrow oracle before id) ∧
    (∀ a, a < 2 ^ 160 → withdrawableVal oracle result.world a = withdrawableVal oracle before a) ∧
    nextTaskIdVal result.world = nextTaskIdVal before ∧
    result.world.selfBalance = before.selfBalance :=
  challengeTask_core_spec oracle hcol (beginTransaction before)
    (initDenoteState (beginTransaction before) bindings byteCalls immutables) result htid_lt hexec hsuc

/-- `challengeTask(taskId)` ALWAYS reverts when task does not exist or `state ≠ Verified (3)`. -/
theorem challengeTask_reverts_if_not_verified (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (htid_lt : lookupValue bindings "taskId" < 2 ^ 64)
    (hguard : taskClient oracle before (lookupValue bindings "taskId") = 0 ∨
              taskState oracle before (lookupValue bindings "taskId") ≠ 3)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 31).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hfail : result.success = false := by
    cases hs : result.success with
    | false => rfl
    | true =>
      have hspec := challengeTask_success_spec oracle hcol before bindings result htid_lt hexec hs
      rcases hguard with hc | hst
      · exact False.elim (hspec.1 hc)
      · exact False.elim (hst hspec.2.1)
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-! ### Section 6.9: `expireTask(taskId)` (`{0,1,2,7} → 6`, Exact `client += escrow` Refund) -/

private def iteElse : Stmt → List Stmt | .ite _ _ e => e | _ => []

private def expThenBranch : List Stmt := iteThen ((escrowFn 35).body[10]'(by decide))
private def expElseBranch : List Stmt := iteElse ((escrowFn 35).body[10]'(by decide))
private def expTimeoutBranch : List Stmt := iteThen (expElseBranch[4]'(by decide))

private theorem expireTask_split0 :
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
        .ite (.localVar "_verity_slice_tmp_4") expThenBranch expElseBranch ] ++
      (escrowFn 35).body.drop 11 := rfl

private theorem expireTask_else_split :
    expElseBranch =
      [ .letVar "_verity_slice_tmp_6" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 2)),
        .letVar "_verity_slice_tmp_7" (.localVar "_verity_slice_tmp_6"),
        .ite (.localVar "_verity_slice_tmp_6") [] [.assignVar "_verity_slice_tmp_7" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 7))],
        .letVar "_verity_slice_tmp_8" (.localVar "_verity_slice_tmp_7"),
        .ite (.localVar "_verity_slice_tmp_8") expTimeoutBranch [.requireError (.literal 0) "InvalidStatus" []] ] := rfl

private theorem expireTask_branches_inert :
    isSolvencyInertList expThenBranch = true ∧
    noEarlyExitList expThenBranch = true ∧
    varUnmodifiedList "taskId" expThenBranch = true ∧
    noEarlyExitList expElseBranch = true ∧
    isSolvencyInertList expTimeoutBranch = true ∧
    noEarlyExitList expTimeoutBranch = true ∧
    varUnmodifiedList "taskId" expTimeoutBranch = true := by decide

private theorem expireTask_split1 :
    (escrowFn 35).body.drop 11 =
      .letVar "escrow" (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)) ::
      (((escrowFn 35).body.drop 12).take 7 ++
       (.setStructMember "_tasks" (.param "taskId") "state" (.literal 6) ::
        .letVar "_verity_slice_tmp_26" (.structMember "_tasks" (.param "taskId") "client") ::
        .letVar "_verity_slice_tmp_28" (.localVar "escrow") ::
        .letVar "_verity_slice_tmp_27" (.bitAnd (.localVar "_verity_slice_tmp_26") (.literal addrMask)) ::
        .letVar "_verity_slice_tmp_29" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_27") "__solidity_value") ::
        .letVar "_verity_slice_tmp_30" (.literal 0) ::
        .ite (.lt (.add (.localVar "_verity_slice_tmp_29") (.localVar "_verity_slice_tmp_28")) (.localVar "_verity_slice_tmp_29"))
          [.panic .arithmeticOverflow]
          [.assignVar "_verity_slice_tmp_30" (.add (.localVar "_verity_slice_tmp_29") (.localVar "_verity_slice_tmp_28"))] ::
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_27") "__solidity_value" (.localVar "_verity_slice_tmp_30") ::
        (escrowFn 35).body.drop 27)) := rfl

private theorem expireTask_mid_inert :
    isSolvencyInertList (((escrowFn 35).body.drop 12).take 7) = true ∧
    noEarlyExitList (((escrowFn 35).body.drop 12).take 7) = true ∧
    varUnmodifiedList "taskId" (((escrowFn 35).body.drop 12).take 7) = true ∧
    varUnmodifiedList "escrow" (((escrowFn 35).body.drop 12).take 7) = true := by decide

private theorem expireTask_tail_inert :
    isSolvencyInertList ((escrowFn 35).body.drop 27) = true := by decide

/-- Unified `expireTask(taskId)` kernel: enforces `client ≠ 0` and
    `state ∈ {Open (0), Claimed (1), Submitted (2), Approved (7)}` (zero-bond active states),
    transitions `state → 6` (`Resolved`), and credits exact `escrow` to `withdrawable[client]`. -/
private theorem expireTask_core_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (initWorld : Verity.ContractState) (s : DenoteState) (result : FrameResult)
    (htid_lt : lookupValue s.bindings "taskId" < 2 ^ 64)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s (escrowFn 35).body) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue s.bindings "taskId"
    let client := taskClient oracle s.world tid
    let escrow := taskEscrow oracle s.world tid
    client ≠ 0 ∧
    (taskState oracle s.world tid = 0 ∨ taskState oracle s.world tid = 1 ∨
     taskState oracle s.world tid = 2 ∨ taskState oracle s.world tid = 7) ∧
    ∃ wPre wState wEnd,
      SolvencyStateEq oracle s.world wPre ∧
      wState = wPre.modifyPhysicalSlots [taskSlot oracle tid 1]
        (fun current => Uint256.ofNat (packedWordWrite current.val 6 { offset := 160, width := 8 })) ∧
      CreditsApplied oracle wState wEnd [(client, escrow)] ∧
      SolvencyStateEq oracle wEnd result.world := by
  intro tid client escrow
  rw [expireTask_split0] at hexec
  simp only [List.cons_append, List.nil_append] at hexec
  have hnr := nonReverting_of_finishFrame_success hexec hsuc
  obtain ⟨_, hs0⟩ := step_u64_abi_guard hnr
  rw [hs0] at hexec hnr
  have hcm : (Uint256.and (Uint256.ofNat client) (Uint256.ofNat addrMask)).val = client :=
    bitAnd_addrMask_eq (taskClient_lt oracle s.world tid)
  have hev0 : evalExpr oracle escrowFields s
      (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)) =
      some (boolWord (decide (client = 0))) := by
    rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_structMember_tasks_client oracle s _ tid rfl)
      (evalExpr_literal _ _ _ _)) (evalExpr_literal _ _ _ _),
      wordNormalize_lt addrMask (by decide), wordNormalize_lt 0 (by decide), hcm]
  rw [step_letVar hev0] at hexec hnr
  let b1 := bindValue s.bindings "_verity_slice_tmp_0" (boolWord (decide (client = 0)))
  obtain ⟨hb0, hs1⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields { s with bindings := b1 } (.localVar "_verity_slice_tmp_0") =
      some (boolWord (decide (client = 0))) by simp only [evalExpr_localVar, b1, lookup_bind_same']) hnr
  have hc_ne0 : client ≠ 0 := by intro h; simp [h, boolWord] at hb0
  rw [hs1] at hexec hnr
  have htid1 : lookupValue b1 "taskId" = tid := lookup_bind_other' _ _ _ _ (by simp)
  let st := taskState oracle s.world tid
  have hst_m : (Uint256.and (Uint256.ofNat st) (Uint256.ofNat 255)).val = st :=
    bitAnd_u8Mask_eq (taskState_lt oracle s.world tid)
  rw [step_letVar (evalExpr_structMember_tasks_state oracle { s with bindings := b1 } _ tid
    (by simp only [evalExpr_param, htid1]))] at hexec hnr
  let b2 := bindValue b1 "_verity_slice_tmp_1" st
  obtain ⟨_, hs2⟩ := step_ite_panicCode
    (evalExpr_lt (evalExpr_localVar oracle escrowFields { s with bindings := b2 } "_verity_slice_tmp_1")
      (evalExpr_literal oracle escrowFields { s with bindings := b2 } 9)) hnr
  rw [hs2] at hexec hnr
  rw [step_letVar (show evalExpr oracle escrowFields { s with bindings := b2 } (.localVar "_verity_slice_tmp_1") =
    some st by simp only [evalExpr_localVar, b2, lookup_bind_same'])] at hexec hnr
  let b3 := bindValue b2 "stateAtExpiry" st
  have hst_b3 : lookupValue b3 "stateAtExpiry" = st := lookup_bind_same' _ _ _
  have htid_b3 : lookupValue b3 "taskId" = tid := by
    dsimp only [b3, b2]; rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), htid1]
  let v2 := boolWord (decide (st = 0))
  rw [step_letVar (show evalExpr oracle escrowFields { s with bindings := b3 }
    (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 0)) = some v2 by
    rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _)) (evalExpr_literal _ _ _ _),
        wordNormalize_lt 255 (by decide), wordNormalize_lt 0 (by decide), hst_b3, hst_m])] at hexec hnr
  let b4 := bindValue b3 "_verity_slice_tmp_2" v2
  rw [step_letVar (show evalExpr oracle escrowFields { s with bindings := b4 } (.localVar "_verity_slice_tmp_2") = some v2 by
    simp only [evalExpr_localVar, b4, lookup_bind_same'])] at hexec hnr
  let b5 := bindValue b4 "_verity_slice_tmp_3" v2
  -- Evaluate short-circuit `st == 0 || st == 1` and the big branch `ite _4 expThen expElse`
  have hpost_branch :
      (st = 0 ∨ st = 1 ∨ st = 2 ∨ st = 7) ∧
      ∃ sAfter,
        execStmtList oracle escrowFields { s with bindings := b5 }
          (.ite (.localVar "_verity_slice_tmp_2") [] [.assignVar "_verity_slice_tmp_3" (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 1))] ::
           .letVar "_verity_slice_tmp_4" (.localVar "_verity_slice_tmp_3") ::
           .ite (.localVar "_verity_slice_tmp_4") expThenBranch expElseBranch ::
           (escrowFn 35).body.drop 11) =
          execStmtList oracle escrowFields sAfter ((escrowFn 35).body.drop 11) ∧
        SolvencyStateEq oracle s.world sAfter.world ∧
        lookupValue sAfter.bindings "taskId" = tid := by
    have hv2_b5 : evalExpr oracle escrowFields { s with bindings := b5 } (.localVar "_verity_slice_tmp_2") = some v2 := by
      simp only [evalExpr_localVar, b5, b4]
      rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_same']
    have hst_b5 : lookupValue b5 "stateAtExpiry" = st := by
      dsimp only [b5, b4]; rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), hst_b3]
    have htid_b5 : lookupValue b5 "taskId" = tid := by
      dsimp only [b5, b4]; rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), htid_b3]
    by_cases hst0 : st = 0
    · have hv2_1 : v2 = 1 := by simp [v2, hst0, boolWord]
      rw [step_ite_empty_then_assign (ev := 0) (by rw [hv2_b5, hv2_1]) (fun h => by simp at h)] at hnr ⊢
      simp only [ne_eq, one_ne_zero, not_false_eq_true, ↓reduceIte] at hnr ⊢
      rw [step_letVar (show evalExpr oracle escrowFields { s with bindings := b5 } (.localVar "_verity_slice_tmp_3") = some 1 by
        simp only [evalExpr_localVar, b5, lookup_bind_same', hv2_1])] at hnr ⊢
      let b6 := bindValue b5 "_verity_slice_tmp_4" 1
      rw [execStmtList_ite_true_append
        (show evalExpr oracle escrowFields { s with bindings := b6 } (.localVar "_verity_slice_tmp_4") = some 1 by
          simp only [evalExpr_localVar, b6, lookup_bind_same'])
        (by decide) expireTask_branches_inert.2.1] at hnr ⊢
      obtain ⟨sA, ha_eq, ha_sol, _, ha_var⟩ := step_inert_prefix hcol
        expireTask_branches_inert.1 expireTask_branches_inert.2.1 hnr
      exact ⟨Or.inl hst0, sA, ha_eq, ha_sol, by
        rw [ha_var "taskId" expireTask_branches_inert.2.2.1, lookup_bind_other' _ _ "taskId" _ (by simp), htid_b5]⟩
    · have hv2_0 : v2 = 0 := by simp [v2, hst0, boolWord]
      let v3 := boolWord (decide (st = 1))
      have hev_st1 : evalExpr oracle escrowFields { s with bindings := b5 }
          (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 1)) = some v3 := by
        rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _)) (evalExpr_literal _ _ _ _),
            wordNormalize_lt 255 (by decide), wordNormalize_lt 1 (by decide), hst_b5, hst_m]
      rw [step_ite_empty_then_assign (ev := v3) (by rw [hv2_b5, hv2_0]) (fun _ => hev_st1)] at hnr ⊢
      simp only [ne_eq, not_true_eq_false, ↓reduceIte] at hnr ⊢
      let b5' := bindValue b5 "_verity_slice_tmp_3" v3
      rw [step_letVar (show evalExpr oracle escrowFields { s with bindings := b5' } (.localVar "_verity_slice_tmp_3") = some v3 by
        simp only [evalExpr_localVar, b5', lookup_bind_same'])] at hnr ⊢
      let b6 := bindValue b5' "_verity_slice_tmp_4" v3
      have htid_b6 : lookupValue b6 "taskId" = tid := by
        dsimp only [b6, b5']; rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), htid_b5]
      have hst_b6 : lookupValue b6 "stateAtExpiry" = st := by
        dsimp only [b6, b5']; rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), hst_b5]
      by_cases hst1 : st = 1
      · have hv3_1 : v3 = 1 := by simp [v3, hst1, boolWord]
        rw [execStmtList_ite_true_append
          (show evalExpr oracle escrowFields { s with bindings := b6 } (.localVar "_verity_slice_tmp_4") = some 1 by
            simp only [evalExpr_localVar, b6, lookup_bind_same', hv3_1])
          (by decide) expireTask_branches_inert.2.1] at hnr ⊢
        obtain ⟨sA, ha_eq, ha_sol, _, ha_var⟩ := step_inert_prefix hcol
          expireTask_branches_inert.1 expireTask_branches_inert.2.1 hnr
        exact ⟨Or.inr (Or.inl hst1), sA, ha_eq, ha_sol, by
          rw [ha_var "taskId" expireTask_branches_inert.2.2.1, htid_b6]⟩
      · have hv3_0 : v3 = 0 := by simp [v3, hst1, boolWord]
        rw [execStmtList_ite_false_append
          (show evalExpr oracle escrowFields { s with bindings := b6 } (.localVar "_verity_slice_tmp_4") = some 0 by
            simp only [evalExpr_localVar, b6, lookup_bind_same', hv3_0])
          expireTask_branches_inert.2.2.2.1] at hnr ⊢
        rw [expireTask_else_split] at hnr ⊢
        simp only [List.cons_append, List.nil_append] at hnr ⊢
        let v6 := boolWord (decide (st = 2))
        rw [step_letVar (show evalExpr oracle escrowFields { s with bindings := b6 }
          (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 2)) = some v6 by
          rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _)) (evalExpr_literal _ _ _ _),
              wordNormalize_lt 255 (by decide), wordNormalize_lt 2 (by decide), hst_b6, hst_m])] at hnr ⊢
        let b7 := bindValue b6 "_verity_slice_tmp_6" v6
        rw [step_letVar (show evalExpr oracle escrowFields { s with bindings := b7 } (.localVar "_verity_slice_tmp_6") = some v6 by
          simp only [evalExpr_localVar, b7, lookup_bind_same'])] at hnr ⊢
        let b8 := bindValue b7 "_verity_slice_tmp_7" v6
        have hv6_b8 : evalExpr oracle escrowFields { s with bindings := b8 } (.localVar "_verity_slice_tmp_6") = some v6 := by
          simp only [evalExpr_localVar, b8, b7]
          rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_same']
        have hst_b8 : lookupValue b8 "stateAtExpiry" = st := by
          dsimp only [b8, b7]; rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), hst_b6]
        have htid_b8 : lookupValue b8 "taskId" = tid := by
          dsimp only [b8, b7]; rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), htid_b6]
        by_cases hst2 : st = 2
        · have hv6_1 : v6 = 1 := by simp [v6, hst2, boolWord]
          rw [step_ite_empty_then_assign (ev := 0) (by rw [hv6_b8, hv6_1]) (fun h => by simp at h)] at hnr ⊢
          simp only [ne_eq, one_ne_zero, not_false_eq_true, ↓reduceIte] at hnr ⊢
          rw [step_letVar (show evalExpr oracle escrowFields { s with bindings := b8 } (.localVar "_verity_slice_tmp_7") = some 1 by
            simp only [evalExpr_localVar, b8, lookup_bind_same', hv6_1])] at hnr ⊢
          let b9 := bindValue b8 "_verity_slice_tmp_8" 1
          rw [execStmtList_ite_true_append
            (show evalExpr oracle escrowFields { s with bindings := b9 } (.localVar "_verity_slice_tmp_8") = some 1 by
              simp only [evalExpr_localVar, b9, lookup_bind_same'])
            (by decide) expireTask_branches_inert.2.2.2.2.2.1] at hnr ⊢
          obtain ⟨sA, ha_eq, ha_sol, _, ha_var⟩ := step_inert_prefix hcol
            expireTask_branches_inert.2.2.2.2.1 expireTask_branches_inert.2.2.2.2.2.1 hnr
          exact ⟨Or.inr (Or.inr (Or.inl hst2)), sA, ha_eq, ha_sol, by
            rw [ha_var "taskId" expireTask_branches_inert.2.2.2.2.2.2,
                lookup_bind_other' _ _ "taskId" _ (by simp), htid_b8]⟩
        · have hv6_0 : v6 = 0 := by simp [v6, hst2, boolWord]
          let v7 := boolWord (decide (st = 7))
          have hev_st7 : evalExpr oracle escrowFields { s with bindings := b8 }
              (.eq (.bitAnd (.localVar "stateAtExpiry") (.literal 255)) (.literal 7)) = some v7 := by
            rw [evalExpr_eq (evalExpr_bitAnd (evalExpr_localVar _ _ _ _) (evalExpr_literal _ _ _ _)) (evalExpr_literal _ _ _ _),
                wordNormalize_lt 255 (by decide), wordNormalize_lt 7 (by decide), hst_b8, hst_m]
          rw [step_ite_empty_then_assign (ev := v7) (by rw [hv6_b8, hv6_0]) (fun _ => hev_st7)] at hnr ⊢
          simp only [ne_eq, not_true_eq_false, ↓reduceIte] at hnr ⊢
          let b8' := bindValue b8 "_verity_slice_tmp_7" v7
          rw [step_letVar (show evalExpr oracle escrowFields { s with bindings := b8' } (.localVar "_verity_slice_tmp_7") = some v7 by
            simp only [evalExpr_localVar, b8', lookup_bind_same'])] at hnr ⊢
          let b9 := bindValue b8' "_verity_slice_tmp_8" v7
          have htid_b9 : lookupValue b9 "taskId" = tid := by
            dsimp only [b9, b8']; rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), htid_b8]
          by_cases hst7 : st = 7
          · have hv7_1 : v7 = 1 := by simp [v7, hst7, boolWord]
            rw [execStmtList_ite_true_append
              (show evalExpr oracle escrowFields { s with bindings := b9 } (.localVar "_verity_slice_tmp_8") = some 1 by
                simp only [evalExpr_localVar, b9, lookup_bind_same', hv7_1])
              (by decide) expireTask_branches_inert.2.2.2.2.2.1] at hnr ⊢
            obtain ⟨sA, ha_eq, ha_sol, _, ha_var⟩ := step_inert_prefix hcol
              expireTask_branches_inert.2.2.2.2.1 expireTask_branches_inert.2.2.2.2.2.1 hnr
            exact ⟨Or.inr (Or.inr (Or.inr hst7)), sA, ha_eq, ha_sol, by
              rw [ha_var "taskId" expireTask_branches_inert.2.2.2.2.2.2, htid_b9]⟩
          · exfalso
            have hv7_0 : v7 = 0 := by simp [v7, hst7, boolWord]
            have hv8_ev : evalExpr oracle escrowFields { s with bindings := b9 } (.localVar "_verity_slice_tmp_8") = some 0 := by
              simp only [evalExpr_localVar, b9, lookup_bind_same', hv7_0]
            rw [execStmtList_ite_false_append hv8_ev
              (by decide : noEarlyExitList [.requireError (.literal 0) "InvalidStatus" []] = true)] at hnr
            exact execStmtList_requireError_zero_not_nr oracle escrowFields _ "InvalidStatus" [] _ hnr
  obtain ⟨hst_ok, sA, ha_eq, ha_sol, htid_a⟩ := hpost_branch
  rw [ha_eq] at hexec hnr
  -- Step [11..29]: read escrow, skip 7-stmt cleanup, set state := 6, credit client += escrow, inert tail
  rw [expireTask_split1] at hexec hnr
  have hesc_a : taskEscrow oracle sA.world tid = escrow := (ha_sol.escrow_eq tid htid_lt).symm
  have hem : (Uint256.and (Uint256.ofNat escrow) (Uint256.ofNat u128Mask)).val = escrow :=
    bitAnd_u128Mask_eq (taskEscrow_lt oracle s.world tid)
  rw [step_letVar (show evalExpr oracle escrowFields sA
    (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)) = some escrow by
    rw [evalExpr_bitAnd (evalExpr_structMember_tasks_escrowWei oracle sA _ tid (by simp only [evalExpr_param, htid_a]))
        (evalExpr_literal _ _ _ _), wordNormalize_lt u128Mask (by decide), hesc_a, hem])] at hexec hnr
  obtain ⟨sM, hm_eq, hm_sol, _, hm_var⟩ := step_inert_prefix hcol
    expireTask_mid_inert.1 expireTask_mid_inert.2.1 hnr
  rw [hm_eq] at hexec hnr
  have htid_m : lookupValue sM.bindings "taskId" = tid := by
    rw [hm_var "taskId" expireTask_mid_inert.2.2.1, lookup_bind_other' _ _ "taskId" _ (by simp), htid_a]
  have hesc_m : lookupValue sM.bindings "escrow" = escrow := by
    rw [hm_var "escrow" expireTask_mid_inert.2.2.2, lookup_bind_same']
  have hsol_m : SolvencyStateEq oracle s.world sM.world := ha_sol.trans hm_sol
  -- Set state := 6
  rw [← setWB_self sM] at hexec hnr
  rw [step_setTaskState_wb
    (show evalExpr oracle escrowFields (setWB sM sM.world sM.bindings) (.param "taskId") = some tid by
      simp only [evalExpr_param, setWB_bindings, htid_m])
    (evalExpr_literal_lt oracle escrowFields _ (n := 6) (by decide))] at hexec hnr
  obtain ⟨wState, hwState_def⟩ : ∃ wState, wState = sM.world.modifyPhysicalSlots [taskSlot oracle tid 1]
      (fun current => Uint256.ofNat (packedWordWrite current.val 6 { offset := 160, width := 8 })) := ⟨_, rfl⟩
  rw [← hwState_def] at hexec hnr
  -- Credit client += escrow
  have hcli_st : taskClient oracle wState tid = client := by
    rw [hwState_def]
    have hne : taskSlot oracle tid 1 ≠ taskSlot oracle tid 0 := fun h =>
      (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid tid 1 0 (by decide) (by decide) h).2
    simp only [taskClient, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne]
    exact (hsol_m.client_eq tid htid_lt).symm
  have hesc_lt256 : escrow < 2 ^ 256 :=
    Nat.lt_trans (taskEscrow_lt oracle s.world tid) (Nat.pow_lt_pow_right (by decide) (by decide))
  obtain ⟨haddr_lt, hovf, wEnd, bEnd, hwEnd_def, _, hcred_eq⟩ := step_credit_prep_wb
    (vAddrRaw := "_verity_slice_tmp_26") (vAmtSrc := "escrow") (vAmt := "_verity_slice_tmp_28")
    (vMask := "_verity_slice_tmp_27") (vCur := "_verity_slice_tmp_29") (vNew := "_verity_slice_tmp_30")
    (show evalExpr oracle escrowFields (setWB sM wState sM.bindings) (.structMember "_tasks" (.param "taskId") "client") = some client by
      rw [evalExpr_structMember_tasks_client oracle _ _ tid (by simp only [evalExpr_param, setWB_bindings, htid_m]), setWB_world, hcli_st])
    hesc_m hesc_lt256
    (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) hnr
  rw [hcm] at haddr_lt hovf hwEnd_def
  rw [hcred_eq] at hexec
  have htail : SolvencyStateEq oracle wEnd result.world :=
    finishFrame_inert_solvency hcol expireTask_tail_inert hexec hsuc
  exact ⟨hc_ne0, hst_ok, sM.world, wState, wEnd, hsol_m, hwState_def,
    CreditsApplied.cons haddr_lt hovf hwEnd_def (CreditsApplied.nil wEnd), htail⟩

/-- `expireTask(taskId)` real `executeBody` theorem: requires existing task in
    `{Open (0), Claimed (1), Submitted (2), Approved (7)}`, transitions `state → 6` (`Resolved`),
    and credits exact `escrow` to `withdrawable[client]` via `CreditsApplied`. -/
theorem expireTask_success_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (htid_lt : lookupValue bindings "taskId" < 2 ^ 64)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 35).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue bindings "taskId"
    let client := taskClient oracle before tid
    let escrow := taskEscrow oracle before tid
    client ≠ 0 ∧
    (taskState oracle before tid = 0 ∨ taskState oracle before tid = 1 ∨
     taskState oracle before tid = 2 ∨ taskState oracle before tid = 7) ∧
    ∃ wPre wState wEnd,
      SolvencyStateEq oracle before wPre ∧
      wState = wPre.modifyPhysicalSlots [taskSlot oracle tid 1]
        (fun current => Uint256.ofNat (packedWordWrite current.val 6 { offset := 160, width := 8 })) ∧
      CreditsApplied oracle wState wEnd [(client, escrow)] ∧
      SolvencyStateEq oracle wEnd result.world := by
  have hcore := expireTask_core_spec oracle hcol (beginTransaction before)
    (initDenoteState (beginTransaction before) bindings byteCalls immutables) result htid_lt hexec hsuc
  obtain ⟨hc, hst, wPre, wState, wEnd, hwPre, hwSt, hcred, htail⟩ := hcore
  exact ⟨hc, hst, wPre, wState, wEnd,
    (SolvencyStateEq.of_storage_eq (w1 := before) (w2 := beginTransaction before) rfl (fun _ => rfl)).trans hwPre,
    hwSt, hcred, htail⟩

/-- `expireTask(taskId)` ALWAYS reverts on Verified (3), Finalized (4), Challenged (5),
    Resolved (6), DefaultResolved (8), or nonexistent tasks! -/
theorem expireTask_reverts_if_not_expirable (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (htid_lt : lookupValue bindings "taskId" < 2 ^ 64)
    (hguard : taskClient oracle before (lookupValue bindings "taskId") = 0 ∨
              (taskState oracle before (lookupValue bindings "taskId") ≠ 0 ∧
               taskState oracle before (lookupValue bindings "taskId") ≠ 1 ∧
               taskState oracle before (lookupValue bindings "taskId") ≠ 2 ∧
               taskState oracle before (lookupValue bindings "taskId") ≠ 7))
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 35).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hfail : result.success = false := by
    cases hs : result.success with
    | false => rfl
    | true =>
      have hspec := expireTask_success_spec oracle hcol before bindings result htid_lt hexec hs
      rcases hguard with hc | ⟨h0, h1, h2, h7⟩
      · exact False.elim (hspec.1 hc)
      · rcases hspec.2.1 with h | h | h | h
        · exact False.elim (h0 h)
        · exact False.elim (h1 h)
        · exact False.elim (h2 h)
        · exact False.elim (h7 h)
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-! ### Section 6.10: `finalizeTask(taskId)` (`3 → 4`, Exact 3-Way Conservation) -/

private theorem finalizeTask_split0 :
    (escrowFn 34).body = (escrowFn 34).body.take 8 ++ (escrowFn 34).body.drop 8 :=
  (List.take_append_drop 8 _).symm

private theorem finalizeTask_pre8 :
    (escrowFn 34).body.take 8 =
      [ .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty],
        .letVar "_verity_slice_tmp_0" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_0") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_1" (.structMember "_tasks" (.param "taskId") "state"),
        .ite (.lt (.localVar "_verity_slice_tmp_1") (.literal 9)) [] [.panicCode (.literal 33)],
        .letVar "_verity_slice_tmp_2" (.bitAnd (.localVar "_verity_slice_tmp_1") (.literal 255)),
        .letVar "_verity_slice_tmp_3" (.logicalNot (.eq (.localVar "_verity_slice_tmp_2") (.literal 3))),
        .ite (.localVar "_verity_slice_tmp_3") [.requireError (.literal 0) "InvalidStatus" []] [] ] := rfl

private theorem finalizeTask_split1 :
    (escrowFn 34).body.drop 8 =
      [ .letVar "_verity_slice_tmp_4" (.le .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "challengeDeadline") (.literal u64Mask))),
        .ite (.localVar "_verity_slice_tmp_4") [.requireError (.literal 0) "DeadlineNotReached" []] [],
        .letVar "escrow" (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)),
        .letVar "payment" (.bitAnd (.structMember "_tasks" (.param "taskId") "paymentWei") (.literal u128Mask)),
        .letVar "fee" (.bitAnd (.structMember "_tasks" (.param "taskId") "feeWei") (.literal u128Mask)),
        .letVar "_verity_slice_tmp_5" (.literal 0),
        .ite (.lt (.localVar "escrow") (.localVar "payment")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_5" (.sub (.localVar "escrow") (.localVar "payment"))],
        .letVar "_verity_slice_tmp_6" (.localVar "_verity_slice_tmp_5"),
        .letVar "_verity_slice_tmp_7" (.literal 0),
        .ite (.lt (.localVar "_verity_slice_tmp_6") (.localVar "fee")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_7" (.sub (.localVar "_verity_slice_tmp_6") (.localVar "fee"))],
        .letVar "remainder" (.localVar "_verity_slice_tmp_7") ] ++
      (((escrowFn 34).body.drop 19).take 8 ++
       (.setStructMember "_tasks" (.param "taskId") "state" (.literal 4) ::
        .letVar "_verity_slice_tmp_13" (.structMember "_tasks" (.param "taskId") "worker") ::
        .letVar "_verity_slice_tmp_15" (.localVar "payment") ::
        .letVar "_verity_slice_tmp_14" (.bitAnd (.localVar "_verity_slice_tmp_13") (.literal addrMask)) ::
        .letVar "_verity_slice_tmp_16" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_14") "__solidity_value") ::
        .letVar "_verity_slice_tmp_17" (.literal 0) ::
        .ite (.lt (.add (.localVar "_verity_slice_tmp_16") (.localVar "_verity_slice_tmp_15")) (.localVar "_verity_slice_tmp_16")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_17" (.add (.localVar "_verity_slice_tmp_16") (.localVar "_verity_slice_tmp_15"))] ::
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_14") "__solidity_value" (.localVar "_verity_slice_tmp_17") ::
        .letVar "_verity_slice_tmp_18" (.storage "treasury") ::
        .letVar "_verity_slice_tmp_20" (.localVar "fee") ::
        .letVar "_verity_slice_tmp_19" (.bitAnd (.localVar "_verity_slice_tmp_18") (.literal addrMask)) ::
        .letVar "_verity_slice_tmp_21" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_19") "__solidity_value") ::
        .letVar "_verity_slice_tmp_22" (.literal 0) ::
        .ite (.lt (.add (.localVar "_verity_slice_tmp_21") (.localVar "_verity_slice_tmp_20")) (.localVar "_verity_slice_tmp_21")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_22" (.add (.localVar "_verity_slice_tmp_21") (.localVar "_verity_slice_tmp_20"))] ::
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_19") "__solidity_value" (.localVar "_verity_slice_tmp_22") ::
        .letVar "_verity_slice_tmp_23" (.structMember "_tasks" (.param "taskId") "client") ::
        .letVar "_verity_slice_tmp_25" (.localVar "remainder") ::
        .letVar "_verity_slice_tmp_24" (.bitAnd (.localVar "_verity_slice_tmp_23") (.literal addrMask)) ::
        .letVar "_verity_slice_tmp_26" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_24") "__solidity_value") ::
        .letVar "_verity_slice_tmp_27" (.literal 0) ::
        .ite (.lt (.add (.localVar "_verity_slice_tmp_26") (.localVar "_verity_slice_tmp_25")) (.localVar "_verity_slice_tmp_26")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_27" (.add (.localVar "_verity_slice_tmp_26") (.localVar "_verity_slice_tmp_25"))] ::
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_24") "__solidity_value" (.localVar "_verity_slice_tmp_27") ::
        (escrowFn 34).body.drop 49)) := rfl

private theorem finalizeTask_assert_pure :
    isWorldPureList (((escrowFn 34).body.drop 19).take 8) = true ∧
    noEarlyExitList (((escrowFn 34).body.drop 19).take 8) = true ∧
    varUnmodifiedList "taskId" (((escrowFn 34).body.drop 19).take 8) = true ∧
    varUnmodifiedList "payment" (((escrowFn 34).body.drop 19).take 8) = true ∧
    varUnmodifiedList "fee" (((escrowFn 34).body.drop 19).take 8) = true ∧
    varUnmodifiedList "remainder" (((escrowFn 34).body.drop 19).take 8) = true := by decide

private theorem finalizeTask_tail_inert :
    isSolvencyInertList ((escrowFn 34).body.drop 49) = true := by decide

/-- Unified `finalizeTask(taskId)` kernel: enforces `Verified (3)`, `blockTimestamp > challengeDeadline`,
    `payment + fee + remainder = escrow`, sets `state := 4` (`Finalized`), and applies exact
    3-way `CreditsApplied` (`[(worker, payment), (treasury, fee), (client, remainder)]`). -/
private theorem finalizeTask_core_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (initWorld : Verity.ContractState) (s : DenoteState) (result : FrameResult)
    (_htid_lt : lookupValue s.bindings "taskId" < 2 ^ 64)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s (escrowFn 34).body) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue s.bindings "taskId"
    let escrow := taskEscrow oracle s.world tid
    let payment := taskPayment oracle s.world tid
    let fee := taskFee oracle s.world tid
    let remainder := escrow - payment - fee
    taskClient oracle s.world tid ≠ 0 ∧
    taskState oracle s.world tid = 3 ∧
    taskChallengeDeadline oracle s.world tid < s.world.blockTimestamp.val ∧
    payment + fee + remainder = escrow ∧
    ∃ wPre wState wEnd,
      SolvencyStateEq oracle s.world wPre ∧
      wState = wPre.modifyPhysicalSlots [taskSlot oracle tid 1]
        (fun current => Uint256.ofNat (packedWordWrite current.val 4 { offset := 160, width := 8 })) ∧
      CreditsApplied oracle wState wEnd
        [(taskWorker oracle s.world tid, payment),
         (treasuryAddr s.world, fee),
         (taskClient oracle s.world tid, remainder)] ∧
      SolvencyStateEq oracle wEnd result.world := by
  intro tid escrow payment fee remainder
  rw [finalizeTask_split0, finalizeTask_pre8] at hexec
  simp only [List.cons_append, List.nil_append] at hexec
  have hnr := nonReverting_of_finishFrame_success hexec hsuc
  obtain ⟨_, hs0⟩ := step_u64_abi_guard hnr
  rw [hs0] at hexec hnr
  obtain ⟨hc_ne0, hst3, b1, hb1_other, hs1⟩ := step_task_exists_and_state_eq
    (tidExpr := .param "taskId") (tid := tid) (expectedState := 3) (by decide) rfl
    (fun x => by simp only [evalExpr_param]; rw [lookup_bind_other' _ _ _ _ (by simp)]) hnr
  rw [hs1] at hexec hnr
  have htid1 : lookupValue b1 "taskId" = tid := hb1_other "taskId" (by simp) (by simp) (by simp) (by simp)
  rw [finalizeTask_split1] at hexec hnr
  simp only [List.cons_append, List.nil_append] at hexec hnr
  -- Challenge deadline guard [8..9]
  have hcdl_m : (Uint256.and (Uint256.ofNat (taskChallengeDeadline oracle s.world tid)) (Uint256.ofNat u64Mask)).val =
      taskChallengeDeadline oracle s.world tid := bitAnd_u64Mask_eq (readPacked_lt _ _)
  have hev4 : evalExpr oracle escrowFields { s with bindings := b1 }
      (.le .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "challengeDeadline") (.literal u64Mask))) =
      some (boolWord (decide (s.world.blockTimestamp.val ≤ taskChallengeDeadline oracle s.world tid))) := by
    rw [evalExpr_le (evalExpr_blockTimestamp _ _ _)
      (evalExpr_bitAnd (evalExpr_structMember_tasks_challengeDeadline oracle _ _ tid
        (by simp only [evalExpr_param, htid1])) (evalExpr_literal _ _ _ _)),
      wordNormalize_lt u64Mask (by decide), hcdl_m]
  rw [step_letVar hev4] at hexec hnr
  obtain ⟨hb4, hs4⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields _ (.localVar "_verity_slice_tmp_4") =
      some (boolWord (decide (s.world.blockTimestamp.val ≤ taskChallengeDeadline oracle s.world tid))) by
      simp only [evalExpr_localVar, lookup_bind_same']) hnr
  have hcdl_lt : taskChallengeDeadline oracle s.world tid < s.world.blockTimestamp.val := by
    by_contra h; have hle : s.world.blockTimestamp.val ≤ taskChallengeDeadline oracle s.world tid := by omega
    simp [hle, boolWord] at hb4
  rw [hs4] at hexec hnr
  let b2 := bindValue b1 "_verity_slice_tmp_4" (boolWord (decide (s.world.blockTimestamp.val ≤ taskChallengeDeadline oracle s.world tid)))
  have htid2 : lookupValue b2 "taskId" = tid := by rw [lookup_bind_other' _ _ "taskId" _ (by simp), htid1]
  -- Read escrow, payment, fee [10..12]
  have hesc_m : (Uint256.and (Uint256.ofNat escrow) (Uint256.ofNat u128Mask)).val = escrow :=
    bitAnd_u128Mask_eq (taskEscrow_lt oracle s.world tid)
  have hpay_m : (Uint256.and (Uint256.ofNat payment) (Uint256.ofNat u128Mask)).val = payment :=
    bitAnd_u128Mask_eq (readPacked_lt _ _)
  have hfee_m : (Uint256.and (Uint256.ofNat fee) (Uint256.ofNat u128Mask)).val = fee :=
    bitAnd_u128Mask_eq (readPacked_lt _ _)
  rw [step_letVar (show evalExpr oracle escrowFields { s with bindings := b2 }
    (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)) = some escrow by
    rw [evalExpr_bitAnd (evalExpr_structMember_tasks_escrowWei oracle _ _ tid (by simp only [evalExpr_param, htid2]))
        (evalExpr_literal _ _ _ _), wordNormalize_lt u128Mask (by decide), hesc_m])] at hexec hnr
  let b3 := bindValue b2 "escrow" escrow
  have htid3 : lookupValue b3 "taskId" = tid := by rw [lookup_bind_other' _ _ "taskId" _ (by simp), htid2]
  rw [step_letVar (show evalExpr oracle escrowFields { s with bindings := b3 }
    (.bitAnd (.structMember "_tasks" (.param "taskId") "paymentWei") (.literal u128Mask)) = some payment by
    rw [evalExpr_bitAnd (evalExpr_structMember_tasks_paymentWei oracle _ _ tid (by simp only [evalExpr_param, htid3]))
        (evalExpr_literal _ _ _ _), wordNormalize_lt u128Mask (by decide), hpay_m])] at hexec hnr
  let b4 := bindValue b3 "payment" payment
  have htid4 : lookupValue b4 "taskId" = tid := by rw [lookup_bind_other' _ _ "taskId" _ (by simp), htid3]
  rw [step_letVar (show evalExpr oracle escrowFields { s with bindings := b4 }
    (.bitAnd (.structMember "_tasks" (.param "taskId") "feeWei") (.literal u128Mask)) = some fee by
    rw [evalExpr_bitAnd (evalExpr_structMember_tasks_feeWei oracle _ _ tid (by simp only [evalExpr_param, htid4]))
        (evalExpr_literal _ _ _ _), wordNormalize_lt u128Mask (by decide), hfee_m])] at hexec hnr
  let b5 := bindValue b4 "fee" fee
  rw [state_bindings_eq_setWB s b5] at hexec hnr
  -- Two checked subtractions [13..18]: proves payment + fee + remainder = escrow!
  have hesc_lt256 : escrow < 2 ^ 256 :=
    Nat.lt_trans (taskEscrow_lt oracle s.world tid) (Nat.pow_lt_pow_right (by decide) (by decide))
  obtain ⟨hpay_le, b6, hb6_val, hb6_other, hs_sub1⟩ := step_checked_sub
    (vA := "escrow") (vB := "payment") (vOut := "_verity_slice_tmp_5") (vAlias := "_verity_slice_tmp_6")
    (va := escrow) (vb := payment)
    (by dsimp only [b5, b4, b3]; rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), lookup_bind_same'])
    (by dsimp only [b5, b4]; rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_same'])
    hesc_lt256 (by simp) (by simp) hnr
  rw [hs_sub1] at hexec hnr
  obtain ⟨hfee_le, b7, hb7_rem, hb7_other, hs_sub2⟩ := step_checked_sub
    (vA := "_verity_slice_tmp_6") (vB := "fee") (vOut := "_verity_slice_tmp_7") (vAlias := "remainder")
    (va := escrow - payment) (vb := fee)
    hb6_val (by rw [hb6_other "fee" (by simp) (by simp)]; exact lookup_bind_same' _ _ _)
    (by omega) (by simp) (by simp) hnr
  rw [hs_sub2] at hexec hnr
  have hcons : payment + fee + remainder = escrow := by dsimp only [remainder]; omega
  -- Skip conservation assert [19..26] via world-pure reflection
  obtain ⟨sM, hm_eq, hm_world, hm_var⟩ := step_worldPure_prefix
    finalizeTask_assert_pure.1 finalizeTask_assert_pure.2.1 hnr
  rw [hm_eq] at hexec hnr
  have htid_m : lookupValue sM.bindings "taskId" = tid := by
    rw [hm_var "taskId" finalizeTask_assert_pure.2.2.1, setWB_bindings,
        hb7_other "taskId" (by simp) (by simp), hb6_other "taskId" (by simp) (by simp),
        lookup_bind_other' _ _ "taskId" _ (by simp), htid4]
  have hpay_m : lookupValue sM.bindings "payment" = payment := by
    rw [hm_var "payment" finalizeTask_assert_pure.2.2.2.1, setWB_bindings,
        hb7_other "payment" (by simp) (by simp), hb6_other "payment" (by simp) (by simp),
        lookup_bind_other' _ _ "payment" _ (by simp), lookup_bind_same']
  have hfee_m : lookupValue sM.bindings "fee" = fee := by
    rw [hm_var "fee" finalizeTask_assert_pure.2.2.2.2.1, setWB_bindings,
        hb7_other "fee" (by simp) (by simp), hb6_other "fee" (by simp) (by simp), lookup_bind_same']
  have hrem_m : lookupValue sM.bindings "remainder" = remainder := by
    rw [hm_var "remainder" finalizeTask_assert_pure.2.2.2.2.2, setWB_bindings, hb7_rem]
  have hsm_world : sM.world = s.world := hm_world
  -- Set state := 4
  rw [← setWB_self sM] at hexec hnr
  rw [step_setTaskState_wb
    (show evalExpr oracle escrowFields (setWB sM sM.world sM.bindings) (.param "taskId") = some tid by
      simp only [evalExpr_param, setWB_bindings, htid_m])
    (evalExpr_literal_lt oracle escrowFields _ (n := 4) (by decide))] at hexec hnr
  obtain ⟨wState, hwState_def⟩ : ∃ wState, wState = sM.world.modifyPhysicalSlots [taskSlot oracle tid 1]
      (fun current => Uint256.ofNat (packedWordWrite current.val 4 { offset := 160, width := 8 })) := ⟨_, rfl⟩
  rw [← hwState_def] at hexec hnr
  -- Credit 1: worker += payment
  let worker := taskWorker oracle s.world tid
  let treas := treasuryAddr s.world
  let client := taskClient oracle s.world tid
  have hwm : (Uint256.and (Uint256.ofNat worker) (Uint256.ofNat addrMask)).val = worker :=
    bitAnd_addrMask_eq (readPacked_lt _ _)
  have htm : (Uint256.and (Uint256.ofNat treas) (Uint256.ofNat addrMask)).val = treas :=
    bitAnd_addrMask_eq (readPacked_lt _ _)
  have hcm : (Uint256.and (Uint256.ofNat client) (Uint256.ofNat addrMask)).val = client :=
    bitAnd_addrMask_eq (taskClient_lt oracle s.world tid)
  have hworker_st : taskWorker oracle wState tid = worker := by
    rw [hwState_def, taskWorker_after_setState, hsm_world]
  obtain ⟨haddr1, hovf1, wC1, bC1, hwC1_def, hbC1_other, hcred1⟩ := step_credit_prep_wb
    (vAddrRaw := "_verity_slice_tmp_13") (vAmtSrc := "payment") (vAmt := "_verity_slice_tmp_15")
    (vMask := "_verity_slice_tmp_14") (vCur := "_verity_slice_tmp_16") (vNew := "_verity_slice_tmp_17")
    (show evalExpr oracle escrowFields (setWB sM wState sM.bindings) (.structMember "_tasks" (.param "taskId") "worker") = some worker by
      rw [evalExpr_structMember_tasks_worker oracle _ _ tid (by simp only [evalExpr_param, setWB_bindings, htid_m]), setWB_world, hworker_st])
    hpay_m (by omega)
    (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) hnr
  rw [hwm] at haddr1 hovf1 hwC1_def
  rw [hcred1] at hexec hnr
  -- Credit 2: treasury += fee
  have htreas_c1 : treasuryAddr wC1 = treas := by
    rw [hwC1_def]
    have hne1 : withdrawableSlot oracle worker ≠ 8 := (hcol.scalar_ne_withdrawable 8 worker (by simp [isScalarSlot])).symm
    have hne2 : taskSlot oracle tid 1 ≠ 8 := (hcol.scalar_ne_task 8 tid 1 (by simp [isScalarSlot]) (by decide)).symm
    simp only [treasuryAddr, writePhysicalSlots_single_preserves_other _ _ _ _ hne1]
    rw [hwState_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne2, hsm_world]; rfl
  have hfee_c1 : lookupValue bC1 "fee" = fee := by
    rw [hbC1_other "fee" (by simp) (by simp) (by simp) (by simp) (by simp), hfee_m]
  obtain ⟨haddr2, hovf2, wC2, bC2, hwC2_def, hbC2_other, hcred2⟩ := step_credit_prep_wb
    (vAddrRaw := "_verity_slice_tmp_18") (vAmtSrc := "fee") (vAmt := "_verity_slice_tmp_20")
    (vMask := "_verity_slice_tmp_19") (vCur := "_verity_slice_tmp_21") (vNew := "_verity_slice_tmp_22")
    (show evalExpr oracle escrowFields (setWB sM wC1 bC1) (.storage "treasury") = some treas by
      rw [evalExpr_storage_treasury, setWB_world, htreas_c1])
    hfee_c1 (by omega)
    (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) hnr
  rw [htm] at haddr2 hovf2 hwC2_def
  rw [hcred2] at hexec hnr
  -- Credit 3: client += remainder
  have htid_c2 : lookupValue bC2 "taskId" = tid := by
    rw [hbC2_other "taskId" (by simp) (by simp) (by simp) (by simp) (by simp),
        hbC1_other "taskId" (by simp) (by simp) (by simp) (by simp) (by simp), htid_m]
  have hrem_c2 : lookupValue bC2 "remainder" = remainder := by
    rw [hbC2_other "remainder" (by simp) (by simp) (by simp) (by simp) (by simp),
        hbC1_other "remainder" (by simp) (by simp) (by simp) (by simp) (by simp), hrem_m]
  have hcli_c2 : taskClient oracle wC2 tid = client := by
    rw [hwC2_def]
    simp only [taskClient, writePhysicalSlots_single_preserves_other _ _ _ _ (hcol.withdrawable_ne_task treas tid 0 (by decide))]
    rw [hwC1_def, writePhysicalSlots_single_preserves_other _ _ _ _ (hcol.withdrawable_ne_task worker tid 0 (by decide))]
    have hne : taskSlot oracle tid 1 ≠ taskSlot oracle tid 0 := fun h =>
      (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid tid 1 0 (by decide) (by decide) h).2
    rw [hwState_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne, hsm_world]; rfl
  obtain ⟨haddr3, hovf3, wC3, _, hwC3_def, _, hcred3⟩ := step_credit_prep_wb
    (vAddrRaw := "_verity_slice_tmp_23") (vAmtSrc := "remainder") (vAmt := "_verity_slice_tmp_25")
    (vMask := "_verity_slice_tmp_24") (vCur := "_verity_slice_tmp_26") (vNew := "_verity_slice_tmp_27")
    (show evalExpr oracle escrowFields (setWB sM wC2 bC2) (.structMember "_tasks" (.param "taskId") "client") = some client by
      rw [evalExpr_structMember_tasks_client oracle _ _ tid (by simp only [evalExpr_param, setWB_bindings, htid_c2]), setWB_world, hcli_c2])
    hrem_c2 (by omega)
    (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) hnr
  rw [hcm] at haddr3 hovf3 hwC3_def
  rw [hcred3] at hexec
  have htail : SolvencyStateEq oracle wC3 result.world :=
    finishFrame_inert_solvency hcol finalizeTask_tail_inert hexec hsuc
  refine ⟨hc_ne0, hst3, hcdl_lt, hcons, sM.world, wState, wC3,
    by rw [hsm_world]; exact SolvencyStateEq.refl oracle _, hwState_def, ?_, htail⟩
  exact CreditsApplied.cons haddr1 hovf1 hwC1_def
    (CreditsApplied.cons haddr2 hovf2 hwC2_def
      (CreditsApplied.cons haddr3 hovf3 hwC3_def (CreditsApplied.nil wC3)))

/-- `finalizeTask(taskId)` real `executeBody` conservation theorem: enforces `Verified (3)` &
    `blockTimestamp > challengeDeadline`, proves `payment + fee + remainder = escrow`, sets
    `state := 4` (`Finalized`), and applies exact 3-way `CreditsApplied`. -/
theorem finalizeTask_success_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (htid_lt : lookupValue bindings "taskId" < 2 ^ 64)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 34).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue bindings "taskId"
    let escrow := taskEscrow oracle before tid
    let payment := taskPayment oracle before tid
    let fee := taskFee oracle before tid
    let remainder := escrow - payment - fee
    taskClient oracle before tid ≠ 0 ∧
    taskState oracle before tid = 3 ∧
    taskChallengeDeadline oracle before tid < before.blockTimestamp.val ∧
    payment + fee + remainder = escrow ∧
    ∃ wPre wState wEnd,
      SolvencyStateEq oracle before wPre ∧
      wState = wPre.modifyPhysicalSlots [taskSlot oracle tid 1]
        (fun current => Uint256.ofNat (packedWordWrite current.val 4 { offset := 160, width := 8 })) ∧
      CreditsApplied oracle wState wEnd
        [(taskWorker oracle before tid, payment),
         (treasuryAddr before, fee),
         (taskClient oracle before tid, remainder)] ∧
      SolvencyStateEq oracle wEnd result.world := by
  have hcore := finalizeTask_core_spec oracle hcol (beginTransaction before)
    (initDenoteState (beginTransaction before) bindings byteCalls immutables) result htid_lt hexec hsuc
  obtain ⟨hc, hst, hdl, hcons, wPre, wState, wEnd, hwPre, hwSt, hcred, htail⟩ := hcore
  exact ⟨hc, hst, hdl, hcons, wPre, wState, wEnd,
    (SolvencyStateEq.of_storage_eq (w1 := before) (w2 := beginTransaction before) rfl (fun _ => rfl)).trans hwPre,
    hwSt, hcred, htail⟩

/-- `finalizeTask(taskId)` ALWAYS reverts if `state ≠ Verified (3)` OR `blockTimestamp ≤ challengeDeadline`. -/
theorem finalizeTask_reverts_if_not_verified_or_before_deadline (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (htid_lt : lookupValue bindings "taskId" < 2 ^ 64)
    (hguard : taskClient oracle before (lookupValue bindings "taskId") = 0 ∨
              taskState oracle before (lookupValue bindings "taskId") ≠ 3 ∨
              before.blockTimestamp.val ≤ taskChallengeDeadline oracle before (lookupValue bindings "taskId"))
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 34).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hfail : result.success = false := by
    cases hs : result.success with
    | false => rfl
    | true =>
      have hspec := finalizeTask_success_spec oracle hcol before bindings result htid_lt hexec hs
      rcases hguard with hc | hst | hdl
      · exact False.elim (hspec.1 hc)
      · exact False.elim (hst hspec.2.1)
      · omega
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-! ### Section 6.11: `defaultResolve(taskId)` (`5 → 8`, Exact 4-Way Escrow + Bond Conservation) -/

private theorem defaultResolve_split0 :
    (escrowFn 33).body = (escrowFn 33).body.take 8 ++ (escrowFn 33).body.drop 8 :=
  (List.take_append_drop 8 _).symm

private theorem defaultResolve_pre8 :
    (escrowFn 33).body.take 8 =
      [ .ite (.lt (.calldataload (.literal 4)) (.literal 18446744073709551616)) [] [.revertEmpty],
        .letVar "_verity_slice_tmp_0" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_0") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_1" (.structMember "_tasks" (.param "taskId") "state"),
        .ite (.lt (.localVar "_verity_slice_tmp_1") (.literal 9)) [] [.panicCode (.literal 33)],
        .letVar "_verity_slice_tmp_2" (.bitAnd (.localVar "_verity_slice_tmp_1") (.literal 255)),
        .letVar "_verity_slice_tmp_3" (.logicalNot (.eq (.localVar "_verity_slice_tmp_2") (.literal 5))),
        .ite (.localVar "_verity_slice_tmp_3") [.requireError (.literal 0) "InvalidStatus" []] [] ] := rfl

private theorem defaultResolve_split1 :
    (escrowFn 33).body.drop 8 =
      [ .letVar "_verity_slice_tmp_4" (.le .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "resolutionDeadline") (.literal u64Mask))),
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
        .letVar "remainder" (.localVar "_verity_slice_tmp_7") ] ++
      (((escrowFn 33).body.drop 20).take 8 ++
       (.setStructMember "_tasks" (.param "taskId") "state" (.literal 8) ::
        .letVar "_verity_slice_tmp_13" (.structMember "_tasks" (.param "taskId") "worker") ::
        .letVar "_verity_slice_tmp_15" (.localVar "payment") ::
        .letVar "_verity_slice_tmp_14" (.bitAnd (.localVar "_verity_slice_tmp_13") (.literal addrMask)) ::
        .letVar "_verity_slice_tmp_16" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_14") "__solidity_value") ::
        .letVar "_verity_slice_tmp_17" (.literal 0) ::
        .ite (.lt (.add (.localVar "_verity_slice_tmp_16") (.localVar "_verity_slice_tmp_15")) (.localVar "_verity_slice_tmp_16")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_17" (.add (.localVar "_verity_slice_tmp_16") (.localVar "_verity_slice_tmp_15"))] ::
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_14") "__solidity_value" (.localVar "_verity_slice_tmp_17") ::
        .letVar "_verity_slice_tmp_18" (.storage "treasury") ::
        .letVar "_verity_slice_tmp_20" (.localVar "fee") ::
        .letVar "_verity_slice_tmp_19" (.bitAnd (.localVar "_verity_slice_tmp_18") (.literal addrMask)) ::
        .letVar "_verity_slice_tmp_21" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_19") "__solidity_value") ::
        .letVar "_verity_slice_tmp_22" (.literal 0) ::
        .ite (.lt (.add (.localVar "_verity_slice_tmp_21") (.localVar "_verity_slice_tmp_20")) (.localVar "_verity_slice_tmp_21")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_22" (.add (.localVar "_verity_slice_tmp_21") (.localVar "_verity_slice_tmp_20"))] ::
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_19") "__solidity_value" (.localVar "_verity_slice_tmp_22") ::
        .letVar "_verity_slice_tmp_23" (.structMember "_tasks" (.param "taskId") "client") ::
        .letVar "_verity_slice_tmp_25" (.localVar "remainder") ::
        .letVar "_verity_slice_tmp_24" (.bitAnd (.localVar "_verity_slice_tmp_23") (.literal addrMask)) ::
        .letVar "_verity_slice_tmp_26" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_24") "__solidity_value") ::
        .letVar "_verity_slice_tmp_27" (.literal 0) ::
        .ite (.lt (.add (.localVar "_verity_slice_tmp_26") (.localVar "_verity_slice_tmp_25")) (.localVar "_verity_slice_tmp_26")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_27" (.add (.localVar "_verity_slice_tmp_26") (.localVar "_verity_slice_tmp_25"))] ::
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_24") "__solidity_value" (.localVar "_verity_slice_tmp_27") ::
        .letVar "_verity_slice_tmp_28" (.structMember "_tasks" (.param "taskId") "challenger") ::
        .letVar "_verity_slice_tmp_30" (.localVar "bond") ::
        .letVar "_verity_slice_tmp_29" (.bitAnd (.localVar "_verity_slice_tmp_28") (.literal addrMask)) ::
        .letVar "_verity_slice_tmp_31" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_29") "__solidity_value") ::
        .letVar "_verity_slice_tmp_32" (.literal 0) ::
        .ite (.lt (.add (.localVar "_verity_slice_tmp_31") (.localVar "_verity_slice_tmp_30")) (.localVar "_verity_slice_tmp_31")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_32" (.add (.localVar "_verity_slice_tmp_31") (.localVar "_verity_slice_tmp_30"))] ::
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_29") "__solidity_value" (.localVar "_verity_slice_tmp_32") ::
        (escrowFn 33).body.drop 57)) := rfl

private theorem defaultResolve_assert_pure :
    isWorldPureList (((escrowFn 33).body.drop 20).take 8) = true ∧
    noEarlyExitList (((escrowFn 33).body.drop 20).take 8) = true ∧
    varUnmodifiedList "taskId" (((escrowFn 33).body.drop 20).take 8) = true ∧
    varUnmodifiedList "payment" (((escrowFn 33).body.drop 20).take 8) = true ∧
    varUnmodifiedList "fee" (((escrowFn 33).body.drop 20).take 8) = true ∧
    varUnmodifiedList "remainder" (((escrowFn 33).body.drop 20).take 8) = true ∧
    varUnmodifiedList "bond" (((escrowFn 33).body.drop 20).take 8) = true := by decide

private theorem defaultResolve_tail_inert :
    isSolvencyInertList ((escrowFn 33).body.drop 57) = true := by decide

/-- Unified `defaultResolve(taskId)` kernel: enforces `Challenged (5)`, `blockTimestamp > resolutionDeadline`,
    `payment + fee + remainder = escrow`, sets `state := 8` (`DefaultResolved`), and applies exact
    4-way `CreditsApplied` (`worker`, `treasury`, `client`, `challenger`) totaling `escrow + bond`. -/
private theorem defaultResolve_core_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (initWorld : Verity.ContractState) (s : DenoteState) (result : FrameResult)
    (_htid_lt : lookupValue s.bindings "taskId" < 2 ^ 64)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s (escrowFn 33).body) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue s.bindings "taskId"
    let escrow := taskEscrow oracle s.world tid
    let payment := taskPayment oracle s.world tid
    let fee := taskFee oracle s.world tid
    let bond := taskBond oracle s.world tid
    let remainder := escrow - payment - fee
    taskClient oracle s.world tid ≠ 0 ∧
    taskState oracle s.world tid = 5 ∧
    taskResolutionDeadline oracle s.world tid < s.world.blockTimestamp.val ∧
    payment + fee + remainder = escrow ∧
    ∃ wPre wState wEnd,
      SolvencyStateEq oracle s.world wPre ∧
      wState = wPre.modifyPhysicalSlots [taskSlot oracle tid 1]
        (fun current => Uint256.ofNat (packedWordWrite current.val 8 { offset := 160, width := 8 })) ∧
      CreditsApplied oracle wState wEnd
        [(taskWorker oracle s.world tid, payment),
         (treasuryAddr s.world, fee),
         (taskClient oracle s.world tid, remainder),
         (taskChallenger oracle s.world tid, bond)] ∧
      SolvencyStateEq oracle wEnd result.world := by
  intro tid escrow payment fee bond remainder
  rw [defaultResolve_split0, defaultResolve_pre8] at hexec
  simp only [List.cons_append, List.nil_append] at hexec
  have hnr := nonReverting_of_finishFrame_success hexec hsuc
  obtain ⟨_, hs0⟩ := step_u64_abi_guard hnr
  rw [hs0] at hexec hnr
  obtain ⟨hc_ne0, hst5, b1, hb1_other, hs1⟩ := step_task_exists_and_state_eq
    (tidExpr := .param "taskId") (tid := tid) (expectedState := 5) (by decide) rfl
    (fun x => by simp only [evalExpr_param]; rw [lookup_bind_other' _ _ _ _ (by simp)]) hnr
  rw [hs1] at hexec hnr
  have htid1 : lookupValue b1 "taskId" = tid := hb1_other "taskId" (by simp) (by simp) (by simp) (by simp)
  rw [defaultResolve_split1] at hexec hnr
  simp only [List.cons_append, List.nil_append] at hexec hnr
  -- Resolution deadline guard [8..9]
  have hrdl_m : (Uint256.and (Uint256.ofNat (taskResolutionDeadline oracle s.world tid)) (Uint256.ofNat u64Mask)).val =
      taskResolutionDeadline oracle s.world tid := bitAnd_u64Mask_eq (readPacked_lt _ _)
  have hev4 : evalExpr oracle escrowFields { s with bindings := b1 }
      (.le .blockTimestamp (.bitAnd (.structMember "_tasks" (.param "taskId") "resolutionDeadline") (.literal u64Mask))) =
      some (boolWord (decide (s.world.blockTimestamp.val ≤ taskResolutionDeadline oracle s.world tid))) := by
    rw [evalExpr_le (evalExpr_blockTimestamp _ _ _)
      (evalExpr_bitAnd (evalExpr_structMember_tasks_resolutionDeadline oracle _ _ tid
        (by simp only [evalExpr_param, htid1])) (evalExpr_literal _ _ _ _)),
      wordNormalize_lt u64Mask (by decide), hrdl_m]
  rw [step_letVar hev4] at hexec hnr
  obtain ⟨hb4, hs4⟩ := step_ite_requireError
    (show evalExpr oracle escrowFields _ (.localVar "_verity_slice_tmp_4") =
      some (boolWord (decide (s.world.blockTimestamp.val ≤ taskResolutionDeadline oracle s.world tid))) by
      simp only [evalExpr_localVar, lookup_bind_same']) hnr
  have hrdl_lt : taskResolutionDeadline oracle s.world tid < s.world.blockTimestamp.val := by
    by_contra h; have hle : s.world.blockTimestamp.val ≤ taskResolutionDeadline oracle s.world tid := by omega
    simp [hle, boolWord] at hb4
  rw [hs4] at hexec hnr
  let b2 := bindValue b1 "_verity_slice_tmp_4" (boolWord (decide (s.world.blockTimestamp.val ≤ taskResolutionDeadline oracle s.world tid)))
  have htid2 : lookupValue b2 "taskId" = tid := by rw [lookup_bind_other' _ _ "taskId" _ (by simp), htid1]
  -- Read escrow, payment, fee, bond [10..13]
  have hesc_m : (Uint256.and (Uint256.ofNat escrow) (Uint256.ofNat u128Mask)).val = escrow :=
    bitAnd_u128Mask_eq (taskEscrow_lt oracle s.world tid)
  have hpay_m : (Uint256.and (Uint256.ofNat payment) (Uint256.ofNat u128Mask)).val = payment :=
    bitAnd_u128Mask_eq (readPacked_lt _ _)
  have hfee_m : (Uint256.and (Uint256.ofNat fee) (Uint256.ofNat u128Mask)).val = fee :=
    bitAnd_u128Mask_eq (readPacked_lt _ _)
  have hbond_m : (Uint256.and (Uint256.ofNat bond) (Uint256.ofNat u128Mask)).val = bond :=
    bitAnd_u128Mask_eq (taskBond_lt oracle s.world tid)
  rw [step_letVar (show evalExpr oracle escrowFields { s with bindings := b2 }
    (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)) = some escrow by
    rw [evalExpr_bitAnd (evalExpr_structMember_tasks_escrowWei oracle _ _ tid (by simp only [evalExpr_param, htid2]))
        (evalExpr_literal _ _ _ _), wordNormalize_lt u128Mask (by decide), hesc_m])] at hexec hnr
  let b3 := bindValue b2 "escrow" escrow
  have htid3 : lookupValue b3 "taskId" = tid := by rw [lookup_bind_other' _ _ "taskId" _ (by simp), htid2]
  rw [step_letVar (show evalExpr oracle escrowFields { s with bindings := b3 }
    (.bitAnd (.structMember "_tasks" (.param "taskId") "paymentWei") (.literal u128Mask)) = some payment by
    rw [evalExpr_bitAnd (evalExpr_structMember_tasks_paymentWei oracle _ _ tid (by simp only [evalExpr_param, htid3]))
        (evalExpr_literal _ _ _ _), wordNormalize_lt u128Mask (by decide), hpay_m])] at hexec hnr
  let b4 := bindValue b3 "payment" payment
  have htid4 : lookupValue b4 "taskId" = tid := by rw [lookup_bind_other' _ _ "taskId" _ (by simp), htid3]
  rw [step_letVar (show evalExpr oracle escrowFields { s with bindings := b4 }
    (.bitAnd (.structMember "_tasks" (.param "taskId") "feeWei") (.literal u128Mask)) = some fee by
    rw [evalExpr_bitAnd (evalExpr_structMember_tasks_feeWei oracle _ _ tid (by simp only [evalExpr_param, htid4]))
        (evalExpr_literal _ _ _ _), wordNormalize_lt u128Mask (by decide), hfee_m])] at hexec hnr
  let b5 := bindValue b4 "fee" fee
  have htid5 : lookupValue b5 "taskId" = tid := by rw [lookup_bind_other' _ _ "taskId" _ (by simp), htid4]
  rw [step_letVar (show evalExpr oracle escrowFields { s with bindings := b5 }
    (.bitAnd (.structMember "_tasks" (.param "taskId") "bondWei") (.literal u128Mask)) = some bond by
    rw [evalExpr_bitAnd (evalExpr_structMember_tasks_bondWei oracle _ _ tid (by simp only [evalExpr_param, htid5]))
        (evalExpr_literal _ _ _ _), wordNormalize_lt u128Mask (by decide), hbond_m])] at hexec hnr
  let b5' := bindValue b5 "bond" bond
  rw [state_bindings_eq_setWB s b5'] at hexec hnr
  -- Two checked subtractions [14..19]
  have hesc_lt256 : escrow < 2 ^ 256 :=
    Nat.lt_trans (taskEscrow_lt oracle s.world tid) (Nat.pow_lt_pow_right (by decide) (by decide))
  have hbond_lt256 : bond < 2 ^ 256 :=
    Nat.lt_trans (taskBond_lt oracle s.world tid) (Nat.pow_lt_pow_right (by decide) (by decide))
  obtain ⟨hpay_le, b6, hb6_val, hb6_other, hs_sub1⟩ := step_checked_sub
    (vA := "escrow") (vB := "payment") (vOut := "_verity_slice_tmp_5") (vAlias := "_verity_slice_tmp_6")
    (va := escrow) (vb := payment)
    (by dsimp only [b5', b5, b4, b3]; rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), lookup_bind_same'])
    (by dsimp only [b5', b5, b4]; rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), lookup_bind_same'])
    hesc_lt256 (by simp) (by simp) hnr
  rw [hs_sub1] at hexec hnr
  obtain ⟨hfee_le, b7, hb7_rem, hb7_other, hs_sub2⟩ := step_checked_sub
    (vA := "_verity_slice_tmp_6") (vB := "fee") (vOut := "_verity_slice_tmp_7") (vAlias := "remainder")
    (va := escrow - payment) (vb := fee)
    hb6_val (by rw [hb6_other "fee" (by simp) (by simp)]; dsimp only [b5', b5]; rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_same'])
    (by omega) (by simp) (by simp) hnr
  rw [hs_sub2] at hexec hnr
  have hcons : payment + fee + remainder = escrow := by dsimp only [remainder]; omega
  -- Skip conservation assert [20..27] via world-pure reflection
  obtain ⟨sM, hm_eq, hm_world, hm_var⟩ := step_worldPure_prefix
    defaultResolve_assert_pure.1 defaultResolve_assert_pure.2.1 hnr
  rw [hm_eq] at hexec hnr
  have htid_m : lookupValue sM.bindings "taskId" = tid := by
    rw [hm_var "taskId" defaultResolve_assert_pure.2.2.1, setWB_bindings,
        hb7_other "taskId" (by simp) (by simp), hb6_other "taskId" (by simp) (by simp),
        lookup_bind_other' _ _ "taskId" _ (by simp), htid5]
  have hpay_m : lookupValue sM.bindings "payment" = payment := by
    rw [hm_var "payment" defaultResolve_assert_pure.2.2.2.1, setWB_bindings,
        hb7_other "payment" (by simp) (by simp), hb6_other "payment" (by simp) (by simp),
        lookup_bind_other' _ _ "payment" _ (by simp), lookup_bind_other' _ _ "payment" _ (by simp), lookup_bind_same']
  have hfee_m : lookupValue sM.bindings "fee" = fee := by
    rw [hm_var "fee" defaultResolve_assert_pure.2.2.2.2.1, setWB_bindings,
        hb7_other "fee" (by simp) (by simp), hb6_other "fee" (by simp) (by simp),
        lookup_bind_other' _ _ "fee" _ (by simp), lookup_bind_same']
  have hrem_m : lookupValue sM.bindings "remainder" = remainder := by
    rw [hm_var "remainder" defaultResolve_assert_pure.2.2.2.2.2.1, setWB_bindings, hb7_rem]
  have hbond_m' : lookupValue sM.bindings "bond" = bond := by
    rw [hm_var "bond" defaultResolve_assert_pure.2.2.2.2.2.2, setWB_bindings,
        hb7_other "bond" (by simp) (by simp), hb6_other "bond" (by simp) (by simp), lookup_bind_same']
  have hsm_world : sM.world = s.world := hm_world
  -- Set state := 8
  rw [← setWB_self sM] at hexec hnr
  rw [step_setTaskState_wb
    (show evalExpr oracle escrowFields (setWB sM sM.world sM.bindings) (.param "taskId") = some tid by
      simp only [evalExpr_param, setWB_bindings, htid_m])
    (evalExpr_literal_lt oracle escrowFields _ (n := 8) (by decide))] at hexec hnr
  obtain ⟨wState, hwState_def⟩ : ∃ wState, wState = sM.world.modifyPhysicalSlots [taskSlot oracle tid 1]
      (fun current => Uint256.ofNat (packedWordWrite current.val 8 { offset := 160, width := 8 })) := ⟨_, rfl⟩
  rw [← hwState_def] at hexec hnr
  -- 4 sequential credits: worker, treasury, client, challenger
  let worker := taskWorker oracle s.world tid
  let treas := treasuryAddr s.world
  let client := taskClient oracle s.world tid
  let chal := taskChallenger oracle s.world tid
  have hwm : (Uint256.and (Uint256.ofNat worker) (Uint256.ofNat addrMask)).val = worker := bitAnd_addrMask_eq (readPacked_lt _ _)
  have htm : (Uint256.and (Uint256.ofNat treas) (Uint256.ofNat addrMask)).val = treas := bitAnd_addrMask_eq (readPacked_lt _ _)
  have hcm : (Uint256.and (Uint256.ofNat client) (Uint256.ofNat addrMask)).val = client := bitAnd_addrMask_eq (taskClient_lt oracle s.world tid)
  have hchm : (Uint256.and (Uint256.ofNat chal) (Uint256.ofNat addrMask)).val = chal := bitAnd_addrMask_eq (readPacked_lt _ _)
  -- Credit 1: worker += payment
  have hworker_st : taskWorker oracle wState tid = worker := by rw [hwState_def, taskWorker_after_setState, hsm_world]
  obtain ⟨haddr1, hovf1, wC1, bC1, hwC1_def, hbC1_other, hcred1⟩ := step_credit_prep_wb
    (vAddrRaw := "_verity_slice_tmp_13") (vAmtSrc := "payment") (vAmt := "_verity_slice_tmp_15")
    (vMask := "_verity_slice_tmp_14") (vCur := "_verity_slice_tmp_16") (vNew := "_verity_slice_tmp_17")
    (show evalExpr oracle escrowFields (setWB sM wState sM.bindings) (.structMember "_tasks" (.param "taskId") "worker") = some worker by
      rw [evalExpr_structMember_tasks_worker oracle _ _ tid (by simp only [evalExpr_param, setWB_bindings, htid_m]), setWB_world, hworker_st])
    hpay_m (by omega)
    (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) hnr
  rw [hwm] at haddr1 hovf1 hwC1_def; rw [hcred1] at hexec hnr
  -- Credit 2: treasury += fee
  have htreas_c1 : treasuryAddr wC1 = treas := by
    rw [hwC1_def]
    simp only [treasuryAddr, writePhysicalSlots_single_preserves_other _ _ _ _ (hcol.scalar_ne_withdrawable 8 worker (by simp [isScalarSlot])).symm]
    rw [hwState_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ (hcol.scalar_ne_task 8 tid 1 (by simp [isScalarSlot]) (by decide)).symm, hsm_world]; rfl
  have hfee_c1 : lookupValue bC1 "fee" = fee := by
    rw [hbC1_other "fee" (by simp) (by simp) (by simp) (by simp) (by simp), hfee_m]
  obtain ⟨haddr2, hovf2, wC2, bC2, hwC2_def, hbC2_other, hcred2⟩ := step_credit_prep_wb
    (vAddrRaw := "_verity_slice_tmp_18") (vAmtSrc := "fee") (vAmt := "_verity_slice_tmp_20")
    (vMask := "_verity_slice_tmp_19") (vCur := "_verity_slice_tmp_21") (vNew := "_verity_slice_tmp_22")
    (show evalExpr oracle escrowFields (setWB sM wC1 bC1) (.storage "treasury") = some treas by
      rw [evalExpr_storage_treasury, setWB_world, htreas_c1])
    hfee_c1 (by omega)
    (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) hnr
  rw [htm] at haddr2 hovf2 hwC2_def; rw [hcred2] at hexec hnr
  -- Credit 3: client += remainder
  have htid_c2 : lookupValue bC2 "taskId" = tid := by
    rw [hbC2_other "taskId" (by simp) (by simp) (by simp) (by simp) (by simp),
        hbC1_other "taskId" (by simp) (by simp) (by simp) (by simp) (by simp), htid_m]
  have hrem_c2 : lookupValue bC2 "remainder" = remainder := by
    rw [hbC2_other "remainder" (by simp) (by simp) (by simp) (by simp) (by simp),
        hbC1_other "remainder" (by simp) (by simp) (by simp) (by simp) (by simp), hrem_m]
  have hcli_c2 : taskClient oracle wC2 tid = client := by
    rw [hwC2_def]
    simp only [taskClient, writePhysicalSlots_single_preserves_other _ _ _ _ (hcol.withdrawable_ne_task treas tid 0 (by decide))]
    rw [hwC1_def, writePhysicalSlots_single_preserves_other _ _ _ _ (hcol.withdrawable_ne_task worker tid 0 (by decide))]
    have hne : taskSlot oracle tid 1 ≠ taskSlot oracle tid 0 := fun h =>
      (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid tid 1 0 (by decide) (by decide) h).2
    rw [hwState_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne, hsm_world]; rfl
  obtain ⟨haddr3, hovf3, wC3, bC3, hwC3_def, hbC3_other, hcred3⟩ := step_credit_prep_wb
    (vAddrRaw := "_verity_slice_tmp_23") (vAmtSrc := "remainder") (vAmt := "_verity_slice_tmp_25")
    (vMask := "_verity_slice_tmp_24") (vCur := "_verity_slice_tmp_26") (vNew := "_verity_slice_tmp_27")
    (show evalExpr oracle escrowFields (setWB sM wC2 bC2) (.structMember "_tasks" (.param "taskId") "client") = some client by
      rw [evalExpr_structMember_tasks_client oracle _ _ tid (by simp only [evalExpr_param, setWB_bindings, htid_c2]), setWB_world, hcli_c2])
    hrem_c2 (by omega)
    (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) hnr
  rw [hcm] at haddr3 hovf3 hwC3_def; rw [hcred3] at hexec hnr
  -- Credit 4: challenger += bond
  have htid_c3 : lookupValue bC3 "taskId" = tid := by
    rw [hbC3_other "taskId" (by simp) (by simp) (by simp) (by simp) (by simp), htid_c2]
  have hbond_c3 : lookupValue bC3 "bond" = bond := by
    rw [hbC3_other "bond" (by simp) (by simp) (by simp) (by simp) (by simp),
        hbC2_other "bond" (by simp) (by simp) (by simp) (by simp) (by simp),
        hbC1_other "bond" (by simp) (by simp) (by simp) (by simp) (by simp), hbond_m']
  have hchal_c3 : taskChallenger oracle wC3 tid = chal := by
    rw [hwC3_def]
    simp only [taskChallenger, writePhysicalSlots_single_preserves_other _ _ _ _ (hcol.withdrawable_ne_task client tid 10 (by decide))]
    rw [hwC2_def, writePhysicalSlots_single_preserves_other _ _ _ _ (hcol.withdrawable_ne_task treas tid 10 (by decide))]
    rw [hwC1_def, writePhysicalSlots_single_preserves_other _ _ _ _ (hcol.withdrawable_ne_task worker tid 10 (by decide))]
    have hne : taskSlot oracle tid 1 ≠ taskSlot oracle tid 10 := fun h =>
      (by decide : (1 : Nat) ≠ 10) (hcol.task_inj tid tid 1 10 (by decide) (by decide) h).2
    rw [hwState_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne, hsm_world]; rfl
  obtain ⟨haddr4, hovf4, wC4, _, hwC4_def, _, hcred4⟩ := step_credit_prep_wb
    (vAddrRaw := "_verity_slice_tmp_28") (vAmtSrc := "bond") (vAmt := "_verity_slice_tmp_30")
    (vMask := "_verity_slice_tmp_29") (vCur := "_verity_slice_tmp_31") (vNew := "_verity_slice_tmp_32")
    (show evalExpr oracle escrowFields (setWB sM wC3 bC3) (.structMember "_tasks" (.param "taskId") "challenger") = some chal by
      rw [evalExpr_structMember_tasks_challenger oracle _ _ tid (by simp only [evalExpr_param, setWB_bindings, htid_c3]), setWB_world, hchal_c3])
    hbond_c3 hbond_lt256
    (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) hnr
  rw [hchm] at haddr4 hovf4 hwC4_def; rw [hcred4] at hexec
  have htail : SolvencyStateEq oracle wC4 result.world :=
    finishFrame_inert_solvency hcol defaultResolve_tail_inert hexec hsuc
  refine ⟨hc_ne0, hst5, hrdl_lt, hcons, sM.world, wState, wC4,
    by rw [hsm_world]; exact SolvencyStateEq.refl oracle _, hwState_def, ?_, htail⟩
  exact CreditsApplied.cons haddr1 hovf1 hwC1_def
    (CreditsApplied.cons haddr2 hovf2 hwC2_def
      (CreditsApplied.cons haddr3 hovf3 hwC3_def
        (CreditsApplied.cons haddr4 hovf4 hwC4_def (CreditsApplied.nil wC4))))

/-- `defaultResolve(taskId)` real `executeBody` conservation theorem: enforces `Challenged (5)` &
    `blockTimestamp > resolutionDeadline`, proves `payment + fee + remainder = escrow`, sets
    `state := 8` (`DefaultResolved`), and applies exact 4-way `CreditsApplied` totaling `escrow + bond`. -/
theorem defaultResolve_success_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (htid_lt : lookupValue bindings "taskId" < 2 ^ 64)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 33).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue bindings "taskId"
    let escrow := taskEscrow oracle before tid
    let payment := taskPayment oracle before tid
    let fee := taskFee oracle before tid
    let bond := taskBond oracle before tid
    let remainder := escrow - payment - fee
    taskClient oracle before tid ≠ 0 ∧
    taskState oracle before tid = 5 ∧
    taskResolutionDeadline oracle before tid < before.blockTimestamp.val ∧
    payment + fee + remainder = escrow ∧
    ∃ wPre wState wEnd,
      SolvencyStateEq oracle before wPre ∧
      wState = wPre.modifyPhysicalSlots [taskSlot oracle tid 1]
        (fun current => Uint256.ofNat (packedWordWrite current.val 8 { offset := 160, width := 8 })) ∧
      CreditsApplied oracle wState wEnd
        [(taskWorker oracle before tid, payment),
         (treasuryAddr before, fee),
         (taskClient oracle before tid, remainder),
         (taskChallenger oracle before tid, bond)] ∧
      SolvencyStateEq oracle wEnd result.world := by
  have hcore := defaultResolve_core_spec oracle hcol (beginTransaction before)
    (initDenoteState (beginTransaction before) bindings byteCalls immutables) result htid_lt hexec hsuc
  obtain ⟨hc, hst, hdl, hcons, wPre, wState, wEnd, hwPre, hwSt, hcred, htail⟩ := hcore
  exact ⟨hc, hst, hdl, hcons, wPre, wState, wEnd,
    (SolvencyStateEq.of_storage_eq (w1 := before) (w2 := beginTransaction before) rfl (fun _ => rfl)).trans hwPre,
    hwSt, hcred, htail⟩

/-- `defaultResolve(taskId)` ALWAYS reverts if `state ≠ Challenged (5)` OR `blockTimestamp ≤ resolutionDeadline`. -/
theorem defaultResolve_reverts_if_not_challenged_or_before_deadline (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (htid_lt : lookupValue bindings "taskId" < 2 ^ 64)
    (hguard : taskClient oracle before (lookupValue bindings "taskId") = 0 ∨
              taskState oracle before (lookupValue bindings "taskId") ≠ 5 ∨
              before.blockTimestamp.val ≤ taskResolutionDeadline oracle before (lookupValue bindings "taskId"))
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 33).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hfail : result.success = false := by
    cases hs : result.success with
    | false => rfl
    | true =>
      have hspec := defaultResolve_success_spec oracle hcol before bindings result htid_lt hexec hs
      rcases hguard with hc | hst | hdl
      · exact False.elim (hspec.1 hc)
      · exact False.elim (hst hspec.2.1)
      · omega
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-! ### Section 6.12: `resolveChallenge(taskId, challengerWon)` (`5 → 6`, Both Branches Exact Conservation!) -/

private def rcThenBranch : List Stmt := iteThen ((escrowFn 32).body[22]'(by decide))
private def rcElseBranch : List Stmt := iteElse ((escrowFn 32).body[22]'(by decide))

private theorem resolveChallenge_split0 :
    (escrowFn 32).body = (escrowFn 32).body.take 4 ++ (escrowFn 32).body.drop 4 :=
  (List.take_append_drop 4 _).symm

private theorem resolveChallenge_pre0_pure :
    isWorldPureList ((escrowFn 32).body.take 4) = true ∧
    noEarlyExitList ((escrowFn 32).body.take 4) = true ∧
    varUnmodifiedList "taskId" ((escrowFn 32).body.take 4) = true ∧
    varUnmodifiedList "challengerWon" ((escrowFn 32).body.take 4) = true := by decide

private theorem resolveChallenge_split1 :
    (escrowFn 32).body.drop 4 =
      [ .letVar "_verity_slice_tmp_2" (.eq (.bitAnd (.structMember "_tasks" (.param "taskId") "client") (.literal addrMask)) (.literal 0)),
        .ite (.localVar "_verity_slice_tmp_2") [.requireError (.literal 0) "InvalidStatus" []] [],
        .letVar "_verity_slice_tmp_3" (.structMember "_tasks" (.param "taskId") "state"),
        .ite (.lt (.localVar "_verity_slice_tmp_3") (.literal 9)) [] [.panicCode (.literal 33)],
        .letVar "_verity_slice_tmp_4" (.bitAnd (.localVar "_verity_slice_tmp_3") (.literal 255)),
        .letVar "_verity_slice_tmp_5" (.logicalNot (.eq (.localVar "_verity_slice_tmp_4") (.literal 5))),
        .ite (.localVar "_verity_slice_tmp_5") [.requireError (.literal 0) "InvalidStatus" []] [] ] ++
      (((escrowFn 32).body.drop 11).take 7 ++
       ([ .letVar "escrow" (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)),
          .letVar "bond" (.bitAnd (.structMember "_tasks" (.param "taskId") "bondWei") (.literal u128Mask)),
          .setStructMember "_tasks" (.param "taskId") "state" (.literal 6),
          .letVar "bondSlashed" (.literal 0),
          .ite (.param "challengerWon") rcThenBranch rcElseBranch ] ++
        (escrowFn 32).body.drop 23)) := rfl

private theorem resolveChallenge_mid1_pure :
    isWorldPureList (((escrowFn 32).body.drop 11).take 7) = true ∧
    noEarlyExitList (((escrowFn 32).body.drop 11).take 7) = true ∧
    varUnmodifiedList "taskId" (((escrowFn 32).body.drop 11).take 7) = true ∧
    varUnmodifiedList "challengerWon" (((escrowFn 32).body.drop 11).take 7) = true := by decide

private theorem resolveChallenge_branches_noExit :
    noEarlyExitList rcThenBranch = true ∧
    noEarlyExitList rcElseBranch = true ∧
    isSolvencyInertList ((escrowFn 32).body.drop 23) = true := by decide

private theorem rcThen_split :
    rcThenBranch =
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
        .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_16") "__solidity_value" (.localVar "_verity_slice_tmp_19") ] := rfl

set_option maxRecDepth 4096 in
private theorem rcElse_split :
    rcElseBranch =
      [ .letVar "payment" (.bitAnd (.structMember "_tasks" (.param "taskId") "paymentWei") (.literal u128Mask)),
        .letVar "fee" (.bitAnd (.structMember "_tasks" (.param "taskId") "feeWei") (.literal u128Mask)),
        .letVar "_verity_slice_tmp_20" (.literal 0),
        .ite (.lt (.localVar "escrow") (.localVar "payment")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_20" (.sub (.localVar "escrow") (.localVar "payment"))],
        .letVar "_verity_slice_tmp_21" (.localVar "_verity_slice_tmp_20"),
        .letVar "_verity_slice_tmp_22" (.literal 0),
        .ite (.lt (.localVar "_verity_slice_tmp_21") (.localVar "fee")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_22" (.sub (.localVar "_verity_slice_tmp_21") (.localVar "fee"))],
        .letVar "remainder" (.localVar "_verity_slice_tmp_22") ] ++
      ((rcElseBranch.drop 8).take 7 ++
       [ .letVar "_verity_slice_tmp_27" (.literal 0),
         .ite (.lt (.localVar "bond") (.localVar "bondToTreasury")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_27" (.sub (.localVar "bond") (.localVar "bondToTreasury"))],
         .letVar "bondToWorker" (.localVar "_verity_slice_tmp_27") ] ++
       ((rcElseBranch.drop 18).take 13 ++
        [ .letVar "_verity_slice_tmp_37" (.structMember "_tasks" (.param "taskId") "worker"),
          .letVar "_verity_slice_tmp_36" (.literal 0),
          .ite (.lt (.add (.localVar "payment") (.localVar "bondToWorker")) (.localVar "payment")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_36" (.add (.localVar "payment") (.localVar "bondToWorker"))],
          .letVar "_verity_slice_tmp_38" (.localVar "_verity_slice_tmp_36"),
          .letVar "_verity_slice_tmp_40" (.localVar "_verity_slice_tmp_38"),
          .letVar "_verity_slice_tmp_39" (.bitAnd (.localVar "_verity_slice_tmp_37") (.literal addrMask)),
          .letVar "_verity_slice_tmp_41" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_39") "__solidity_value"),
          .letVar "_verity_slice_tmp_42" (.literal 0),
          .ite (.lt (.add (.localVar "_verity_slice_tmp_41") (.localVar "_verity_slice_tmp_40")) (.localVar "_verity_slice_tmp_41")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_42" (.add (.localVar "_verity_slice_tmp_41") (.localVar "_verity_slice_tmp_40"))],
          .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_39") "__solidity_value" (.localVar "_verity_slice_tmp_42"),
          .letVar "_verity_slice_tmp_44" (.storage "treasury"),
          .letVar "_verity_slice_tmp_43" (.literal 0),
          .ite (.lt (.add (.localVar "fee") (.localVar "bondToTreasury")) (.localVar "fee")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_43" (.add (.localVar "fee") (.localVar "bondToTreasury"))],
          .letVar "_verity_slice_tmp_45" (.localVar "_verity_slice_tmp_43"),
          .letVar "_verity_slice_tmp_47" (.localVar "_verity_slice_tmp_45"),
          .letVar "_verity_slice_tmp_46" (.bitAnd (.localVar "_verity_slice_tmp_44") (.literal addrMask)),
          .letVar "_verity_slice_tmp_48" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_46") "__solidity_value"),
          .letVar "_verity_slice_tmp_49" (.literal 0),
          .ite (.lt (.add (.localVar "_verity_slice_tmp_48") (.localVar "_verity_slice_tmp_47")) (.localVar "_verity_slice_tmp_48")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_49" (.add (.localVar "_verity_slice_tmp_48") (.localVar "_verity_slice_tmp_47"))],
          .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_46") "__solidity_value" (.localVar "_verity_slice_tmp_49"),
          .letVar "_verity_slice_tmp_50" (.structMember "_tasks" (.param "taskId") "client"),
          .letVar "_verity_slice_tmp_52" (.localVar "remainder"),
          .letVar "_verity_slice_tmp_51" (.bitAnd (.localVar "_verity_slice_tmp_50") (.literal addrMask)),
          .letVar "_verity_slice_tmp_53" (.structMember "withdrawable" (.localVar "_verity_slice_tmp_51") "__solidity_value"),
          .letVar "_verity_slice_tmp_54" (.literal 0),
          .ite (.lt (.add (.localVar "_verity_slice_tmp_53") (.localVar "_verity_slice_tmp_52")) (.localVar "_verity_slice_tmp_53")) [.panic .arithmeticOverflow] [.assignVar "_verity_slice_tmp_54" (.add (.localVar "_verity_slice_tmp_53") (.localVar "_verity_slice_tmp_52"))],
          .setStructMember "withdrawable" (.localVar "_verity_slice_tmp_51") "__solidity_value" (.localVar "_verity_slice_tmp_54") ] ++
        rcElseBranch.drop 58)) := rfl

private theorem rcElse_mid1_pure :
    isWorldPureList ((rcElseBranch.drop 8).take 7) = true ∧
    noEarlyExitList ((rcElseBranch.drop 8).take 7) = true ∧
    varUnmodifiedList "taskId" ((rcElseBranch.drop 8).take 7) = true ∧
    varUnmodifiedList "bond" ((rcElseBranch.drop 8).take 7) = true ∧
    varUnmodifiedList "payment" ((rcElseBranch.drop 8).take 7) = true ∧
    varUnmodifiedList "fee" ((rcElseBranch.drop 8).take 7) = true ∧
    varUnmodifiedList "remainder" ((rcElseBranch.drop 8).take 7) = true := by decide

private theorem rcElse_mid2_pure :
    isWorldPureList ((rcElseBranch.drop 18).take 13) = true ∧
    noEarlyExitList ((rcElseBranch.drop 18).take 13) = true ∧
    varUnmodifiedList "taskId" ((rcElseBranch.drop 18).take 13) = true ∧
    varUnmodifiedList "payment" ((rcElseBranch.drop 18).take 13) = true ∧
    varUnmodifiedList "fee" ((rcElseBranch.drop 18).take 13) = true ∧
    varUnmodifiedList "remainder" ((rcElseBranch.drop 18).take 13) = true ∧
    varUnmodifiedList "bondToWorker" ((rcElseBranch.drop 18).take 13) = true ∧
    varUnmodifiedList "bondToTreasury" ((rcElseBranch.drop 18).take 13) = true := by decide

private theorem rcElse_tail_inert :
    isSolvencyInertList (rcElseBranch.drop 58 ++ (escrowFn 32).body.drop 23) = true := by decide

/-- Unified `resolveChallenge(taskId, challengerWon)` kernel (BOTH branches!):
    requires `Challenged (5)`, transitions `state → 6` (`Resolved`), and applies exact
    `CreditsApplied` whose credited sum equals `escrow + bond` in BOTH branches
    (challenger wins: `client += escrow, challenger += bond`; challenger loses:
    `worker += payment + bondToWorker, treasury += fee + bondToTreasury, client += remainder`). -/
private theorem resolveChallenge_core_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (initWorld : Verity.ContractState) (s : DenoteState) (result : FrameResult)
    (_htid_lt : lookupValue s.bindings "taskId" < 2 ^ 64)
    (hexec : finishFrame initWorld (execStmtList oracle escrowFields s (escrowFn 32).body) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue s.bindings "taskId"
    let escrow := taskEscrow oracle s.world tid
    let bond := taskBond oracle s.world tid
    taskClient oracle s.world tid ≠ 0 ∧
    taskState oracle s.world tid = 5 ∧
    ∃ wPre wState wEnd credits,
      SolvencyStateEq oracle s.world wPre ∧
      wState = wPre.modifyPhysicalSlots [taskSlot oracle tid 1]
        (fun current => Uint256.ofNat (packedWordWrite current.val 6 { offset := 160, width := 8 })) ∧
      CreditsApplied oracle wState wEnd credits ∧
      SolvencyStateEq oracle wEnd result.world ∧
      (credits.map Prod.snd).sum = escrow + bond := by
  intro tid escrow bond
  have hnr := nonReverting_of_finishFrame_success hexec hsuc
  rw [resolveChallenge_split0] at hexec hnr
  obtain ⟨s0, hs0_eq, hs0_world, hs0_var⟩ := step_worldPure_prefix
    resolveChallenge_pre0_pure.1 resolveChallenge_pre0_pure.2.1 hnr
  rw [hs0_eq] at hexec hnr
  have htid0 : lookupValue s0.bindings "taskId" = tid := hs0_var "taskId" resolveChallenge_pre0_pure.2.2.1
  have hcw0 : lookupValue s0.bindings "challengerWon" = lookupValue s.bindings "challengerWon" :=
    hs0_var "challengerWon" resolveChallenge_pre0_pure.2.2.2
  rw [resolveChallenge_split1] at hexec hnr
  simp only [List.cons_append, List.nil_append] at hexec hnr
  obtain ⟨hc_ne0_0, hst5_0, b1, hb1_other, hs1⟩ := step_task_exists_and_state_eq
    (tidExpr := .param "taskId") (tid := tid) (expectedState := 5) (by decide)
    (by simp only [evalExpr_param, htid0])
    (fun x => by simp only [evalExpr_param]; rw [lookup_bind_other' _ _ _ _ (by simp), htid0]) hnr
  rw [hs1] at hexec hnr
  have hc_ne0 : taskClient oracle s.world tid ≠ 0 := by rw [← hs0_world]; exact hc_ne0_0
  have hst5 : taskState oracle s.world tid = 5 := by rw [← hs0_world]; exact hst5_0
  have htid1 : lookupValue b1 "taskId" = tid := by
    rw [hb1_other "taskId" (by simp) (by simp) (by simp) (by simp), htid0]
  have hcw1 : lookupValue b1 "challengerWon" = lookupValue s.bindings "challengerWon" := by
    rw [hb1_other "challengerWon" (by simp) (by simp) (by simp) (by simp), hcw0]
  -- Skip deadline + arms-length [11..17]
  obtain ⟨sM, hm_eq, hm_world, hm_var⟩ := step_worldPure_prefix
    resolveChallenge_mid1_pure.1 resolveChallenge_mid1_pure.2.1 hnr
  rw [hm_eq] at hexec hnr
  have hsm_world : sM.world = s.world := hm_world.trans hs0_world
  have htid_m : lookupValue sM.bindings "taskId" = tid := by
    rw [hm_var "taskId" resolveChallenge_mid1_pure.2.2.1, htid1]
  have hcw_m : lookupValue sM.bindings "challengerWon" = lookupValue s.bindings "challengerWon" := by
    rw [hm_var "challengerWon" resolveChallenge_mid1_pure.2.2.2, hcw1]
  -- Read escrow, bond; set state := 6; bondSlashed := 0 [18..21]
  have hesc_m : (Uint256.and (Uint256.ofNat escrow) (Uint256.ofNat u128Mask)).val = escrow :=
    bitAnd_u128Mask_eq (taskEscrow_lt oracle s.world tid)
  have hbond_m : (Uint256.and (Uint256.ofNat bond) (Uint256.ofNat u128Mask)).val = bond :=
    bitAnd_u128Mask_eq (taskBond_lt oracle s.world tid)
  rw [step_letVar (show evalExpr oracle escrowFields sM
    (.bitAnd (.structMember "_tasks" (.param "taskId") "escrowWei") (.literal u128Mask)) = some escrow by
    rw [evalExpr_bitAnd (evalExpr_structMember_tasks_escrowWei oracle sM _ tid (by simp only [evalExpr_param, htid_m]))
        (evalExpr_literal _ _ _ _), wordNormalize_lt u128Mask (by decide), hsm_world, hesc_m])] at hexec hnr
  let b2 := bindValue sM.bindings "escrow" escrow
  have htid2 : lookupValue b2 "taskId" = tid := by rw [lookup_bind_other' _ _ "taskId" _ (by simp), htid_m]
  rw [step_letVar (show evalExpr oracle escrowFields { sM with bindings := b2 }
    (.bitAnd (.structMember "_tasks" (.param "taskId") "bondWei") (.literal u128Mask)) = some bond by
    rw [evalExpr_bitAnd (evalExpr_structMember_tasks_bondWei oracle _ _ tid (by simp only [evalExpr_param, htid2]))
        (evalExpr_literal _ _ _ _), wordNormalize_lt u128Mask (by decide), hsm_world, hbond_m])] at hexec hnr
  let b3 := bindValue b2 "bond" bond
  have htid3 : lookupValue b3 "taskId" = tid := by rw [lookup_bind_other' _ _ "taskId" _ (by simp), htid2]
  rw [state_bindings_eq_setWB sM b3] at hexec hnr
  rw [step_setTaskState_wb
    (show evalExpr oracle escrowFields (setWB sM sM.world b3) (.param "taskId") = some tid by
      simp only [evalExpr_param, setWB_bindings, htid3])
    (evalExpr_literal_lt oracle escrowFields _ (n := 6) (by decide))] at hexec hnr
  obtain ⟨wState, hwState_def⟩ : ∃ wState, wState = sM.world.modifyPhysicalSlots [taskSlot oracle tid 1]
      (fun current => Uint256.ofNat (packedWordWrite current.val 6 { offset := 160, width := 8 })) := ⟨_, rfl⟩
  rw [← hwState_def] at hexec hnr
  rw [step_letVar (evalExpr_literal_lt oracle escrowFields (setWB sM wState b3) (n := 0) (by decide))] at hexec hnr
  let b4 := bindValue b3 "bondSlashed" 0
  rw [setWB_bindVar sM wState b3 "bondSlashed" 0] at hexec hnr
  have htid4 : lookupValue b4 "taskId" = tid := by rw [lookup_bind_other' _ _ "taskId" _ (by simp), htid3]
  have hcw4 : lookupValue b4 "challengerWon" = lookupValue s.bindings "challengerWon" := by
    dsimp only [b4, b3, b2]
    rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp),
        lookup_bind_other' _ _ _ _ (by simp), hcw_m]
  have hesc4 : lookupValue b4 "escrow" = escrow := by
    dsimp only [b4, b3, b2]
    rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), lookup_bind_same']
  have hbond4 : lookupValue b4 "bond" = bond := by
    dsimp only [b4, b3]
    rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_same']
  have hesc_lt256 : escrow < 2 ^ 256 :=
    Nat.lt_trans (taskEscrow_lt oracle s.world tid) (Nat.pow_lt_pow_right (by decide) (by decide))
  have hbond_lt256 : bond < 2 ^ 256 :=
    Nat.lt_trans (taskBond_lt oracle s.world tid) (Nat.pow_lt_pow_right (by decide) (by decide))
  -- Branch split on `challengerWon`
  by_cases hwon : lookupValue s.bindings "challengerWon" ≠ 0
  · -- Branch 1: Challenger wins → `client += escrow`, `challenger += bond`
    rw [execStmtList_ite_true_append
      (show evalExpr oracle escrowFields (setWB sM wState b4) (.param "challengerWon") =
        some (lookupValue s.bindings "challengerWon") by simp only [evalExpr_param, setWB_bindings, hcw4])
      hwon resolveChallenge_branches_noExit.1] at hexec hnr
    rw [rcThen_split] at hexec hnr
    simp only [List.cons_append, List.nil_append] at hexec hnr
    let client := taskClient oracle s.world tid
    let chal := taskChallenger oracle s.world tid
    have hcm : (Uint256.and (Uint256.ofNat client) (Uint256.ofNat addrMask)).val = client := bitAnd_addrMask_eq (taskClient_lt oracle s.world tid)
    have hchm : (Uint256.and (Uint256.ofNat chal) (Uint256.ofNat addrMask)).val = chal := bitAnd_addrMask_eq (readPacked_lt _ _)
    have hcli_st : taskClient oracle wState tid = client := by
      have hne : taskSlot oracle tid 1 ≠ taskSlot oracle tid 0 := fun h =>
        (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid tid 1 0 (by decide) (by decide) h).2
      rw [hwState_def]; simp only [taskClient, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne, hsm_world]; rfl
    obtain ⟨haddr1, hovf1, wC1, bC1, hwC1_def, hbC1_other, hcred1⟩ := step_credit_prep_wb
      (vAddrRaw := "_verity_slice_tmp_10") (vAmtSrc := "escrow") (vAmt := "_verity_slice_tmp_12")
      (vMask := "_verity_slice_tmp_11") (vCur := "_verity_slice_tmp_13") (vNew := "_verity_slice_tmp_14")
      (show evalExpr oracle escrowFields (setWB sM wState b4) (.structMember "_tasks" (.param "taskId") "client") = some client by
        rw [evalExpr_structMember_tasks_client oracle _ _ tid (by simp only [evalExpr_param, setWB_bindings, htid4]), setWB_world, hcli_st])
      hesc4 hesc_lt256
      (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) hnr
    rw [hcm] at haddr1 hovf1 hwC1_def; rw [hcred1] at hexec hnr
    have htid_c1 : lookupValue bC1 "taskId" = tid := by
      rw [hbC1_other "taskId" (by simp) (by simp) (by simp) (by simp) (by simp), htid4]
    have hbond_c1 : lookupValue bC1 "bond" = bond := by
      rw [hbC1_other "bond" (by simp) (by simp) (by simp) (by simp) (by simp), hbond4]
    have hchal_c1 : taskChallenger oracle wC1 tid = chal := by
      rw [hwC1_def]
      simp only [taskChallenger, writePhysicalSlots_single_preserves_other _ _ _ _ (hcol.withdrawable_ne_task client tid 10 (by decide))]
      have hne : taskSlot oracle tid 1 ≠ taskSlot oracle tid 10 := fun h =>
        (by decide : (1 : Nat) ≠ 10) (hcol.task_inj tid tid 1 10 (by decide) (by decide) h).2
      rw [hwState_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne, hsm_world]; rfl
    obtain ⟨haddr2, hovf2, wC2, _, hwC2_def, _, hcred2⟩ := step_credit_prep_wb
      (vAddrRaw := "_verity_slice_tmp_15") (vAmtSrc := "bond") (vAmt := "_verity_slice_tmp_17")
      (vMask := "_verity_slice_tmp_16") (vCur := "_verity_slice_tmp_18") (vNew := "_verity_slice_tmp_19")
      (show evalExpr oracle escrowFields (setWB sM wC1 bC1) (.structMember "_tasks" (.param "taskId") "challenger") = some chal by
        rw [evalExpr_structMember_tasks_challenger oracle _ _ tid (by simp only [evalExpr_param, setWB_bindings, htid_c1]), setWB_world, hchal_c1])
      hbond_c1 hbond_lt256
      (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) hnr
    rw [hchm] at haddr2 hovf2 hwC2_def; rw [hcred2] at hexec
    have htail : SolvencyStateEq oracle wC2 result.world :=
      finishFrame_inert_solvency hcol resolveChallenge_branches_noExit.2.2 hexec hsuc
    refine ⟨hc_ne0, hst5, sM.world, wState, wC2, [(client, escrow), (chal, bond)],
      by rw [hsm_world]; exact SolvencyStateEq.refl oracle _, hwState_def,
      CreditsApplied.cons haddr1 hovf1 hwC1_def (CreditsApplied.cons haddr2 hovf2 hwC2_def (CreditsApplied.nil wC2)),
      htail, by simp⟩
  · -- Branch 2: Challenger loses → bond slashed (`bondToWorker + bondToTreasury = bond`),
    -- `worker += payment + bondToWorker`, `treasury += fee + bondToTreasury`, `client += remainder`
    have hwon0 : lookupValue s.bindings "challengerWon" = 0 := Classical.not_not.mp hwon
    rw [execStmtList_ite_false_append
      (show evalExpr oracle escrowFields (setWB sM wState b4) (.param "challengerWon") = some 0 by
        simp only [evalExpr_param, setWB_bindings, hcw4, hwon0])
      resolveChallenge_branches_noExit.2.1] at hexec hnr
    rw [rcElse_split] at hexec hnr
    simp only [List.cons_append, List.nil_append, List.append_assoc] at hexec hnr
    -- Read payment, fee (disjoint from state slot 1!)
    let payment := taskPayment oracle s.world tid
    let fee := taskFee oracle s.world tid
    have hpay_st : taskPayment oracle wState tid = payment := by
      have hne : taskSlot oracle tid 1 ≠ taskSlot oracle tid 9 := fun h =>
        (by decide : (1 : Nat) ≠ 9) (hcol.task_inj tid tid 1 9 (by decide) (by decide) h).2
      rw [hwState_def]; simp only [taskPayment, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne, hsm_world]; rfl
    have hfee_st : taskFee oracle wState tid = fee := by
      have hne : taskSlot oracle tid 1 ≠ taskSlot oracle tid 9 := fun h =>
        (by decide : (1 : Nat) ≠ 9) (hcol.task_inj tid tid 1 9 (by decide) (by decide) h).2
      rw [hwState_def]; simp only [taskFee, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne, hsm_world]; rfl
    have hpay_m : (Uint256.and (Uint256.ofNat payment) (Uint256.ofNat u128Mask)).val = payment := bitAnd_u128Mask_eq (readPacked_lt _ _)
    have hfee_m : (Uint256.and (Uint256.ofNat fee) (Uint256.ofNat u128Mask)).val = fee := bitAnd_u128Mask_eq (readPacked_lt _ _)
    rw [step_letVar (show evalExpr oracle escrowFields (setWB sM wState b4)
      (.bitAnd (.structMember "_tasks" (.param "taskId") "paymentWei") (.literal u128Mask)) = some payment by
      rw [evalExpr_bitAnd (evalExpr_structMember_tasks_paymentWei oracle _ _ tid (by simp only [evalExpr_param, setWB_bindings, htid4]))
          (evalExpr_literal _ _ _ _), wordNormalize_lt u128Mask (by decide), setWB_world, hpay_st, hpay_m])] at hexec hnr
    let b5 := bindValue b4 "payment" payment
    have htid5 : lookupValue b5 "taskId" = tid := by rw [lookup_bind_other' _ _ "taskId" _ (by simp), htid4]
    rw [setWB_bindVar sM wState b4 "payment" payment] at hexec hnr
    rw [step_letVar (show evalExpr oracle escrowFields (setWB sM wState b5)
      (.bitAnd (.structMember "_tasks" (.param "taskId") "feeWei") (.literal u128Mask)) = some fee by
      rw [evalExpr_bitAnd (evalExpr_structMember_tasks_feeWei oracle _ _ tid (by simp only [evalExpr_param, setWB_bindings, htid5]))
          (evalExpr_literal _ _ _ _), wordNormalize_lt u128Mask (by decide), setWB_world, hfee_st, hfee_m])] at hexec hnr
    let b6 := bindValue b5 "fee" fee
    rw [setWB_bindVar sM wState b5 "fee" fee] at hexec hnr
    -- Checked subtractions: remainder = escrow - payment - fee
    obtain ⟨hpay_le, b7, hb7_val, hb7_other, hs_sub1⟩ := step_checked_sub
      (vA := "escrow") (vB := "payment") (vOut := "_verity_slice_tmp_20") (vAlias := "_verity_slice_tmp_21")
      (va := escrow) (vb := payment)
      (by dsimp only [b6, b5]; rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_other' _ _ _ _ (by simp), hesc4])
      (by dsimp only [b6, b5]; rw [lookup_bind_other' _ _ _ _ (by simp), lookup_bind_same'])
      hesc_lt256 (by simp) (by simp) hnr
    rw [hs_sub1] at hexec hnr
    obtain ⟨hfee_le, b8, hb8_rem, hb8_other, hs_sub2⟩ := step_checked_sub
      (vA := "_verity_slice_tmp_21") (vB := "fee") (vOut := "_verity_slice_tmp_22") (vAlias := "remainder")
      (va := escrow - payment) (vb := fee)
      hb7_val (by rw [hb7_other "fee" (by simp) (by simp)]; exact lookup_bind_same' _ _ _)
      (by omega) (by simp) (by simp) hnr
    rw [hs_sub2] at hexec hnr
    let rem := escrow - payment - fee
    have hcons_esc : payment + fee + rem = escrow := by dsimp only [rem]; omega
    -- Skip bondToTreasury calculation [8..14] via world-pure reflection!
    obtain ⟨sE1, he1_eq, he1_world, he1_var⟩ := step_worldPure_prefix
      rcElse_mid1_pure.1 rcElse_mid1_pure.2.1 hnr
    rw [he1_eq] at hexec hnr
    have htid_e1 : lookupValue sE1.bindings "taskId" = tid := by
      rw [he1_var "taskId" rcElse_mid1_pure.2.2.1, setWB_bindings,
          hb8_other "taskId" (by simp) (by simp), hb7_other "taskId" (by simp) (by simp),
          lookup_bind_other' _ _ "taskId" _ (by simp), htid5]
    have hbond_e1 : lookupValue sE1.bindings "bond" = bond := by
      rw [he1_var "bond" rcElse_mid1_pure.2.2.2.1, setWB_bindings,
          hb8_other "bond" (by simp) (by simp), hb7_other "bond" (by simp) (by simp),
          lookup_bind_other' _ _ "bond" _ (by simp), lookup_bind_other' _ _ "bond" _ (by simp), hbond4]
    have hpay_e1 : lookupValue sE1.bindings "payment" = payment := by
      rw [he1_var "payment" rcElse_mid1_pure.2.2.2.2.1, setWB_bindings,
          hb8_other "payment" (by simp) (by simp), hb7_other "payment" (by simp) (by simp),
          lookup_bind_other' _ _ "payment" _ (by simp), lookup_bind_same']
    have hfee_e1 : lookupValue sE1.bindings "fee" = fee := by
      rw [he1_var "fee" rcElse_mid1_pure.2.2.2.2.2.1, setWB_bindings,
          hb8_other "fee" (by simp) (by simp), hb7_other "fee" (by simp) (by simp), lookup_bind_same']
    have hrem_e1 : lookupValue sE1.bindings "remainder" = rem := by
      rw [he1_var "remainder" rcElse_mid1_pure.2.2.2.2.2.2, setWB_bindings, hb8_rem]
    -- Checked subtraction [15..17]: bondToWorker = bond - bondToTreasury!
    let btt := lookupValue sE1.bindings "bondToTreasury"
    rw [← setWB_self sE1] at hexec hnr
    obtain ⟨hbtt_le, bE2, hbE2_btw, hbE2_other, hs_subB⟩ := step_checked_sub
      (vA := "bond") (vB := "bondToTreasury") (vOut := "_verity_slice_tmp_27") (vAlias := "bondToWorker")
      (va := bond) (vb := btt)
      hbond_e1 rfl hbond_lt256 (by simp) (by simp) hnr
    rw [hs_subB] at hexec hnr
    let btw := bond - btt
    have hcons_bond : btw + btt = bond := by dsimp only [btw]; omega
    -- Skip conservation asserts [18..30] via world-pure reflection!
    obtain ⟨sE2, he2_eq, he2_world, he2_var⟩ := step_worldPure_prefix
      rcElse_mid2_pure.1 rcElse_mid2_pure.2.1 hnr
    rw [he2_eq] at hexec hnr
    have he2_wState : sE2.world = wState := he2_world.trans he1_world
    have htid_e2 : lookupValue sE2.bindings "taskId" = tid := by
      rw [he2_var "taskId" rcElse_mid2_pure.2.2.1, setWB_bindings, hbE2_other "taskId" (by simp) (by simp), htid_e1]
    have hpay_e2 : lookupValue sE2.bindings "payment" = payment := by
      rw [he2_var "payment" rcElse_mid2_pure.2.2.2.1, setWB_bindings, hbE2_other "payment" (by simp) (by simp), hpay_e1]
    have hfee_e2 : lookupValue sE2.bindings "fee" = fee := by
      rw [he2_var "fee" rcElse_mid2_pure.2.2.2.2.1, setWB_bindings, hbE2_other "fee" (by simp) (by simp), hfee_e1]
    have hrem_e2 : lookupValue sE2.bindings "remainder" = rem := by
      rw [he2_var "remainder" rcElse_mid2_pure.2.2.2.2.2.1, setWB_bindings, hbE2_other "remainder" (by simp) (by simp), hrem_e1]
    have hbtw_e2 : lookupValue sE2.bindings "bondToWorker" = btw := by
      rw [he2_var "bondToWorker" rcElse_mid2_pure.2.2.2.2.2.2.1, setWB_bindings, hbE2_btw]
    have hbtt_e2 : lookupValue sE2.bindings "bondToTreasury" = btt := by
      rw [he2_var "bondToTreasury" rcElse_mid2_pure.2.2.2.2.2.2.2, setWB_bindings, hbE2_other "bondToTreasury" (by simp) (by simp)]
    -- Credit 1: worker += payment + bondToWorker
    let worker := taskWorker oracle s.world tid
    let treas := treasuryAddr s.world
    let client := taskClient oracle s.world tid
    have hwm : (Uint256.and (Uint256.ofNat worker) (Uint256.ofNat addrMask)).val = worker := bitAnd_addrMask_eq (readPacked_lt _ _)
    have htm : (Uint256.and (Uint256.ofNat treas) (Uint256.ofNat addrMask)).val = treas := bitAnd_addrMask_eq (readPacked_lt _ _)
    have hcm : (Uint256.and (Uint256.ofNat client) (Uint256.ofNat addrMask)).val = client := bitAnd_addrMask_eq (taskClient_lt oracle s.world tid)
    have hworker_e2 : taskWorker oracle sE2.world tid = worker := by
      rw [he2_wState, hwState_def, taskWorker_after_setState, hsm_world]
    rw [step_letVar (show evalExpr oracle escrowFields sE2 (.structMember "_tasks" (.param "taskId") "worker") = some worker by
      rw [evalExpr_structMember_tasks_worker oracle sE2 _ tid (by simp only [evalExpr_param, htid_e2]), hworker_e2])] at hexec hnr
    let bW0 := bindValue sE2.bindings "_verity_slice_tmp_37" worker
    rw [state_bindings_eq_setWB sE2 bW0] at hexec hnr
    obtain ⟨hpb_lt, bW1, hbW1_val, hbW1_other, hs_addW⟩ := step_checked_add
      (vA := "payment") (vB := "bondToWorker") (vOut := "_verity_slice_tmp_36") (vAlias := "_verity_slice_tmp_38")
      (va := payment) (vb := btw)
      (by rw [lookup_bind_other' _ _ "payment" _ (by simp), hpay_e2])
      (by rw [lookup_bind_other' _ _ "bondToWorker" _ (by simp), hbtw_e2])
      (by omega) (by omega) (by simp) (by simp) hnr
    rw [hs_addW] at hexec hnr
    rw [step_letVar (show evalExpr oracle escrowFields (setWB sE2 sE2.world bW1) (.localVar "_verity_slice_tmp_38") =
      some (payment + btw) by simp only [evalExpr_localVar, setWB_bindings, hbW1_val])] at hexec hnr
    let bW2 := bindValue bW1 "_verity_slice_tmp_40" (payment + btw)
    rw [setWB_bindVar sE2 sE2.world bW1 "_verity_slice_tmp_40" (payment + btw)] at hexec hnr
    have h37_w2 : lookupValue bW2 "_verity_slice_tmp_37" = worker := by
      rw [lookup_bind_other' _ _ "_verity_slice_tmp_37" _ (by simp),
          hbW1_other "_verity_slice_tmp_37" (by simp) (by simp), lookup_bind_same']
    have h40_w2 : lookupValue bW2 "_verity_slice_tmp_40" = payment + btw := lookup_bind_same' _ _ _
    obtain ⟨haddr1, hovf1, bC1, hbC1_other, hcred1⟩ := step_credit_block_wb
      (vAddr := "_verity_slice_tmp_37") (vAmt := "_verity_slice_tmp_40")
      (vMask := "_verity_slice_tmp_39") (vCur := "_verity_slice_tmp_41") (vNew := "_verity_slice_tmp_42")
      (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by rw [h40_w2]; exact hpb_lt) hnr
    rw [h37_w2, hwm] at haddr1
    rw [h37_w2, h40_w2, hwm, he2_wState] at hovf1 hcred1
    rw [he2_wState] at hexec hnr
    rw [hcred1] at hexec hnr
    obtain ⟨wC1, hwC1_def⟩ : ∃ wC1, wC1 = wState.writePhysicalSlots [withdrawableSlot oracle worker]
        (Uint256.ofNat (withdrawableVal oracle wState worker + (payment + btw))) := ⟨_, rfl⟩
    rw [← hwC1_def] at hexec hnr
    -- Credit 2: treasury += fee + bondToTreasury
    have htreas_c1 : treasuryAddr wC1 = treas := by
      rw [hwC1_def]
      simp only [treasuryAddr, writePhysicalSlots_single_preserves_other _ _ _ _ (hcol.scalar_ne_withdrawable 8 worker (by simp [isScalarSlot])).symm]
      rw [hwState_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ (hcol.scalar_ne_task 8 tid 1 (by simp [isScalarSlot]) (by decide)).symm, hsm_world]; rfl
    rw [step_letVar (show evalExpr oracle escrowFields (setWB sE2 wC1 bC1) (.storage "treasury") = some treas by
      rw [evalExpr_storage_treasury, setWB_world, htreas_c1])] at hexec hnr
    let bT0 := bindValue bC1 "_verity_slice_tmp_44" treas
    rw [setWB_bindVar sE2 wC1 bC1 "_verity_slice_tmp_44" treas] at hexec hnr
    have hfee_t0 : lookupValue bT0 "fee" = fee := by
      rw [lookup_bind_other' _ _ "fee" _ (by simp), hbC1_other "fee" (by simp) (by simp) (by simp),
          lookup_bind_other' _ _ "fee" _ (by simp), hbW1_other "fee" (by simp) (by simp),
          lookup_bind_other' _ _ "fee" _ (by simp), hfee_e2]
    have hbtt_t0 : lookupValue bT0 "bondToTreasury" = btt := by
      rw [lookup_bind_other' _ _ "bondToTreasury" _ (by simp), hbC1_other "bondToTreasury" (by simp) (by simp) (by simp),
          lookup_bind_other' _ _ "bondToTreasury" _ (by simp), hbW1_other "bondToTreasury" (by simp) (by simp),
          lookup_bind_other' _ _ "bondToTreasury" _ (by simp), hbtt_e2]
    obtain ⟨hfb_lt, bT1, hbT1_val, hbT1_other, hs_addT⟩ := step_checked_add
      (vA := "fee") (vB := "bondToTreasury") (vOut := "_verity_slice_tmp_43") (vAlias := "_verity_slice_tmp_45")
      (va := fee) (vb := btt)
      hfee_t0 hbtt_t0 (by omega) (by omega) (by simp) (by simp) hnr
    rw [hs_addT] at hexec hnr
    rw [step_letVar (show evalExpr oracle escrowFields (setWB sE2 wC1 bT1) (.localVar "_verity_slice_tmp_45") =
      some (fee + btt) by simp only [evalExpr_localVar, setWB_bindings, hbT1_val])] at hexec hnr
    let bT2 := bindValue bT1 "_verity_slice_tmp_47" (fee + btt)
    rw [setWB_bindVar sE2 wC1 bT1 "_verity_slice_tmp_47" (fee + btt)] at hexec hnr
    have h44_t2 : lookupValue bT2 "_verity_slice_tmp_44" = treas := by
      rw [lookup_bind_other' _ _ "_verity_slice_tmp_44" _ (by simp),
          hbT1_other "_verity_slice_tmp_44" (by simp) (by simp), lookup_bind_same']
    have h47_t2 : lookupValue bT2 "_verity_slice_tmp_47" = fee + btt := lookup_bind_same' _ _ _
    obtain ⟨haddr2, hovf2, bC2, hbC2_other, hcred2⟩ := step_credit_block_wb
      (vAddr := "_verity_slice_tmp_44") (vAmt := "_verity_slice_tmp_47")
      (vMask := "_verity_slice_tmp_46") (vCur := "_verity_slice_tmp_48") (vNew := "_verity_slice_tmp_49")
      (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by rw [h47_t2]; exact hfb_lt) hnr
    rw [h44_t2, htm] at haddr2
    rw [h44_t2, h47_t2, htm] at hovf2 hcred2
    rw [hcred2] at hexec hnr
    obtain ⟨wC2, hwC2_def⟩ : ∃ wC2, wC2 = wC1.writePhysicalSlots [withdrawableSlot oracle treas]
        (Uint256.ofNat (withdrawableVal oracle wC1 treas + (fee + btt))) := ⟨_, rfl⟩
    rw [← hwC2_def] at hexec hnr
    -- Credit 3: client += remainder
    have htid_c2 : lookupValue bC2 "taskId" = tid := by
      rw [hbC2_other "taskId" (by simp) (by simp) (by simp),
          lookup_bind_other' _ _ "taskId" _ (by simp), hbT1_other "taskId" (by simp) (by simp),
          lookup_bind_other' _ _ "taskId" _ (by simp), hbC1_other "taskId" (by simp) (by simp) (by simp),
          lookup_bind_other' _ _ "taskId" _ (by simp), hbW1_other "taskId" (by simp) (by simp),
          lookup_bind_other' _ _ "taskId" _ (by simp), htid_e2]
    have hrem_c2 : lookupValue bC2 "remainder" = rem := by
      rw [hbC2_other "remainder" (by simp) (by simp) (by simp),
          lookup_bind_other' _ _ "remainder" _ (by simp), hbT1_other "remainder" (by simp) (by simp),
          lookup_bind_other' _ _ "remainder" _ (by simp), hbC1_other "remainder" (by simp) (by simp) (by simp),
          lookup_bind_other' _ _ "remainder" _ (by simp), hbW1_other "remainder" (by simp) (by simp),
          lookup_bind_other' _ _ "remainder" _ (by simp), hrem_e2]
    have hcli_c2 : taskClient oracle wC2 tid = client := by
      rw [hwC2_def]
      simp only [taskClient, writePhysicalSlots_single_preserves_other _ _ _ _ (hcol.withdrawable_ne_task treas tid 0 (by decide))]
      rw [hwC1_def, writePhysicalSlots_single_preserves_other _ _ _ _ (hcol.withdrawable_ne_task worker tid 0 (by decide))]
      have hne : taskSlot oracle tid 1 ≠ taskSlot oracle tid 0 := fun h =>
        (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid tid 1 0 (by decide) (by decide) h).2
      rw [hwState_def, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne, hsm_world]; rfl
    obtain ⟨haddr3, hovf3, wC3, _, hwC3_def, _, hcred3⟩ := step_credit_prep_wb
      (vAddrRaw := "_verity_slice_tmp_50") (vAmtSrc := "remainder") (vAmt := "_verity_slice_tmp_52")
      (vMask := "_verity_slice_tmp_51") (vCur := "_verity_slice_tmp_53") (vNew := "_verity_slice_tmp_54")
      (show evalExpr oracle escrowFields (setWB sE2 wC2 bC2) (.structMember "_tasks" (.param "taskId") "client") = some client by
        rw [evalExpr_structMember_tasks_client oracle _ _ tid (by simp only [evalExpr_param, setWB_bindings, htid_c2]), setWB_world, hcli_c2])
      hrem_c2 (by omega)
      (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) (by simp) hnr
    rw [hcm] at haddr3 hovf3 hwC3_def; rw [hcred3] at hexec
    have htail : SolvencyStateEq oracle wC3 result.world :=
      finishFrame_inert_solvency hcol rcElse_tail_inert hexec hsuc
    refine ⟨hc_ne0, hst5, sM.world, wState, wC3,
      [(worker, payment + btw), (treas, fee + btt), (client, rem)],
      by rw [hsm_world]; exact SolvencyStateEq.refl oracle _, hwState_def,
      CreditsApplied.cons haddr1 hovf1 hwC1_def
        (CreditsApplied.cons haddr2 hovf2 hwC2_def
          (CreditsApplied.cons haddr3 hovf3 hwC3_def (CreditsApplied.nil wC3))),
      htail, ?_⟩
    simp only [List.map_cons, List.map_nil, List.sum_cons, List.sum_nil]
    omega

/-- `resolveChallenge(taskId, challengerWon)` real `executeBody` conservation theorem across
    BOTH challenge outcomes: requires `Challenged (5)`, transitions `state → 6` (`Resolved`),
    and distributes exact `escrow + bond` via `CreditsApplied`. -/
theorem resolveChallenge_success_spec (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (htid_lt : lookupValue bindings "taskId" < 2 ^ 64)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 32).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hsuc : result.success = true) :
    let tid := lookupValue bindings "taskId"
    let escrow := taskEscrow oracle before tid
    let bond := taskBond oracle before tid
    taskClient oracle before tid ≠ 0 ∧
    taskState oracle before tid = 5 ∧
    ∃ wPre wState wEnd credits,
      SolvencyStateEq oracle before wPre ∧
      wState = wPre.modifyPhysicalSlots [taskSlot oracle tid 1]
        (fun current => Uint256.ofNat (packedWordWrite current.val 6 { offset := 160, width := 8 })) ∧
      CreditsApplied oracle wState wEnd credits ∧
      SolvencyStateEq oracle wEnd result.world ∧
      (credits.map Prod.snd).sum = escrow + bond := by
  have hcore := resolveChallenge_core_spec oracle hcol (beginTransaction before)
    (initDenoteState (beginTransaction before) bindings byteCalls immutables) result htid_lt hexec hsuc
  obtain ⟨hc, hst, wPre, wState, wEnd, credits, hwPre, hwSt, hcred, htail, hsum⟩ := hcore
  exact ⟨hc, hst, wPre, wState, wEnd, credits,
    (SolvencyStateEq.of_storage_eq (w1 := before) (w2 := beginTransaction before) rfl (fun _ => rfl)).trans hwPre,
    hwSt, hcred, htail, hsum⟩

/-- `resolveChallenge` ALWAYS reverts when task does not exist or `state ≠ Challenged (5)`. -/
theorem resolveChallenge_reverts_if_not_challenged (oracle : DenoteOracle) (hcol : NoSlotCollision oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (htid_lt : lookupValue bindings "taskId" < 2 ^ 64)
    (hguard : taskClient oracle before (lookupValue bindings "taskId") = 0 ∨
              taskState oracle before (lookupValue bindings "taskId") ≠ 5)
    (hexec : executeBody oracle escrowFields before bindings (escrowFn 32).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = false ∧ result.world = beginTransaction before := by
  have hfail : result.success = false := by
    cases hs : result.success with
    | false => rfl
    | true =>
      have hspec := resolveChallenge_success_spec oracle hcol before bindings result htid_lt hexec hs
      rcases hguard with hc | hst
      · exact False.elim (hspec.1 hc)
      · exact False.elim (hst hspec.2.1)
  exact ⟨hfail, executeBody_failed_world oracle escrowFields before bindings _ _ result hexec hfail⟩

/-! ============================================================================
    SECTION 7 (TIER 2): FULL 51-ENTRY-POINT MULTI-TRANSACTION GLOBAL ETH SOLVENCY
    WITH ARBITRARY-DEPTH REENTRANCY ON `shillbotEscrowModel`
    ============================================================================ -/

/-! ### Section 7.1: Global Liability Accounting & Solvency Invariant -/

/-- Active escrow states whose `escrowWei` is held in contract custody
    (`Open = 0`, `Claimed = 1`, `Submitted = 2`, `Verified = 3`, `Challenged = 5`, `Approved = 7`).
    Terminal states (`Finalized = 4`, `Resolved = 6`, `DefaultResolved = 8`) have settled all
    escrow into `withdrawable`. -/
def isActiveEscrowState (st : Nat) : Bool :=
  st == 0 || st == 1 || st == 2 || st == 3 || st == 5 || st == 7

/-- Active escrow liability for task `id`. -/
def taskActiveEscrow (oracle : DenoteOracle) (w : Verity.ContractState) (id : Nat) : Nat :=
  if isActiveEscrowState (taskState oracle w id) then taskEscrow oracle w id else 0

/-- Active challenge-bond liability for task `id` (held iff `state == Challenged (5)`). -/
def taskActiveBond (oracle : DenoteOracle) (w : Verity.ContractState) (id : Nat) : Nat :=
  if taskState oracle w id == 5 then taskBond oracle w id else 0

/-- Total pull-payment liabilities across all `2^160` EVM addresses. -/
def totalWithdrawable (oracle : DenoteOracle) (w : Verity.ContractState) : Nat :=
  ∑ a : Fin (2 ^ 160), withdrawableVal oracle w a.val

/-- Total active task escrow liabilities across all allocated tasks `[0, nextTaskId)`. -/
def totalActiveEscrow (oracle : DenoteOracle) (w : Verity.ContractState) : Nat :=
  ∑ id ∈ Finset.range (nextTaskIdVal w), taskActiveEscrow oracle w id

/-- Total active challenge-bond liabilities across all allocated tasks `[0, nextTaskId)`. -/
def totalActiveBond (oracle : DenoteOracle) (w : Verity.ContractState) : Nat :=
  ∑ id ∈ Finset.range (nextTaskIdVal w), taskActiveBond oracle w id

/-- Total accounted ETH liabilities of `ShillbotEscrow`. -/
def totalLiabilities (oracle : DenoteOracle) (w : Verity.ContractState) : Nat :=
  totalWithdrawable oracle w + totalActiveEscrow oracle w + totalActiveBond oracle w

/-- Global ETH Solvency Invariant on `shillbotEscrowModel`:
    1. **ETH Backing:** `∑_a withdrawable[a] + ∑_{t < nextTaskId} activeEscrow(t) + ∑_{t < nextTaskId} activeBond(t) ≤ selfBalance`.
    2. **Allocation Freshness:** every unallocated task ID `id ∈ [nextTaskId, 2^64)` has `taskClient = 0`. -/
def SolvencyInvariant (oracle : DenoteOracle) (w : Verity.ContractState) : Prop :=
  totalLiabilities oracle w ≤ w.selfBalance.val ∧
  ∀ id, id < 2 ^ 64 → nextTaskIdVal w ≤ id → taskClient oracle w id = 0

/-! ### Section 7.2: Genesis Base Case & `Finset.sum` Accounting Lemmas -/

/-- Base case: `Verity.defaultState` (contract genesis) is solvent (`0 ≤ 0` and all unallocated clients `= 0`). -/
theorem shillbotEscrow_defaultState_solvent (oracle : DenoteOracle) :
    SolvencyInvariant oracle Verity.defaultState := by
  have hw0 : totalWithdrawable oracle Verity.defaultState = 0 := by
    unfold totalWithdrawable
    apply Finset.sum_eq_zero
    intro a _
    simp [withdrawableVal, Verity.defaultState, Verity.ContractState.storage]
  have hnxt0 : nextTaskIdVal Verity.defaultState = 0 := by
    simp only [nextTaskIdVal, readPacked, Verity.defaultState, Verity.ContractState.storage]
    decide
  have he0 : totalActiveEscrow oracle Verity.defaultState = 0 := by
    simp [totalActiveEscrow, hnxt0]
  have hb0 : totalActiveBond oracle Verity.defaultState = 0 := by
    simp [totalActiveBond, hnxt0]
  refine ⟨by simp [totalLiabilities, hw0, he0, hb0], ?_⟩
  intro id _ _
  simp only [taskClient, readPacked, Verity.defaultState, Verity.ContractState.storage]
  decide

theorem SolvencyStateEq.totalWithdrawable_eq {oracle : DenoteOracle}
    {w1 w2 : Verity.ContractState} (h : SolvencyStateEq oracle w1 w2) :
    totalWithdrawable oracle w2 = totalWithdrawable oracle w1 := by
  unfold totalWithdrawable
  apply Finset.sum_congr rfl
  intro a _
  exact (h.withdrawable_eq a.val a.isLt).symm

theorem SolvencyStateEq.totalActiveEscrow_eq {oracle : DenoteOracle}
    {w1 w2 : Verity.ContractState} (h : SolvencyStateEq oracle w1 w2) :
    totalActiveEscrow oracle w2 = totalActiveEscrow oracle w1 := by
  unfold totalActiveEscrow
  rw [← h.nextTaskId_eq]
  apply Finset.sum_congr rfl
  intro id hid
  have hid64 : id < 2 ^ 64 := Nat.lt_trans (Finset.mem_range.mp hid) (nextTaskIdVal_lt w1)
  simp only [taskActiveEscrow, h.state_eq id hid64, h.escrow_eq id hid64]

theorem SolvencyStateEq.totalActiveBond_eq {oracle : DenoteOracle}
    {w1 w2 : Verity.ContractState} (h : SolvencyStateEq oracle w1 w2) :
    totalActiveBond oracle w2 = totalActiveBond oracle w1 := by
  unfold totalActiveBond
  rw [← h.nextTaskId_eq]
  apply Finset.sum_congr rfl
  intro id hid
  have hid64 : id < 2 ^ 64 := Nat.lt_trans (Finset.mem_range.mp hid) (nextTaskIdVal_lt w1)
  simp only [taskActiveBond, h.state_eq id hid64, h.bond_eq id hid64]

theorem SolvencyStateEq.totalLiabilities_eq {oracle : DenoteOracle}
    {w1 w2 : Verity.ContractState} (h : SolvencyStateEq oracle w1 w2) :
    totalLiabilities oracle w2 = totalLiabilities oracle w1 := by
  simp only [totalLiabilities, h.totalWithdrawable_eq, h.totalActiveEscrow_eq, h.totalActiveBond_eq]

theorem SolvencyStateEq.preserves_solvency {oracle : DenoteOracle}
    {w1 w2 : Verity.ContractState} (h : SolvencyStateEq oracle w1 w2)
    (hinv : SolvencyInvariant oracle w1) :
    SolvencyInvariant oracle w2 := by
  refine ⟨?_, ?_⟩
  · rw [h.totalLiabilities_eq, ← h.selfBalance_eq]; exact hinv.1
  · intro id hid hge
    rw [← h.nextTaskId_eq] at hge
    rw [← h.client_eq id hid]
    exact hinv.2 id hid hge

private theorem tid_lt_nextTaskId_of_client_ne0 {oracle : DenoteOracle} {w : Verity.ContractState}
    (hinv : SolvencyInvariant oracle w) {tid : Nat} (htid64 : tid < 2 ^ 64)
    (hc : taskClient oracle w tid ≠ 0) :
    tid < nextTaskIdVal w := by
  by_contra h
  have hge : nextTaskIdVal w ≤ tid := by omega
  exact hc (hinv.2 tid htid64 hge)

private theorem totalWithdrawable_update {oracle : DenoteOracle}
    {w1 w2 : Verity.ContractState} {addr : Nat} (haddr : addr < 2 ^ 160)
    (hother : ∀ a, a < 2 ^ 160 → a ≠ addr → withdrawableVal oracle w2 a = withdrawableVal oracle w1 a) :
    totalWithdrawable oracle w2 + withdrawableVal oracle w1 addr =
      totalWithdrawable oracle w1 + withdrawableVal oracle w2 addr := by
  unfold totalWithdrawable
  let idx : Fin (2 ^ 160) := ⟨addr, haddr⟩
  have h1 := Finset.add_sum_erase Finset.univ (fun a : Fin (2 ^ 160) => withdrawableVal oracle w1 a.val) (Finset.mem_univ idx)
  have h2 := Finset.add_sum_erase Finset.univ (fun a : Fin (2 ^ 160) => withdrawableVal oracle w2 a.val) (Finset.mem_univ idx)
  have hrest : ∑ x ∈ Finset.univ.erase idx, withdrawableVal oracle w2 x.val =
      ∑ x ∈ Finset.univ.erase idx, withdrawableVal oracle w1 x.val := by
    apply Finset.sum_congr rfl
    intro x hx
    have hne : x.val ≠ addr := by
      intro heq
      exact (Finset.mem_erase.mp hx).1 (Fin.ext heq)
    exact hother x.val x.isLt hne
  change (∑ a : Fin (2 ^ 160), withdrawableVal oracle w2 a.val) + withdrawableVal oracle w1 idx.val =
    (∑ a : Fin (2 ^ 160), withdrawableVal oracle w1 a.val) + withdrawableVal oracle w2 idx.val
  omega

private theorem CreditsApplied.totalWithdrawable_eq {oracle : DenoteOracle}
    (hcol : NoSlotCollision oracle) {w1 w2 : Verity.ContractState} {credits : List (Nat × Nat)}
    (h : CreditsApplied oracle w1 w2 credits) :
    totalWithdrawable oracle w2 = totalWithdrawable oracle w1 + (credits.map Prod.snd).sum := by
  induction h with
  | nil _ => simp
  | @cons wa wb wc addr amt rest haddr hovf hwb _ ih =>
    have hsame : withdrawableVal oracle wb addr = withdrawableVal oracle wa addr + amt := by
      rw [hwb]; simp only [withdrawableVal, writePhysicalSlots_single_same,
        Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
      exact Nat.mod_eq_of_lt hovf
    have hother : ∀ a, a < 2 ^ 160 → a ≠ addr → withdrawableVal oracle wb a = withdrawableVal oracle wa a := by
      intro a ha hne
      have hne_s : withdrawableSlot oracle addr ≠ withdrawableSlot oracle a := by
        intro hEq
        have hmod := hcol.withdrawable_inj addr a hEq
        rw [Nat.mod_eq_of_lt haddr, Nat.mod_eq_of_lt ha] at hmod
        exact hne hmod.symm
      rw [hwb]; simp only [withdrawableVal, writePhysicalSlots_single_preserves_other _ _ _ _ hne_s]
    have hupd := totalWithdrawable_update haddr hother
    simp only [List.map_cons, List.sum_cons]
    omega

private theorem CreditsApplied.preserves_tasks_and_balance {oracle : DenoteOracle}
    (hcol : NoSlotCollision oracle) {w1 w2 : Verity.ContractState} {credits : List (Nat × Nat)}
    (h : CreditsApplied oracle w1 w2 credits) :
    totalActiveEscrow oracle w2 = totalActiveEscrow oracle w1 ∧
    totalActiveBond oracle w2 = totalActiveBond oracle w1 ∧
    nextTaskIdVal w2 = nextTaskIdVal w1 ∧
    (∀ id, id < 2 ^ 64 → taskClient oracle w2 id = taskClient oracle w1 id) ∧
    w2.selfBalance = w1.selfBalance := by
  have hnxt := h.preserves_nextTaskId hcol
  refine ⟨?_, ?_, hnxt, ?_, h.preserves_selfBalance⟩
  · unfold totalActiveEscrow
    rw [hnxt]
    apply Finset.sum_congr rfl
    intro id _
    simp only [taskActiveEscrow, taskState, taskEscrow,
      h.preserves_taskSlot hcol id 1 (by decide),
      h.preserves_taskSlot hcol id 2 (by decide)]
  · unfold totalActiveBond
    rw [hnxt]
    apply Finset.sum_congr rfl
    intro id _
    simp only [taskActiveBond, taskState, taskBond,
      h.preserves_taskSlot hcol id 1 (by decide),
      h.preserves_taskSlot hcol id 11 (by decide)]
  · intro id _
    simp only [taskClient, h.preserves_taskSlot hcol id 0 (by decide)]

private theorem totalActiveEscrow_update_single (oracle : DenoteOracle)
    {w1 w2 : Verity.ContractState} {tid : Nat}
    (hnxt : nextTaskIdVal w2 = nextTaskIdVal w1)
    (htid : tid < nextTaskIdVal w1)
    (hother : ∀ id, id < 2 ^ 64 → id ≠ tid →
      taskActiveEscrow oracle w2 id = taskActiveEscrow oracle w1 id) :
    totalActiveEscrow oracle w2 + taskActiveEscrow oracle w1 tid =
      totalActiveEscrow oracle w1 + taskActiveEscrow oracle w2 tid := by
  unfold totalActiveEscrow
  rw [hnxt]
  have hmem : tid ∈ Finset.range (nextTaskIdVal w1) := Finset.mem_range.mpr htid
  have h1 := Finset.add_sum_erase (Finset.range (nextTaskIdVal w1)) (taskActiveEscrow oracle w1) hmem
  have h2 := Finset.add_sum_erase (Finset.range (nextTaskIdVal w1)) (taskActiveEscrow oracle w2) hmem
  have hrest : ∑ x ∈ (Finset.range (nextTaskIdVal w1)).erase tid, taskActiveEscrow oracle w2 x =
      ∑ x ∈ (Finset.range (nextTaskIdVal w1)).erase tid, taskActiveEscrow oracle w1 x := by
    apply Finset.sum_congr rfl
    intro x hx
    have hmem_x := Finset.mem_erase.mp hx
    have hx64 : x < 2 ^ 64 := Nat.lt_trans (Finset.mem_range.mp hmem_x.2) (nextTaskIdVal_lt w1)
    exact hother x hx64 hmem_x.1
  omega

private theorem totalActiveBond_update_single (oracle : DenoteOracle)
    {w1 w2 : Verity.ContractState} {tid : Nat}
    (hnxt : nextTaskIdVal w2 = nextTaskIdVal w1)
    (htid : tid < nextTaskIdVal w1)
    (hother : ∀ id, id < 2 ^ 64 → id ≠ tid →
      taskActiveBond oracle w2 id = taskActiveBond oracle w1 id) :
    totalActiveBond oracle w2 + taskActiveBond oracle w1 tid =
      totalActiveBond oracle w1 + taskActiveBond oracle w2 tid := by
  unfold totalActiveBond
  rw [hnxt]
  have hmem : tid ∈ Finset.range (nextTaskIdVal w1) := Finset.mem_range.mpr htid
  have h1 := Finset.add_sum_erase (Finset.range (nextTaskIdVal w1)) (taskActiveBond oracle w1) hmem
  have h2 := Finset.add_sum_erase (Finset.range (nextTaskIdVal w1)) (taskActiveBond oracle w2) hmem
  have hrest : ∑ x ∈ (Finset.range (nextTaskIdVal w1)).erase tid, taskActiveBond oracle w2 x =
      ∑ x ∈ (Finset.range (nextTaskIdVal w1)).erase tid, taskActiveBond oracle w1 x := by
    apply Finset.sum_congr rfl
    intro x hx
    have hmem_x := Finset.mem_erase.mp hx
    have hx64 : x < 2 ^ 64 := Nat.lt_trans (Finset.mem_range.mp hmem_x.2) (nextTaskIdVal_lt w1)
    exact hother x hx64 hmem_x.1
  omega

/-- Universal settlement solvency lemma: handles `expireTask`, `finalizeTask`, `defaultResolve`,
    `resolveChallenge` (both branches), and any `state := terminal` + `CreditsApplied` frame! -/
private theorem solvency_preserved_by_setState_and_credits {oracle : DenoteOracle}
    (hcol : NoSlotCollision oracle) {w0 wPre wState wEnd wFinal : Verity.ContractState}
    {tid newSt : Nat} {credits : List (Nat × Nat)}
    (hinv0 : SolvencyInvariant oracle w0)
    (htid64 : tid < 2 ^ 64) (hc_ne0 : taskClient oracle w0 tid ≠ 0)
    (hnew8 : newSt < 2 ^ 8)
    (hpre : SolvencyStateEq oracle w0 wPre)
    (hwSt : wState = wPre.modifyPhysicalSlots [taskSlot oracle tid 1]
      (fun current => Uint256.ofNat (packedWordWrite current.val newSt { offset := 160, width := 8 })))
    (hcred : CreditsApplied oracle wState wEnd credits)
    (hfinal : SolvencyStateEq oracle wEnd wFinal)
    (hcons : (if isActiveEscrowState newSt then taskEscrow oracle w0 tid else 0) +
             (if newSt == 5 then taskBond oracle w0 tid else 0) +
             (credits.map Prod.snd).sum ≤
             taskActiveEscrow oracle w0 tid + taskActiveBond oracle w0 tid) :
    SolvencyInvariant oracle wFinal := by
  have hinvPre : SolvencyInvariant oracle wPre := hpre.preserves_solvency hinv0
  have htid_lt : tid < nextTaskIdVal wPre := by
    rw [← hpre.nextTaskId_eq]
    exact tid_lt_nextTaskId_of_client_ne0 hinv0 htid64 hc_ne0
  have hnxt_st : nextTaskIdVal wState = nextTaskIdVal wPre := by
    rw [hwSt]; simp only [nextTaskIdVal, modifyPhysicalSlots_single_preserves_other _ _ _ _
      (hcol.scalar_ne_task 5 tid 1 (by simp [isScalarSlot]) (by decide)).symm]
  have hw_st : totalWithdrawable oracle wState = totalWithdrawable oracle wPre := by
    unfold totalWithdrawable
    apply Finset.sum_congr rfl
    intro a _
    rw [hwSt]; simp only [withdrawableVal, modifyPhysicalSlots_single_preserves_other _ _ _ _
      (hcol.withdrawable_ne_task a.val tid 1 (by decide)).symm]
  have hst_new : taskState oracle wState tid = newSt := by
    have hlt : ∀ x, packedWordWrite x newSt { offset := 160, width := 8 } < 2 ^ 256 :=
      fun _ => (Uint256.or _ _).isLt
    rw [hwSt]; simp only [taskState, modifyPhysicalSlots_single_same, Uint256.val_ofNat,
      Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt (hlt _),
      readPacked_packedWordWrite_same _ newSt { offset := 160, width := 8 } (by decide),
      Nat.mod_eq_of_lt hnew8]
  have hesc_st : ∀ id, id < 2 ^ 64 → taskEscrow oracle wState id = taskEscrow oracle wPre id := by
    intro id _
    rw [hwSt]; simp only [taskEscrow, modifyPhysicalSlots_single_preserves_other _ _ _ _
      (fun h => (by decide : (1 : Nat) ≠ 2) (hcol.task_inj tid id 1 2 (by decide) (by decide) h).2)]
  have hbond_st : ∀ id, id < 2 ^ 64 → taskBond oracle wState id = taskBond oracle wPre id := by
    intro id _
    rw [hwSt]; simp only [taskBond, modifyPhysicalSlots_single_preserves_other _ _ _ _
      (fun h => (by decide : (1 : Nat) ≠ 11) (hcol.task_inj tid id 1 11 (by decide) (by decide) h).2)]
  have hcli_st : ∀ id, id < 2 ^ 64 → taskClient oracle wState id = taskClient oracle wPre id := by
    intro id _
    rw [hwSt]; simp only [taskClient, modifyPhysicalSlots_single_preserves_other _ _ _ _
      (fun h => (by decide : (1 : Nat) ≠ 0) (hcol.task_inj tid id 1 0 (by decide) (by decide) h).2)]
  have host_st : ∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle wState id = taskState oracle wPre id := by
    intro id hid hne
    have hne_s : taskSlot oracle tid 1 ≠ taskSlot oracle id 1 := by
      intro hEq
      have h1 := (hcol.task_inj tid id 1 1 (by decide) (by decide) hEq).1
      rw [Nat.mod_eq_of_lt htid64, Nat.mod_eq_of_lt hid] at h1
      exact hne h1.symm
    rw [hwSt]; simp only [taskState, modifyPhysicalSlots_single_preserves_other _ _ _ _ hne_s]
  have hesc_upd := totalActiveEscrow_update_single oracle hnxt_st htid_lt (fun id hid hne => by
    simp only [taskActiveEscrow, host_st id hid hne, hesc_st id hid])
  have hbond_upd := totalActiveBond_update_single oracle hnxt_st htid_lt (fun id hid hne => by
    simp only [taskActiveBond, host_st id hid hne, hbond_st id hid])
  have htae_st : taskActiveEscrow oracle wState tid =
      if isActiveEscrowState newSt then taskEscrow oracle w0 tid else 0 := by
    simp only [taskActiveEscrow, hst_new, hesc_st tid htid64, hpre.escrow_eq tid htid64]
  have htab_st : taskActiveBond oracle wState tid =
      if newSt == 5 then taskBond oracle w0 tid else 0 := by
    simp only [taskActiveBond, hst_new, hbond_st tid htid64, hpre.bond_eq tid htid64]
  have htae_pre : taskActiveEscrow oracle wPre tid = taskActiveEscrow oracle w0 tid := by
    simp only [taskActiveEscrow, hpre.state_eq tid htid64, hpre.escrow_eq tid htid64]
  have htab_pre : taskActiveBond oracle wPre tid = taskActiveBond oracle w0 tid := by
    simp only [taskActiveBond, hpre.state_eq tid htid64, hpre.bond_eq tid htid64]
  have hcred_w := hcred.totalWithdrawable_eq hcol
  obtain ⟨hcred_e, hcred_b, hcred_nxt, hcred_cli, hcred_bal⟩ := hcred.preserves_tasks_and_balance hcol
  have hbal_st : wState.selfBalance = wPre.selfBalance := by rw [hwSt]; rfl
  have hinvEnd : SolvencyInvariant oracle wEnd := by
    refine ⟨?_, ?_⟩
    · have hliabPre := hinvPre.1
      simp only [totalLiabilities] at hliabPre ⊢
      rw [hcred_w, hcred_e, hcred_b, hcred_bal, hbal_st, hw_st]
      omega
    · intro id hid hge
      rw [hcred_nxt, hnxt_st] at hge
      rw [hcred_cli id hid, hcli_st id hid]
      exact hinvPre.2 id hid hge
  exact hfinal.preserves_solvency hinvEnd

/-- Universal active-to-active (zero-bond) transition solvency lemma: handles
    `claimTask` (`0→1`), `reclaimExpiredClaim` (`1→0`), `submitWork` (`1→2`),
    `approveTask` (`2→7`), `submitCommittedWork` (`0→3`), `verifyTaskAttested` A/C (`2|7→0|3`). -/
private theorem solvency_preserved_by_active_state_change {oracle : DenoteOracle}
    {w0 w1 : Verity.ContractState} {tid : Nat}
    (hinv0 : SolvencyInvariant oracle w0)
    (htid64 : tid < 2 ^ 64) (hc_ne0 : taskClient oracle w0 tid ≠ 0)
    (hact0 : isActiveEscrowState (taskState oracle w0 tid) = true)
    (hn5_0 : taskState oracle w0 tid ≠ 5)
    (hact1 : isActiveEscrowState (taskState oracle w1 tid) = true)
    (hn5_1 : taskState oracle w1 tid ≠ 5)
    (host : ∀ id, id < 2 ^ 64 → id ≠ tid → taskState oracle w1 id = taskState oracle w0 id)
    (hcli : ∀ id, id < 2 ^ 64 → taskClient oracle w1 id = taskClient oracle w0 id)
    (hesc : ∀ id, id < 2 ^ 64 → taskEscrow oracle w1 id = taskEscrow oracle w0 id)
    (hbond : ∀ id, id < 2 ^ 64 → taskBond oracle w1 id = taskBond oracle w0 id)
    (hw : ∀ a, a < 2 ^ 160 → withdrawableVal oracle w1 a = withdrawableVal oracle w0 a)
    (hnxt : nextTaskIdVal w1 = nextTaskIdVal w0)
    (hbal : w1.selfBalance = w0.selfBalance) :
    SolvencyInvariant oracle w1 := by
  have htid_lt : tid < nextTaskIdVal w0 := tid_lt_nextTaskId_of_client_ne0 hinv0 htid64 hc_ne0
  have hw_eq : totalWithdrawable oracle w1 = totalWithdrawable oracle w0 := by
    unfold totalWithdrawable; exact Finset.sum_congr rfl fun a _ => hw a.val a.isLt
  have hesc_upd := totalActiveEscrow_update_single oracle hnxt htid_lt (fun id hid hne => by
    simp only [taskActiveEscrow, host id hid hne, hesc id hid])
  have hbond_upd := totalActiveBond_update_single oracle hnxt htid_lt (fun id hid hne => by
    simp only [taskActiveBond, host id hid hne, hbond id hid])
  have htae : taskActiveEscrow oracle w1 tid = taskActiveEscrow oracle w0 tid := by
    simp only [taskActiveEscrow, hact0, hact1, ↓reduceIte, hesc tid htid64]
  have htab : taskActiveBond oracle w1 tid = taskActiveBond oracle w0 tid := by
    simp only [taskActiveBond, beq_iff_eq, hn5_0, hn5_1, ↓reduceIte]
  refine ⟨?_, ?_⟩
  · have hliab0 := hinv0.1
    simp only [totalLiabilities] at hliab0 ⊢
    rw [hw_eq, hbal]; omega
  · intro id hid hge
    rw [hnxt] at hge
    rw [hcli id hid]; exact hinv0.2 id hid hge

/-! ### Section 7.3: Complete 36-Function Solvency-Inert Classification (`by decide`) -/

/-- Index predicate identifying the 36 solvency-inert functions in `shillbotEscrowModel`
    (all getters, ownership admin, `setConfig`, `commitWork`, `pause`, `unpause`). -/
def isInertFnIdx (i : Nat) : Bool :=
  i ≤ 21 || i == 26 || (36 ≤ i && i ≤ 45) || (48 ≤ i && i ≤ 50)

/-- Index predicate identifying the 2 payable functions (`createTask` = 22, `challengeTask` = 31). -/
def isPayableFnIdx (i : Nat) : Bool :=
  i == 22 || i == 31

private theorem inert_fns_0_19 :
    (List.range 20).all (fun i =>
      if h : i < shillbotEscrowModel.functions.length then
        isSolvencyInertList (shillbotEscrowModel.functions[i]'h).body
      else false) = true := by decide

private theorem inert_fn_20 :
    isSolvencyInertList (escrowFn 20).body = true := by decide

private theorem inert_fn_21 :
    isSolvencyInertList (escrowFn 21).body = true := by
  have hsp : (escrowFn 21).body = (escrowFn 21).body.take 40 ++ (escrowFn 21).body.drop 40 :=
    (List.take_append_drop 40 _).symm
  have h1 : isSolvencyInertList ((escrowFn 21).body.take 40) = true := by decide
  have h2 : isSolvencyInertList ((escrowFn 21).body.drop 40) = true := by decide
  rw [hsp, isSolvencyInertList_append, h1, h2]; rfl

private theorem inert_fn_26 :
    isSolvencyInertList (escrowFn 26).body = true := by decide

private theorem inert_fns_36_45 :
    (List.range 10).all (fun k =>
      if h : 36 + k < shillbotEscrowModel.functions.length then
        isSolvencyInertList (shillbotEscrowModel.functions[36 + k]'h).body
      else false) = true := by decide

private theorem inert_fns_48_50 :
    isSolvencyInertList (escrowFn 48).body = true ∧
    isSolvencyInertList (escrowFn 49).body = true ∧
    isSolvencyInertList (escrowFn 50).body = true := by decide

/-- Machine-checked verification that ALL 36 non-financial functions in `shillbotEscrowModel`
    pass the `isSolvencyInertList` soundness checker. -/
theorem shillbotEscrow_all_36_inert_functions :
    ∀ (i : Nat) (hi : i < shillbotEscrowModel.functions.length),
      isInertFnIdx i = true →
      isSolvencyInertList (escrowFn i hi).body = true := by
  intro i hi hidx
  have hlen : shillbotEscrowModel.functions.length = 51 := shillbotEscrow_function_count
  by_cases h20 : i < 20
  · have hmem : i ∈ List.range 20 := List.mem_range.mpr h20
    have hall := List.all_eq_true.mp inert_fns_0_19 i hmem
    simpa [escrowFn, hi] using hall
  · by_cases hEq20 : i = 20
    · subst hEq20; exact inert_fn_20
    · by_cases hEq21 : i = 21
      · subst hEq21; exact inert_fn_21
      · by_cases hEq26 : i = 26
        · subst hEq26; exact inert_fn_26
        · by_cases h36 : 36 ≤ i ∧ i ≤ 45
          · have hmem : i - 36 ∈ List.range 10 := List.mem_range.mpr (by omega)
            have hall := List.all_eq_true.mp inert_fns_36_45 (i - 36) hmem
            have hadd : 36 + (i - 36) = i := by omega
            simpa [escrowFn, hadd, hi] using hall
          · by_cases hEq48 : i = 48
            · subst hEq48; exact inert_fns_48_50.1
            · by_cases hEq49 : i = 49
              · subst hEq49; exact inert_fns_48_50.2.1
              · by_cases hEq50 : i = 50
                · subst hEq50; exact inert_fns_48_50.2.2
                · exfalso
                  simp only [isInertFnIdx, Bool.or_eq_true, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq] at hidx
                  omega

/-! ### Section 7.4: EVM Transaction Preparation, ABI Bindings, & Arbitrary-Depth Reentrancy -/

/-- EVM pre-execution message-call / transaction funding relation:
    - Persistent storage is unchanged from `before` to `prepared`.
    - For payable entry points (`createTask` = 22, `challengeTask` = 31), EVM funds `msgValue`
      into `selfBalance` without overflow (`before.selfBalance + msgValue ≤ prepared.selfBalance`,
      also permitting arbitrary unsolicited ETH inflows via `SELFDESTRUCT` or block rewards!).
    - For non-payable entry points, `selfBalance` never decreases (`before.selfBalance ≤ prepared.selfBalance`). -/
structure EvmTxPrepare (fnIdx : Nat) (before prepared : Verity.ContractState) : Prop where
  storage_eq : ∀ slot, prepared.storage slot = before.storage slot
  balance_ge :
    if isPayableFnIdx fnIdx then
      before.selfBalance.val + prepared.msgValue.val ≤ prepared.selfBalance.val
    else
      before.selfBalance.val ≤ prepared.selfBalance.val

private theorem totalLiabilities_eq_of_storage_eq {oracle : DenoteOracle}
    {w1 w2 : Verity.ContractState} (hsto : ∀ slot, w2.storage slot = w1.storage slot) :
    totalLiabilities oracle w2 = totalLiabilities oracle w1 := by
  have hw : totalWithdrawable oracle w2 = totalWithdrawable oracle w1 := by
    unfold totalWithdrawable; exact Finset.sum_congr rfl fun a _ => by simp [withdrawableVal, hsto]
  have hnxt : nextTaskIdVal w2 = nextTaskIdVal w1 := by simp [nextTaskIdVal, hsto]
  have he : totalActiveEscrow oracle w2 = totalActiveEscrow oracle w1 := by
    unfold totalActiveEscrow; rw [hnxt]
    exact Finset.sum_congr rfl fun id _ => by simp [taskActiveEscrow, taskState, taskEscrow, hsto]
  have hb : totalActiveBond oracle w2 = totalActiveBond oracle w1 := by
    unfold totalActiveBond; rw [hnxt]
    exact Finset.sum_congr rfl fun id _ => by simp [taskActiveBond, taskState, taskBond, hsto]
  simp only [totalLiabilities, hw, he, hb]

private theorem EvmTxPrepare.preserves_solvency_nonpayable {oracle : DenoteOracle}
    {fnIdx : Nat} {before prepared : Verity.ContractState}
    (hnp : isPayableFnIdx fnIdx = false)
    (hprep : EvmTxPrepare fnIdx before prepared)
    (hinv : SolvencyInvariant oracle before) :
    SolvencyInvariant oracle prepared := by
  have hbal := hprep.balance_ge
  simp only [hnp, Bool.false_eq_true, ↓reduceIte] at hbal
  have hliab : totalLiabilities oracle prepared = totalLiabilities oracle before :=
    totalLiabilities_eq_of_storage_eq hprep.storage_eq
  refine ⟨by rw [hliab]; exact Nat.le_trans hinv.1 hbal, ?_⟩
  intro id hid hge
  have hnxt : nextTaskIdVal prepared = nextTaskIdVal before := by
    simp only [nextTaskIdVal, hprep.storage_eq 5]
  rw [hnxt] at hge
  simp only [taskClient, hprep.storage_eq (taskSlot oracle id 0)]
  exact hinv.2 id hid hge

/-- Solidity ABI scalar-binding validity for functions reading `.param "taskId"` (`uint64`)
    or `.param "to"` (`address`). Note: `createTask`, `withdraw`, `submitCommittedWork`,
    `verifyTaskAttested`, and all 36 inert functions need NO binding precondition at all! -/
def ValidEscrowBindings (fnIdx : Nat) (bindings : Env) : Prop :=
  if fnIdx = 23 ∨ fnIdx = 24 ∨ fnIdx = 25 ∨ fnIdx = 28 ∨ fnIdx = 29 ∨
     fnIdx = 31 ∨ fnIdx = 32 ∨ fnIdx = 33 ∨ fnIdx = 34 ∨ fnIdx = 35 then
    lookupValue bindings "taskId" < 2 ^ 64
  else if fnIdx = 47 then
    lookupValue bindings "to" < 2 ^ 160
  else
    True

/-- Mutual-style depth-indexed external-call adversary model (`EscrowReentrantAdversary`):
    models ANY EVM external callee (EOA, benign contract, or malicious reentrant attacker)
    executing during `withdraw()` / `withdrawFor(to)`'s ETH transfer `CALL`:
    - At depth `0`: external `CALL` cannot reenter `shillbotEscrowModel`; on success, storage is
      unchanged and `selfBalance` does not decrease.
    - At depth `d + 1`: on success, the external `CALL` transitions `paidWorld` to `observed.world`
      via ANY finite sequence (`EscrowCallbackTrace`) of:
      (a) benign external steps (preserving storage, non-decreasing `selfBalance`, e.g., forced ETH inflow), OR
      (b) arbitrary reentrant calls to ANY of the 51 `shillbotEscrowModel` entry points with valid
          `EvmTxPrepare` & `ValidEscrowBindings` and adversary nesting depth `d`! -/
abbrev EscrowByteAdversary :=
  ByteExternalCall.Adversary Verity.ContractState Verity.StorageKey

def EscrowCallbackStep (oracle : DenoteOracle)
    (advPred : Option EscrowByteAdversary → Prop)
    (w1 w2 : Verity.ContractState) : Prop :=
  ((∀ slot, w2.storage slot = w1.storage slot) ∧ w1.selfBalance.val ≤ w2.selfBalance.val) ∨
  ∃ (fnIdx : Fin shillbotEscrowModel.functions.length) (s : DenoteState) (res : FrameResult),
    EvmTxPrepare fnIdx.val w1 s.world ∧
    ValidEscrowBindings fnIdx.val s.bindings ∧
    advPred s.byteCallAdversary ∧
    finishFrame w1 (execStmtList oracle escrowFields s (escrowFn fnIdx.val fnIdx.isLt).body) = .ok res ∧
    w2 = res.world

inductive EscrowCallbackTrace (oracle : DenoteOracle)
    (advPred : Option EscrowByteAdversary → Prop) :
    Verity.ContractState → Verity.ContractState → Prop where
  | nil (w : Verity.ContractState) : EscrowCallbackTrace oracle advPred w w
  | cons {w1 w2 w3 : Verity.ContractState}
      (hstep : EscrowCallbackStep oracle advPred w1 w2)
      (hrest : EscrowCallbackTrace oracle advPred w2 w3) :
      EscrowCallbackTrace oracle advPred w1 w3

def EscrowReentrantAdversary (oracle : DenoteOracle) :
    Nat → Option EscrowByteAdversary → Prop
  | 0, none => True
  | 0, some adv =>
      ∀ req paidWorld observed,
        ByteExternalCall.executeChecked adv req paidWorld = .ok observed →
        observed.success = true →
        (∀ slot, observed.world.storage slot = paidWorld.storage slot) ∧
        paidWorld.selfBalance.val ≤ observed.world.selfBalance.val
  | _ + 1, none => True
  | d + 1, some adv =>
      ∀ req paidWorld observed,
        ByteExternalCall.executeChecked adv req paidWorld = .ok observed →
        observed.success = true →
        EscrowCallbackTrace oracle (EscrowReentrantAdversary oracle d) paidWorld observed.world

/-! ### Section 7.5: Main Tier-2 Inductive Global ETH Solvency Theorems (ALL 51 Entry Points!) -/

/-- Helper for `withdraw` & `withdrawFor`: given solvency at `s.world` and `withdrawCore`'s
    CEI postconditions, proves solvency at `paidWorld` (for BOTH self-transfer and external transfer),
    applies the adversary's solvency preservation to reach `observed.world`, and restores
    `reentrancyLock := 1` while preserving global solvency into `result.world`. -/
private theorem solvency_preserved_by_withdraw_post {oracle : DenoteOracle}
    (hcol : NoSlotCollision oracle) {sWorld resultWorld preCallWorld paidWorld : Verity.ContractState}
    {recipient : Nat}
    {observed : ByteExternalCall.Observation Verity.ContractState Verity.StorageKey}
    (hinvS : SolvencyInvariant oracle sWorld)
    (hrec_lt : recipient < 2 ^ 160)
    (hamt_le : withdrawableVal oracle sWorld recipient ≤ sWorld.selfBalance.val)
    (hpre_zero : withdrawableVal oracle preCallWorld recipient = 0)
    (hpre_other : ∀ a, a < 2 ^ 160 → a ≠ recipient →
      withdrawableVal oracle preCallWorld a = withdrawableVal oracle sWorld a)
    (hpre_bal : preCallWorld.selfBalance = sWorld.selfBalance)
    (hpre_tasks : ∀ id off, off < 12 → preCallWorld.storage (taskSlot oracle id off) =
      sWorld.storage (taskSlot oracle id off))
    (hpre_slot5 : preCallWorld.storage 5 = sWorld.storage 5)
    (hpaid : paidWorld = (if recipient % 2 ^ 160 == preCallWorld.thisAddress.val then preCallWorld
      else { preCallWorld with selfBalance := preCallWorld.selfBalance - Uint256.ofNat (withdrawableVal oracle sWorld recipient) }))
    (hadv_pres : SolvencyInvariant oracle paidWorld → SolvencyInvariant oracle observed.world)
    (hres_sto : ∀ slot, resultWorld.storage slot =
      (observed.world.writePhysicalSlots [rawReentrancyLockSlot] (Uint256.ofNat 1)).storage slot)
    (hres_bal : resultWorld.selfBalance = observed.world.selfBalance) :
    SolvencyInvariant oracle resultWorld := by
  let amt := withdrawableVal oracle sWorld recipient
  -- 1. Accounting for preCallWorld: totalWithdrawable decreased by `amt`, tasks unchanged!
  have hw_pre : totalWithdrawable oracle preCallWorld + amt = totalWithdrawable oracle sWorld := by
    have hupd := totalWithdrawable_update hrec_lt hpre_other
    rw [hpre_zero, Nat.add_zero] at hupd; exact hupd
  have hnxt_pre : nextTaskIdVal preCallWorld = nextTaskIdVal sWorld := by
    simp only [nextTaskIdVal, hpre_slot5]
  have he_pre : totalActiveEscrow oracle preCallWorld = totalActiveEscrow oracle sWorld := by
    unfold totalActiveEscrow; rw [hnxt_pre]
    apply Finset.sum_congr rfl; intro id _
    simp only [taskActiveEscrow, taskState, taskEscrow,
      hpre_tasks id 1 (by decide), hpre_tasks id 2 (by decide)]
  have hb_pre : totalActiveBond oracle preCallWorld = totalActiveBond oracle sWorld := by
    unfold totalActiveBond; rw [hnxt_pre]
    apply Finset.sum_congr rfl; intro id _
    simp only [taskActiveBond, taskState, taskBond,
      hpre_tasks id 1 (by decide), hpre_tasks id 11 (by decide)]
  have hcli_pre : ∀ id, id < 2 ^ 64 → taskClient oracle preCallWorld id = taskClient oracle sWorld id := by
    intro id _; simp only [taskClient, hpre_tasks id 0 (by decide)]
  -- 2. Prove `SolvencyInvariant oracle paidWorld` (both self-transfer and external transfer!)
  have hinvPaid : SolvencyInvariant oracle paidWorld := by
    have hliabS := hinvS.1
    simp only [totalLiabilities] at hliabS
    by_cases hself : (recipient % 2 ^ 160 == preCallWorld.thisAddress.val) = true
    · rw [hpaid, if_pos hself]
      refine ⟨?_, ?_⟩
      · simp only [totalLiabilities, he_pre, hb_pre, hpre_bal]; omega
      · intro id hid hge; rw [hnxt_pre] at hge; rw [hcli_pre id hid]; exact hinvS.2 id hid hge
    · rw [hpaid, if_neg hself]
      have hbal_sub : (preCallWorld.selfBalance - Uint256.ofNat amt).val = sWorld.selfBalance.val - amt := by
        have hEq : preCallWorld.selfBalance = Uint256.ofNat sWorld.selfBalance.val := by
          rw [hpre_bal]
          apply Uint256.ext
          simp only [Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
          exact (Nat.mod_eq_of_lt sWorld.selfBalance.isLt).symm
        rw [hEq]
        exact checked_sub_val sWorld.selfBalance.isLt hamt_le
      refine ⟨?_, ?_⟩
      · change totalWithdrawable oracle preCallWorld + totalActiveEscrow oracle preCallWorld +
            totalActiveBond oracle preCallWorld ≤ (preCallWorld.selfBalance - Uint256.ofNat amt).val
        rw [he_pre, hb_pre, hbal_sub]; omega
      · intro id hid hge
        change nextTaskIdVal preCallWorld ≤ id at hge
        rw [hnxt_pre] at hge
        change taskClient oracle preCallWorld id = 0
        rw [hcli_pre id hid]; exact hinvS.2 id hid hge
  -- 3. Adversary callback preserves solvency (`paidWorld → observed.world`)
  have hinvObs : SolvencyInvariant oracle observed.world := hadv_pres hinvPaid
  -- 4. Restoring `rawReentrancyLockSlot := 1` preserves `SolvencyStateEq`!
  have hsolLock : SolvencyStateEq oracle observed.world resultWorld := by
    refine ⟨hres_bal.symm, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · simp only [nextTaskIdVal, hres_sto 5, writePhysicalSlots_single_preserves_other _ _ _ _
        (by unfold rawReentrancyLockSlot; decide : rawReentrancyLockSlot ≠ 5)]
    · intro a _
      simp only [withdrawableVal, hres_sto (withdrawableSlot oracle a),
        writePhysicalSlots_single_preserves_other _ _ _ _
          (hcol.scalar_ne_withdrawable rawReentrancyLockSlot a (by simp [isScalarSlot]))]
    · intro id _
      simp only [taskClient, hres_sto (taskSlot oracle id 0),
        writePhysicalSlots_single_preserves_other _ _ _ _
          (hcol.scalar_ne_task rawReentrancyLockSlot id 0 (by simp [isScalarSlot]) (by decide))]
    · intro id _
      simp only [taskState, hres_sto (taskSlot oracle id 1),
        writePhysicalSlots_single_preserves_other _ _ _ _
          (hcol.scalar_ne_task rawReentrancyLockSlot id 1 (by simp [isScalarSlot]) (by decide))]
    · intro id _
      simp only [taskEscrow, hres_sto (taskSlot oracle id 2),
        writePhysicalSlots_single_preserves_other _ _ _ _
          (hcol.scalar_ne_task rawReentrancyLockSlot id 2 (by simp [isScalarSlot]) (by decide))]
    · intro id _
      simp only [taskBond, hres_sto (taskSlot oracle id 11),
        writePhysicalSlots_single_preserves_other _ _ _ _
          (hcol.scalar_ne_task rawReentrancyLockSlot id 11 (by simp [isScalarSlot]) (by decide))]
  exact hsolLock.preserves_solvency hinvObs

/-- Factored 51-entry-point solvency step parameterized by any solvency-preserving external-call
    adversary hypothesis `hadv_pres` (eliminating all duplication between depth `0` and `d + 1`). -/
private theorem shillbotEscrow_frame_step_of_adv_preserves (oracle : DenoteOracle)
    (hcol : NoSlotCollision oracle)
    (fnIdx : Fin shillbotEscrowModel.functions.length)
    (before : Verity.ContractState) (s : DenoteState) (result : FrameResult)
    (hinv : SolvencyInvariant oracle before)
    (hprep : EvmTxPrepare fnIdx.val before s.world)
    (hbind : ValidEscrowBindings fnIdx.val s.bindings)
    (hadv_pres : ∀ (adv : EscrowByteAdversary) req paidWorld observed,
      s.byteCallAdversary = some adv →
      ByteExternalCall.executeChecked adv req paidWorld = .ok observed →
      observed.success = true →
      SolvencyInvariant oracle paidWorld → SolvencyInvariant oracle observed.world)
    (hexec : finishFrame before (execStmtList oracle escrowFields s (escrowFn fnIdx.val fnIdx.isLt).body) = .ok result) :
    SolvencyInvariant oracle result.world := by
  cases hsuc : result.success with
  | false =>
    have hrb := finishFrame_failed_world before _ result hexec hsuc
    rw [hrb]; exact hinv
  | true =>
    by_cases hinert : isInertFnIdx fnIdx.val = true
    · have hnp : isPayableFnIdx fnIdx.val = false := by
        simp only [isInertFnIdx, isPayableFnIdx, Bool.or_eq_true, Bool.and_eq_true,
          decide_eq_true_eq, beq_iff_eq, Bool.or_eq_false_iff, beq_eq_false_iff_ne] at hinert ⊢
        omega
      have hinvS := hprep.preserves_solvency_nonpayable hnp hinv
      have hsol := finishFrame_inert_solvency hcol
        (shillbotEscrow_all_36_inert_functions fnIdx.val fnIdx.isLt hinert) hexec hsuc
      exact hsol.preserves_solvency hinvS
    · rcases fnIdx with ⟨idx, hidx⟩
      have hlen : shillbotEscrowModel.functions.length = 51 := shillbotEscrow_function_count
      have hcase : idx = 22 ∨ idx = 23 ∨ idx = 24 ∨ idx = 25 ∨ idx = 27 ∨ idx = 28 ∨
                   idx = 29 ∨ idx = 30 ∨ idx = 31 ∨ idx = 32 ∨ idx = 33 ∨ idx = 34 ∨
                   idx = 35 ∨ idx = 46 ∨ idx = 47 := by
        simp only [isInertFnIdx, Bool.or_eq_true, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq] at hinert
        omega
      rcases hcase with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl
      · -- 22: createTask (payable)
        obtain ⟨_, _, _, hnxt_res, _, hst_new, hesc_new,
          hocli, host, hoesc, hobond, hw_res, hbal_res⟩ :=
          createTask_core_spec oracle hcol before s result hexec hsuc
        have hbal_prep : before.selfBalance.val + s.world.msgValue.val ≤ s.world.selfBalance.val := by
          simpa [isPayableFnIdx] using hprep.balance_ge
        have hnxt_eq : nextTaskIdVal s.world = nextTaskIdVal before := by
          simp only [nextTaskIdVal, hprep.storage_eq 5]
        have hliab_s : totalLiabilities oracle s.world = totalLiabilities oracle before :=
          totalLiabilities_eq_of_storage_eq hprep.storage_eq
        have hw_eq : totalWithdrawable oracle result.world = totalWithdrawable oracle s.world := by
          unfold totalWithdrawable; exact Finset.sum_congr rfl fun a _ => hw_res a.val a.isLt
        have he_eq : totalActiveEscrow oracle result.world =
            totalActiveEscrow oracle s.world + s.world.msgValue.val := by
          unfold totalActiveEscrow
          rw [hnxt_res, Finset.sum_range_succ]
          have hsum_old : ∑ id ∈ Finset.range (nextTaskIdVal s.world), taskActiveEscrow oracle result.world id =
              ∑ id ∈ Finset.range (nextTaskIdVal s.world), taskActiveEscrow oracle s.world id := by
            apply Finset.sum_congr rfl
            intro id hid
            have hid_lt := Finset.mem_range.mp hid
            have hid64 : id < 2 ^ 64 := Nat.lt_trans hid_lt (nextTaskIdVal_lt s.world)
            simp only [taskActiveEscrow, host id hid64 (Nat.ne_of_lt hid_lt), hoesc id hid64 (Nat.ne_of_lt hid_lt)]
          rw [hsum_old]
          simp [taskActiveEscrow, hst_new, isActiveEscrowState, hesc_new]
        have hb_eq : totalActiveBond oracle result.world = totalActiveBond oracle s.world := by
          unfold totalActiveBond
          rw [hnxt_res, Finset.sum_range_succ]
          have hsum_old : ∑ id ∈ Finset.range (nextTaskIdVal s.world), taskActiveBond oracle result.world id =
              ∑ id ∈ Finset.range (nextTaskIdVal s.world), taskActiveBond oracle s.world id := by
            apply Finset.sum_congr rfl
            intro id hid
            have hid_lt := Finset.mem_range.mp hid
            have hid64 : id < 2 ^ 64 := Nat.lt_trans hid_lt (nextTaskIdVal_lt s.world)
            simp only [taskActiveBond, host id hid64 (Nat.ne_of_lt hid_lt), hobond id hid64 (Nat.ne_of_lt hid_lt)]
          rw [hsum_old]
          simp [taskActiveBond, hst_new]
        refine ⟨?_, ?_⟩
        · have hliab0 := hinv.1
          simp only [totalLiabilities] at hliab0 hliab_s ⊢
          rw [hw_eq, he_eq, hb_eq, hbal_res]; omega
        · intro id hid hge
          rw [hnxt_res] at hge
          have hne : id ≠ nextTaskIdVal s.world := by omega
          rw [hocli id hid hne]
          simp only [taskClient, hprep.storage_eq (taskSlot oracle id 0)]
          exact hinv.2 id hid (by omega)
      · -- 23: cancelTask (`0 → 6`, `client += escrow`)
        have hinvS := hprep.preserves_solvency_nonpayable rfl hinv
        have htid64 : lookupValue s.bindings "taskId" < 2 ^ 64 := by simpa [ValidEscrowBindings] using hbind
        obtain ⟨hc_ne0, hst0, _, _, _, _, _, hst_res, hw_cli, hw_other, host, hcli, hesc, hbond, hnxt, hbal⟩ :=
          cancelTask_core_spec oracle hcol before s result hexec hsuc
        set tid := lookupValue s.bindings "taskId"
        rw [Nat.mod_eq_of_lt htid64] at host
        have htid_lt : tid < nextTaskIdVal s.world := tid_lt_nextTaskId_of_client_ne0 hinvS htid64 hc_ne0
        have hw_upd := totalWithdrawable_update (taskClient_lt oracle s.world tid) hw_other
        have he_upd := totalActiveEscrow_update_single oracle hnxt htid_lt (fun id hid hne => by
          simp only [taskActiveEscrow, host id hid hne, hesc id hid])
        have hb_upd := totalActiveBond_update_single oracle hnxt htid_lt (fun id hid hne => by
          simp only [taskActiveBond, host id hid hne, hbond id hid])
        have htae0 : taskActiveEscrow oracle s.world tid = taskEscrow oracle s.world tid := by
          simp [taskActiveEscrow, hst0, isActiveEscrowState]
        have htae1 : taskActiveEscrow oracle result.world tid = 0 := by
          simp [taskActiveEscrow, hst_res, isActiveEscrowState]
        have htab0 : taskActiveBond oracle s.world tid = 0 := by simp [taskActiveBond, hst0]
        have htab1 : taskActiveBond oracle result.world tid = 0 := by simp [taskActiveBond, hst_res]
        refine ⟨?_, ?_⟩
        · have hliabS := hinvS.1
          simp only [totalLiabilities] at hliabS ⊢
          rw [hbal]; omega
        · intro id hid hge; rw [hnxt] at hge; rw [hcli id hid]; exact hinvS.2 id hid hge
      · -- 24: claimTask (`0 → 1`)
        have hinvS := hprep.preserves_solvency_nonpayable rfl hinv
        have htid64 : lookupValue s.bindings "taskId" < 2 ^ 64 := by simpa [ValidEscrowBindings] using hbind
        obtain ⟨_, hc, hst0, hst1, host, hcli, hesc, hbond, hw, hnxt, hbal⟩ :=
          claimTask_core_spec oracle hcol before s result htid64 hexec hsuc
        exact solvency_preserved_by_active_state_change hinvS htid64 hc
          (by simp [hst0, isActiveEscrowState]) (by omega)
          (by simp [hst1, isActiveEscrowState]) (by omega)
          host hcli hesc hbond hw hnxt hbal
      · -- 25: reclaimExpiredClaim (`1 → 0`)
        have hinvS := hprep.preserves_solvency_nonpayable rfl hinv
        have htid64 : lookupValue s.bindings "taskId" < 2 ^ 64 := by simpa [ValidEscrowBindings] using hbind
        obtain ⟨hc, hst1, hst0, host, hcli, hesc, hbond, hw, hnxt, hbal⟩ :=
          reclaimExpiredClaim_core_spec oracle hcol before s result htid64 hexec hsuc
        exact solvency_preserved_by_active_state_change hinvS htid64 hc
          (by simp [hst1, isActiveEscrowState]) (by omega)
          (by simp [hst0, isActiveEscrowState]) (by omega)
          host hcli hesc hbond hw hnxt hbal
      · -- 27: submitCommittedWork (`0 → 3`, ECDSA + keccak + .forEach)
        have hinvS := hprep.preserves_solvency_nonpayable rfl hinv
        obtain ⟨htid64, hc, hst0, hst3, host, hcli, hesc, hbond, hw, hnxt, hbal⟩ :=
          submitCommittedWork_core_spec oracle hcol before s result hexec hsuc
        exact solvency_preserved_by_active_state_change hinvS htid64 hc
          (by simp [hst0, isActiveEscrowState]) (by omega)
          (by simp [hst3, isActiveEscrowState]) (by omega)
          host hcli hesc hbond hw hnxt hbal
      · -- 28: submitWork (`1 → 2`)
        have hinvS := hprep.preserves_solvency_nonpayable rfl hinv
        have htid64 : lookupValue s.bindings "taskId" < 2 ^ 64 := by simpa [ValidEscrowBindings] using hbind
        obtain ⟨_, hc, hst1, _, hst2, host, hcli, hesc, hbond, hw, hnxt, hbal⟩ :=
          submitWork_core_spec oracle hcol before s result htid64 hexec hsuc
        exact solvency_preserved_by_active_state_change hinvS htid64 hc
          (by simp [hst1, isActiveEscrowState]) (by omega)
          (by simp [hst2, isActiveEscrowState]) (by omega)
          host hcli hesc hbond hw hnxt hbal
      · -- 29: approveTask (`2 → 7`)
        have hinvS := hprep.preserves_solvency_nonpayable rfl hinv
        have htid64 : lookupValue s.bindings "taskId" < 2 ^ 64 := by simpa [ValidEscrowBindings] using hbind
        obtain ⟨_, hc, hst2, _, _, hst7, host, hcli, hesc, hbond, hw, hnxt, hbal⟩ :=
          approveTask_core_spec oracle hcol before s result htid64 hexec hsuc
        exact solvency_preserved_by_active_state_change hinvS htid64 hc
          (by simp [hst2, isActiveEscrowState]) (by omega)
          (by simp [hst7, isActiveEscrowState]) (by omega)
          host hcli hesc hbond hw hnxt hbal
      · -- 30: verifyTaskAttested (3 branches: `2|7 → 0`, `2|7 → 3`, `2|7 → 4 + client += escrow`)
        have hinvS := hprep.preserves_solvency_nonpayable rfl hinv
        obtain ⟨htid64, hc, hst27, hbr⟩ := verifyTaskAttested_core_spec oracle hcol before s result hexec hsuc
        have hact0 : isActiveEscrowState (taskState oracle s.world (calldataloadWord s.selector s.world.calldata 4)) = true := by
          rcases hst27 with h | h <;> simp [h, isActiveEscrowState]
        have hn5_0 : taskState oracle s.world (calldataloadWord s.selector s.world.calldata 4) ≠ 5 := by
          rcases hst27 with h | h <;> omega
        rcases hbr with ⟨hst03, host, hcli, hesc, hbond, hw, hnxt, hbal⟩ |
                        ⟨hst4, host, hcli, hesc, hbond, _, hw_cli, hw_other, hnxt, hbal⟩
        · exact solvency_preserved_by_active_state_change hinvS htid64 hc hact0 hn5_0
            (by rcases hst03 with h | h <;> simp [h, isActiveEscrowState])
            (by rcases hst03 with h | h <;> omega)
            host hcli hesc hbond hw hnxt hbal
        · set tid := calldataloadWord s.selector s.world.calldata 4
          have htid_lt : tid < nextTaskIdVal s.world := tid_lt_nextTaskId_of_client_ne0 hinvS htid64 hc
          have hw_upd := totalWithdrawable_update (taskClient_lt oracle s.world tid) hw_other
          have he_upd := totalActiveEscrow_update_single oracle hnxt htid_lt (fun id hid hne => by
            simp only [taskActiveEscrow, host id hid hne, hesc id hid])
          have hb_upd := totalActiveBond_update_single oracle hnxt htid_lt (fun id hid hne => by
            simp only [taskActiveBond, host id hid hne, hbond id hid])
          have htae0 : taskActiveEscrow oracle s.world tid = taskEscrow oracle s.world tid := by
            simp [taskActiveEscrow, hact0]
          have htae1 : taskActiveEscrow oracle result.world tid = 0 := by
            simp [taskActiveEscrow, hst4, isActiveEscrowState]
          have htab0 : taskActiveBond oracle s.world tid = 0 := by simp [taskActiveBond, hn5_0]
          have htab1 : taskActiveBond oracle result.world tid = 0 := by simp [taskActiveBond, hst4]
          refine ⟨?_, ?_⟩
          · have hliabS := hinvS.1; simp only [totalLiabilities] at hliabS ⊢; rw [hbal]; omega
          · intro id hid hge; rw [hnxt] at hge; rw [hcli id hid]; exact hinvS.2 id hid hge
      · -- 31: challengeTask (payable, `3 → 5`, `bond := msgValue`)
        have htid64 : lookupValue s.bindings "taskId" < 2 ^ 64 := by simpa [ValidEscrowBindings] using hbind
        obtain ⟨hc, hst3, _, hst5, hbond_new, host, hobond, hcli, hesc, hw, hnxt, hbal⟩ :=
          challengeTask_core_spec oracle hcol before s result htid64 hexec hsuc
        have hbal_prep : before.selfBalance.val + s.world.msgValue.val ≤ s.world.selfBalance.val := by
          simpa [isPayableFnIdx] using hprep.balance_ge
        have hliab_s : totalLiabilities oracle s.world = totalLiabilities oracle before :=
          totalLiabilities_eq_of_storage_eq hprep.storage_eq
        have hnxt_eq : nextTaskIdVal s.world = nextTaskIdVal before := by
          simp only [nextTaskIdVal, hprep.storage_eq 5]
        set tid := lookupValue s.bindings "taskId"
        have htid_lt : tid < nextTaskIdVal s.world := by
          rw [hnxt_eq]
          have hc_bef : taskClient oracle before tid ≠ 0 := by
            rw [taskClient, ← hprep.storage_eq (taskSlot oracle tid 0)]; exact hc
          exact tid_lt_nextTaskId_of_client_ne0 hinv htid64 hc_bef
        have hw_eq : totalWithdrawable oracle result.world = totalWithdrawable oracle s.world := by
          unfold totalWithdrawable; exact Finset.sum_congr rfl fun a _ => hw a.val a.isLt
        have he_upd := totalActiveEscrow_update_single oracle hnxt htid_lt (fun id hid hne => by
          simp only [taskActiveEscrow, host id hid hne, hesc id hid])
        have hb_upd := totalActiveBond_update_single oracle hnxt htid_lt (fun id hid hne => by
          simp only [taskActiveBond, host id hid hne, hobond id hid hne])
        have htae : taskActiveEscrow oracle result.world tid = taskActiveEscrow oracle s.world tid := by
          simp [taskActiveEscrow, hst3, hst5, isActiveEscrowState, hesc tid htid64]
        have htab0 : taskActiveBond oracle s.world tid = 0 := by simp [taskActiveBond, hst3]
        have htab1 : taskActiveBond oracle result.world tid = s.world.msgValue.val := by
          simp [taskActiveBond, hst5, hbond_new]
        refine ⟨?_, ?_⟩
        · have hliab0 := hinv.1; simp only [totalLiabilities] at hliab0 hliab_s ⊢
          rw [hw_eq, hbal]; omega
        · intro id hid hge; rw [hnxt, hnxt_eq] at hge; rw [hcli id hid]
          simp only [taskClient, hprep.storage_eq (taskSlot oracle id 0)]
          exact hinv.2 id hid hge
      · -- 32: resolveChallenge (`5 → 6`, both branches sum = `escrow + bond`)
        have hinvS := hprep.preserves_solvency_nonpayable rfl hinv
        have htid64 : lookupValue s.bindings "taskId" < 2 ^ 64 := by simpa [ValidEscrowBindings] using hbind
        obtain ⟨hc, hst5, wPre, wState, wEnd, credits, hwPre, hwSt, hcred, htail, hsum⟩ :=
          resolveChallenge_core_spec oracle hcol before s result htid64 hexec hsuc
        exact solvency_preserved_by_setState_and_credits hcol hinvS htid64 hc (by decide)
          hwPre hwSt hcred htail (by simp [taskActiveEscrow, taskActiveBond, hst5, isActiveEscrowState, hsum])
      · -- 33: defaultResolve (`5 → 8`, 4-way credits sum = `escrow + bond`)
        have hinvS := hprep.preserves_solvency_nonpayable rfl hinv
        have htid64 : lookupValue s.bindings "taskId" < 2 ^ 64 := by simpa [ValidEscrowBindings] using hbind
        obtain ⟨hc, hst5, _, hcons, wPre, wState, wEnd, hwPre, hwSt, hcred, htail⟩ :=
          defaultResolve_core_spec oracle hcol before s result htid64 hexec hsuc
        exact solvency_preserved_by_setState_and_credits hcol hinvS htid64 hc (by decide)
          hwPre hwSt hcred htail (by
            simp [taskActiveEscrow, taskActiveBond, hst5, isActiveEscrowState]
            omega)
      · -- 34: finalizeTask (`3 → 4`, 3-way credits sum = `escrow`)
        have hinvS := hprep.preserves_solvency_nonpayable rfl hinv
        have htid64 : lookupValue s.bindings "taskId" < 2 ^ 64 := by simpa [ValidEscrowBindings] using hbind
        obtain ⟨hc, hst3, _, hcons, wPre, wState, wEnd, hwPre, hwSt, hcred, htail⟩ :=
          finalizeTask_core_spec oracle hcol before s result htid64 hexec hsuc
        exact solvency_preserved_by_setState_and_credits hcol hinvS htid64 hc (by decide)
          hwPre hwSt hcred htail (by
            simp [taskActiveEscrow, taskActiveBond, hst3, isActiveEscrowState]
            omega)
      · -- 35: expireTask (`{0,1,2,7} → 6`, `client += escrow`)
        have hinvS := hprep.preserves_solvency_nonpayable rfl hinv
        have htid64 : lookupValue s.bindings "taskId" < 2 ^ 64 := by simpa [ValidEscrowBindings] using hbind
        obtain ⟨hc, hst, wPre, wState, wEnd, hwPre, hwSt, hcred, htail⟩ :=
          expireTask_core_spec oracle hcol before s result htid64 hexec hsuc
        have hact : isActiveEscrowState (taskState oracle s.world (lookupValue s.bindings "taskId")) = true := by
          rcases hst with h | h | h | h <;> simp [h, isActiveEscrowState]
        exact solvency_preserved_by_setState_and_credits hcol hinvS htid64 hc (by decide)
          hwPre hwSt hcred htail (by
            have h6a : isActiveEscrowState 6 = false := rfl
            have h6b : (6 == 5) = false := rfl
            simp only [taskActiveEscrow, taskActiveBond, hact, h6a, h6b, ↓reduceIte,
              Bool.false_eq_true, List.map_cons, List.map_nil, List.sum_cons, List.sum_nil,
              Nat.zero_add, Nat.add_zero]
            omega)
      · -- 46: withdraw (CEI + external CALL)
        have hinvS := hprep.preserves_solvency_nonpayable rfl hinv
        obtain ⟨_, _, hamt_le, adv, _, obs, _, paidW,
          hadv_eq, _, hpre_zero, hpre_other, _, hpre_bal, hpre_tasks, hpre_slot5,
          hpaid, hchk, hobs_suc, hres_sto, hres_bal⟩ :=
          withdraw_core_spec oracle hcol before s result hexec hsuc
        exact solvency_preserved_by_withdraw_post hcol hinvS s.world.sender.isLt hamt_le
          hpre_zero hpre_other hpre_bal hpre_tasks hpre_slot5 hpaid
          (hadv_pres adv _ paidW obs hadv_eq hchk hobs_suc) hres_sto hres_bal
      · -- 47: withdrawFor (CEI + external CALL)
        have hinvS := hprep.preserves_solvency_nonpayable rfl hinv
        have hto_lt : lookupValue s.bindings "to" < 2 ^ 160 := by simpa [ValidEscrowBindings] using hbind
        obtain ⟨_, _, hamt_le, adv, _, obs, _, paidW,
          hadv_eq, _, hpre_zero, hpre_other, _, hpre_bal, hpre_tasks, hpre_slot5,
          hpaid, hchk, hobs_suc, hres_sto, hres_bal⟩ :=
          withdrawFor_core_spec oracle hcol before s result hto_lt hexec hsuc
        exact solvency_preserved_by_withdraw_post hcol hinvS hto_lt hamt_le
          hpre_zero hpre_other hpre_bal hpre_tasks hpre_slot5 hpaid
          (hadv_pres adv _ paidW obs hadv_eq hchk hobs_suc) hres_sto hres_bal

/-- **TIER 2 CORE THEOREM:** Every single execution frame of ANY of the 51 `shillbotEscrowModel`
    entry points (`fnIdx : Fin 51`) preserves `SolvencyInvariant` — covering both reverting frames
    (atomic rollback) and succeeding frames across all 36 inert functions, all 13 lifecycle functions
    (including payable `createTask`/`challengeTask`, ECDSA `submitCommittedWork`/`verifyTaskAttested`,
    and multi-recipient `finalizeTask`/`defaultResolve`/`resolveChallenge`), AND `withdraw`/`withdrawFor`
    under arbitrary-depth reentrant callbacks (`EscrowReentrantAdversary oracle depth`)! -/
theorem shillbotEscrow_single_frame_preserves_solvency (oracle : DenoteOracle)
    (hcol : NoSlotCollision oracle) (depth : Nat) :
    ∀ (fnIdx : Fin shillbotEscrowModel.functions.length)
      (before : Verity.ContractState) (s : DenoteState) (result : FrameResult),
      SolvencyInvariant oracle before →
      EvmTxPrepare fnIdx.val before s.world →
      ValidEscrowBindings fnIdx.val s.bindings →
      EscrowReentrantAdversary oracle depth s.byteCallAdversary →
      finishFrame before (execStmtList oracle escrowFields s (escrowFn fnIdx.val fnIdx.isLt).body) = .ok result →
      SolvencyInvariant oracle result.world := by
  induction depth with
  | zero =>
    intro fnIdx before s result hinv hprep hbind hadv hexec
    apply shillbotEscrow_frame_step_of_adv_preserves oracle hcol fnIdx before s result hinv hprep hbind _ hexec
    intro adv req paidWorld observed hsome hchk hobs hinvP
    rw [hsome] at hadv
    obtain ⟨hsto, hbal⟩ := hadv req paidWorld observed hchk hobs
    exact EvmTxPrepare.preserves_solvency_nonpayable (fnIdx := 0) rfl ⟨hsto, hbal⟩ hinvP
  | succ d ih =>
    have htrace : ∀ w1 w2,
        EscrowCallbackTrace oracle (EscrowReentrantAdversary oracle d) w1 w2 →
        SolvencyInvariant oracle w1 → SolvencyInvariant oracle w2 := by
      intro w1 w2 htr hinv1
      induction htr with
      | nil _ => exact hinv1
      | cons hstep _ ih_tr =>
        apply ih_tr
        rcases hstep with ⟨hsto, hbal⟩ | ⟨subFn, subS, subRes, hsubPrep, hsubBind, hsubAdv, hsubExec, rfl⟩
        · exact EvmTxPrepare.preserves_solvency_nonpayable (fnIdx := 0) rfl ⟨hsto, hbal⟩ hinv1
        · exact ih subFn _ subS subRes hinv1 hsubPrep hsubBind hsubAdv hsubExec
    intro fnIdx before s result hinv hprep hbind hadv hexec
    apply shillbotEscrow_frame_step_of_adv_preserves oracle hcol fnIdx before s result hinv hprep hbind _ hexec
    intro adv req paidWorld observed hsome hchk hobs hinvP
    rw [hsome] at hadv
    exact htrace paidWorld observed.world (hadv req paidWorld observed hchk hobs) hinvP

/-- **TIER 2 TOP-LEVEL `executeBody` SOLVENCY THEOREM:** Every top-level `executeBody` transaction
    to ANY of the 51 `shillbotEscrowModel` entry points (with arbitrary payable value, unsolicited
    ETH inflows, and arbitrary-depth reentrant adversary callbacks) preserves `SolvencyInvariant`! -/
theorem shillbotEscrow_executeBody_preserves_solvency (oracle : DenoteOracle)
    (hcol : NoSlotCollision oracle) (depth : Nat)
    (fnIdx : Fin shillbotEscrowModel.functions.length)
    (before txInput : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hinv : SolvencyInvariant oracle before)
    (hprep : EvmTxPrepare fnIdx.val before txInput)
    (hbind : ValidEscrowBindings fnIdx.val bindings)
    (hadv : EscrowReentrantAdversary oracle depth byteCalls.adversary)
    (hexec : executeBody oracle escrowFields txInput bindings (escrowFn fnIdx.val fnIdx.isLt).body
      shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    SolvencyInvariant oracle result.world := by
  cases hsuc : result.success with
  | false =>
    have hrb := executeBody_failed_world oracle escrowFields txInput bindings _ _ result hexec hsuc
    rw [hrb]
    -- Even on revert, `beginTransaction txInput` has `storage = txInput.storage = before.storage`
    -- and `selfBalance = txInput.selfBalance ≥ before.selfBalance`!
    have hbal_ge : before.selfBalance.val ≤ txInput.selfBalance.val := by
      have hb := hprep.balance_ge
      by_cases hp : isPayableFnIdx fnIdx.val = true
      · rw [if_pos hp] at hb; omega
      · rw [if_neg hp] at hb; exact hb
    have hinv_tx : SolvencyInvariant oracle txInput :=
      EvmTxPrepare.preserves_solvency_nonpayable (fnIdx := 0) rfl ⟨hprep.storage_eq, hbal_ge⟩ hinv
    exact (SolvencyStateEq.of_storage_eq (w1 := txInput) (w2 := beginTransaction txInput) rfl (fun _ => rfl)).preserves_solvency hinv_tx
  | true =>
    have hprep' : EvmTxPrepare fnIdx.val before (beginTransaction txInput) :=
      ⟨hprep.storage_eq, hprep.balance_ge⟩
    have hexec' : finishFrame before
        (execStmtList oracle escrowFields
          (initDenoteState (beginTransaction txInput) bindings byteCalls immutables)
          (escrowFn fnIdx.val fnIdx.isLt).body) = .ok result := by
      rw [executeBody_eq_finishFrame] at hexec
      cases hout : execStmtList oracle escrowFields
          (initDenoteState (beginTransaction txInput) bindings byteCalls immutables)
          (escrowFn fnIdx.val fnIdx.isLt).body with
      | «continue» _ => rw [hout] at hexec; simp [finishFrame] at hexec
      | stop final => rw [hout] at hexec; simp only [finishFrame] at hexec ⊢; exact hexec
      | «return» _ final => rw [hout] at hexec; simp only [finishFrame] at hexec ⊢; exact hexec
      | revert => rw [hout] at hexec; simp [finishFrame] at hexec
      | revertWithData _ => rw [hout] at hexec; simp [finishFrame] at hexec; cases hexec; cases hsuc
    exact shillbotEscrow_single_frame_preserves_solvency oracle hcol depth fnIdx before
      (initDenoteState (beginTransaction txInput) bindings byteCalls immutables) result
      hinv hprep' hbind hadv hexec'

/-- Multi-transaction execution trace over arbitrary sequences of `executeBody` calls to ANY of
    the 51 `shillbotEscrowModel` entry points (with arbitrary nesting depth of reentrant callbacks
    and arbitrary unsolicited ETH inflows between transactions). -/
inductive EscrowTxTrace (oracle : DenoteOracle) :
    Verity.ContractState → Verity.ContractState → Prop where
  | nil (w : Verity.ContractState) : EscrowTxTrace oracle w w
  | step {w1 w2 w3 : Verity.ContractState}
      (depth : Nat)
      (fnIdx : Fin shillbotEscrowModel.functions.length)
      (txInput : Verity.ContractState)
      (bindings : Env)
      (byteCalls : ByteCallEnvironment)
      (immutables : String → Uint256)
      (result : FrameResult)
      (hprep : EvmTxPrepare fnIdx.val w1 txInput)
      (hbind : ValidEscrowBindings fnIdx.val bindings)
      (hadv : EscrowReentrantAdversary oracle depth byteCalls.adversary)
      (hexec : executeBody oracle escrowFields txInput bindings (escrowFn fnIdx.val fnIdx.isLt).body
        shillbotEscrowModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
      (hw2 : w2 = result.world)
      (hrest : EscrowTxTrace oracle w2 w3) :
      EscrowTxTrace oracle w1 w3

/-- **TIER 2 GLOBAL MULTI-TRANSACTION ETH SOLVENCY THEOREM:**
    For ANY finite sequence of transactions `EscrowTxTrace oracle wStart wEnd` across ALL 51
    `shillbotEscrowModel` entry points (including arbitrary-depth reentrant callbacks inside
    `withdraw`/`withdrawFor`, ECDSA-verified `submitCommittedWork`/`verifyTaskAttested`,
    multi-way `finalizeTask`/`defaultResolve`/`resolveChallenge`, payable `createTask`/`challengeTask`,
    reverts, and forced ETH inflows), `SolvencyInvariant` is inductively preserved! -/
theorem shillbotEscrow_global_multi_tx_solvency (oracle : DenoteOracle)
    (hcol : NoSlotCollision oracle) {wStart wEnd : Verity.ContractState}
    (htrace : EscrowTxTrace oracle wStart wEnd)
    (hinit : SolvencyInvariant oracle wStart) :
    SolvencyInvariant oracle wEnd := by
  induction htrace with
  | nil _ => exact hinit
  | step depth fnIdx txInput bindings byteCalls immutables result hprep hbind hadv hexec hw2 _ ih =>
    apply ih
    rw [hw2]
    exact shillbotEscrow_executeBody_preserves_solvency oracle hcol depth fnIdx _ txInput bindings
      result hinit hprep hbind hadv hexec

/-- **TIER 2 END-TO-END COROLLARY FROM GENESIS:**
    Starting from `Verity.defaultState` (contract deployment), in EVERY state `w` reachable by
    ANY finite sequence of transactions across ALL 51 `shillbotEscrowModel` entry points and
    arbitrary-depth reentrancy, total accounted ETH liabilities NEVER exceed `w.selfBalance`:
    `∑_a withdrawable[a] + ∑_{id < nextTaskId} activeEscrow(id) + ∑_{id < nextTaskId} activeBond(id) ≤ selfBalance`! -/
theorem shillbotEscrow_global_solvency_from_genesis (oracle : DenoteOracle)
    (hcol : NoSlotCollision oracle) {w : Verity.ContractState}
    (htrace : EscrowTxTrace oracle Verity.defaultState w) :
    totalWithdrawable oracle w + totalActiveEscrow oracle w + totalActiveBond oracle w ≤
      w.selfBalance.val :=
  (shillbotEscrow_global_multi_tx_solvency oracle hcol htrace
    (shillbotEscrow_defaultState_solvent oracle)).1

end ShillbotEscrowSoundness
