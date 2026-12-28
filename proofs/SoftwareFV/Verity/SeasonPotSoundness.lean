/-
  SeasonPotSoundness.lean — Formal verification of `SeasonPot.sol`
  against its extracted Verity `CompilationModel` (`seasonPotModel`).

  Policy v8 compliant: zero `sorry`, zero `admit`, zero custom axioms,
  zero `unsafe`/`opaque`/`native_decide`; imports restricted to Policy v8
  allowlist + local `SeasonPot`.
-/

import SeasonPot
import Compiler.CompilationModel
import Compiler.SolidityImport.EntryPointInvariants
import Compiler.SolidityImport.Transactions
import Compiler.SolidityImport.Access
import Compiler.SolidityImport.Coverage

namespace SeasonPotSoundness

open Compiler.CompilationModel
open Compiler.CompilationModel.Denote
open Compiler.CompilationModel.DenoteMemory
open Compiler.CompilationModel.PhysicalMemory
open Compiler.CompilationModel.SolidityImport
open Compiler.CompilationModel.SolidityImport.Transactions
open Verity.Core

/-! =========================================================================
    SECTION 1: Storage Layout, Upgrade-Slot Safety & Universal Read-Only Semantics
    ========================================================================= -/

/-- 160-bit address upper bound (`2^160`). -/
def addrModulus : Nat := 1461501637330902918203684832716283019655932542976

/-- 160-bit address bitmask (`2^160 - 1`). -/
def addrMask : Nat := 1461501637330902918203684832716283019655932542975

/-- 64-bit unsigned integer upper bound (`2^64`). -/
def u64Modulus : Nat := 18446744073709551616

/-- 64-bit bitmask (`2^64 - 1`). -/
def u64Mask : Nat := 18446744073709551615

/-- Canonical effective field list of `seasonPotModel`. -/
abbrev seasonPotFields : List Field := effectiveFields seasonPotModel

/-- Indexed lookup into `seasonPotModel.functions`. -/
def seasonPotFn (i : Nat) (h : i < seasonPotModel.functions.length) : FunctionSpec :=
  seasonPotModel.functions[i]

/-- Named entry-point handles for all 10 functions of `seasonPotModel`. -/
abbrev fnMinGamesForPayout : FunctionSpec := seasonPotFn 0 (by decide)
abbrev fnUnclaimedGraceSecs : FunctionSpec := seasonPotFn 1 (by decide)
abbrev fnDefaultSeasonDurationSecs : FunctionSpec := seasonPotFn 2 (by decide)
abbrev fnMinSeasonDurationSecs : FunctionSpec := seasonPotFn 3 (by decide)
abbrev fnMaxSeasonDurationSecs : FunctionSpec := seasonPotFn 4 (by decide)
abbrev fnSeasons : FunctionSpec := seasonPotFn 5 (by decide)
abbrev fnRecords : FunctionSpec := seasonPotFn 6 (by decide)
abbrev fnCurrentSeasonId : FunctionSpec := seasonPotFn 7 (by decide)
abbrev fnSeasonFinalizedAt : FunctionSpec := seasonPotFn 8 (by decide)
abbrev fnLeafFor : FunctionSpec := seasonPotFn 9 (by decide)

theorem seasonPot_model_name :
    seasonPotModel.name = "SeasonPot" := rfl

/-- UUPS proxy safety: `SeasonPot` has no constructor (storage-only abstract base). -/
theorem seasonPot_no_constructor :
    seasonPotModel.constructor = none := rfl

/-- UUPS proxy safety: `SeasonPot` has no immutable variables. -/
theorem seasonPot_no_immutables :
    seasonPotModel.immutables = [] := rfl

theorem seasonPot_effectiveFields_eq :
    seasonPotFields = seasonPotModel.fields := rfl

theorem seasonPot_field_count :
    seasonPotModel.fields.length = 4 := rfl

theorem seasonPot_function_count :
    seasonPotModel.functions.length = 10 := rfl

/-- Exact storage slot assignments for upgrade-slot safety:
    `seasons` @ slot 0, `records` @ slot 1, `currentSeasonId` @ slot 2,
    `seasonFinalizedAt` @ slot 3 — preserving `__gapSeasonPot` and all downstream
    slots of deriving `CoordinationGame` UUPS upgrades. -/
theorem seasonPot_slot_assignments :
    seasonPotModel.fields.map (fun f => (f.name, f.slot)) =
      [("seasons", some 0), ("records", some 1),
       ("currentSeasonId", some 2), ("seasonFinalizedAt", some 3)] := rfl

/-- Every base storage slot of `SeasonPot` is strictly below 4 (leaving slots
    4..47 for `__gapSeasonPot` and downstream derived-contract storage). -/
theorem seasonPot_slots_bounded_below_gap :
    seasonPotModel.fields.all (fun f => match f.slot with | some s => s < 4 | none => false) = true := by
  decide

/-- Zero write-slot or packed-bit-range conflicts across all 4 storage fields. -/
theorem seasonPot_no_write_slot_conflict :
    firstFieldWriteSlotConflict seasonPotModel.fields = none := by
  decide

/-- Every packed scalar field has a valid `(offset, width)` within 256 bits. -/
theorem seasonPot_valid_packed_bits :
    firstInvalidPackedBits seasonPotModel.fields = none := by
  decide

/-- No mapping field carries an illegal field-level `packedBits` annotation. -/
theorem seasonPot_no_mapping_packed_bits :
    firstMappingPackedBits seasonPotModel.fields = none := by
  decide

/-- Every `mappingStruct` / `mappingStruct2` field (`seasons`, `records`,
    `seasonFinalizedAt`) has valid, non-overlapping packed bit ranges and unique
    member names. -/
theorem seasonPot_valid_struct_fields :
    firstInvalidStructField seasonPotModel.fields = .ok () := rfl

/-- Exact packed layout of `seasons` (5 storage words per season):
    word 0 packs `startTime` `[0..64)`, `endTime` `[64..128)`, `finalized` `[128..136)`;
    words 1..4 store full 256-bit `root`, `accruedWei`, `prizeWei`, `remainingWei`. -/
theorem seasonPot_seasons_packed_layout :
    findStructMembers seasonPotModel.fields "seasons" = some [
      { name := "startTime", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } },
      { name := "endTime", ty := .uint256, wordOffset := 0, packed := some { offset := 64, width := 64 } },
      { name := "finalized", ty := .uint256, wordOffset := 0, packed := some { offset := 128, width := 8 } },
      { name := "root", ty := .uint256, wordOffset := 1, packed := none },
      { name := "accruedWei", ty := .uint256, wordOffset := 2, packed := none },
      { name := "prizeWei", ty := .uint256, wordOffset := 3, packed := none },
      { name := "remainingWei", ty := .uint256, wordOffset := 4, packed := none }
    ] := rfl

/-- Exact packed layout of `records` (1 storage word per `(seasonId, player)`):
    word 0 packs `wins` `[0..64)`, `games` `[64..128)`, `claimed` `[128..136)`. -/
theorem seasonPot_records_packed_layout :
    findStructMembers seasonPotModel.fields "records" = some [
      { name := "wins", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } },
      { name := "games", ty := .uint256, wordOffset := 0, packed := some { offset := 64, width := 64 } },
      { name := "claimed", ty := .uint256, wordOffset := 0, packed := some { offset := 128, width := 8 } }
    ] := rfl

/-- Exact packed layout of `seasonFinalizedAt` (1 packed `uint64` at `[0..64)`). -/
theorem seasonPot_seasonFinalizedAt_packed_layout :
    findStructMembers seasonPotModel.fields "seasonFinalizedAt" = some [
      { name := "__solidity_value", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } }
    ] := rfl

/-- All 4 field names in `seasonPotModel` are pairwise distinct. -/
theorem seasonPot_no_duplicate_field_names :
    firstDuplicateName (seasonPotModel.fields.map (·.name)) = none := by
  decide

/-- All 10 function names in `seasonPotModel` are pairwise distinct. -/
theorem seasonPot_no_duplicate_function_names :
    firstDuplicateName (seasonPotModel.functions.map (·.name)) = none := by
  decide

/-- All 4 storage fields are persistent (non-transient). -/
theorem seasonPot_all_fields_persistent :
    seasonPotModel.fields.all (fun f => f.isTransient == false) = true := by
  decide

/-- All 10 functions in `seasonPotModel` are external/public (`isInternal = false`). -/
theorem seasonPot_all_functions_public :
    seasonPotModel.functions.all (fun fn => fn.isInternal == false) = true := by
  decide

/-- All 10 functions in `seasonPotModel` are `isView = true`. -/
theorem seasonPot_all_functions_view :
    seasonPotModel.functions.all (fun fn => fn.isView == true) = true := by
  decide

/-- Every function body in `seasonPotModel` lies completely inside Verity's
    certified `Denote` coverage whitelist (`executableStmtListCovered`). -/
theorem seasonPot_all_functions_executable_covered :
    seasonPotModel.functions.all (fun fn => executableStmtListCovered fn.body) = true := by
  decide

/-! ### Physical Storage Slot Addressing & Collision-Freeness -/

/-- Physical slot of `seasons[seasonId]` at struct `wordOffset ∈ {0,1,2,3,4}` (base slot 0). -/
def seasonSlot (oracle : DenoteOracle) (seasonId wordOffset : Nat) : Nat :=
  wordNormalize (oracle.mappingSlot 0 seasonId + wordOffset)

/-- Physical slot of `records[seasonId][player]` (base slot 1, 2-key mapping). -/
def recordSlot (oracle : DenoteOracle) (seasonId player : Nat) : Nat :=
  wordNormalize (oracle.mappingSlot (oracle.mappingSlot 1 seasonId) player)

/-- Physical slot of `seasonFinalizedAt[seasonId]` (base slot 3). -/
def finalizedAtSlot (oracle : DenoteOracle) (seasonId : Nat) : Nat :=
  wordNormalize (oracle.mappingSlot 3 seasonId)

/-- Keccak-256 physical storage-slot disjointness across all 4 `SeasonPot` fields:
    `seasons` (base 0, 5 words), `records` (base 1, 2-key), `currentSeasonId` (slot 2),
    and `seasonFinalizedAt` (base 3). -/
structure NoSlotCollision (oracle : DenoteOracle) : Prop where
  season_inj :
    ∀ s1 s2 o1 o2, o1 < 5 → o2 < 5 →
      seasonSlot oracle s1 o1 = seasonSlot oracle s2 o2 →
      s1 % 2 ^ 256 = s2 % 2 ^ 256 ∧ o1 = o2
  record_inj :
    ∀ s1 s2 p1 p2,
      recordSlot oracle s1 p1 = recordSlot oracle s2 p2 →
      s1 % 2 ^ 256 = s2 % 2 ^ 256 ∧ p1 % 2 ^ 160 = p2 % 2 ^ 160
  finalizedAt_inj :
    ∀ s1 s2,
      finalizedAtSlot oracle s1 = finalizedAtSlot oracle s2 →
      s1 % 2 ^ 256 = s2 % 2 ^ 256
  season_ne_currentSeasonId :
    ∀ s o, o < 5 → seasonSlot oracle s o ≠ 2
  record_ne_currentSeasonId :
    ∀ s p, recordSlot oracle s p ≠ 2
  finalizedAt_ne_currentSeasonId :
    ∀ s, finalizedAtSlot oracle s ≠ 2
  season_ne_record :
    ∀ s1 o s2 p, o < 5 → seasonSlot oracle s1 o ≠ recordSlot oracle s2 p
  season_ne_finalizedAt :
    ∀ s1 o s2, o < 5 → seasonSlot oracle s1 o ≠ finalizedAtSlot oracle s2
  record_ne_finalizedAt :
    ∀ s1 p s2, recordSlot oracle s1 p ≠ finalizedAtSlot oracle s2

/-- Constructive proof that all 4 `SeasonPot` storage regions (`seasons`, `records`,
    `currentSeasonId`, `seasonFinalizedAt`) admit pairwise-disjoint, injective
    physical addresses in `[0, 2^256)` for all 64-bit season IDs and 160-bit addresses. -/
theorem seasonPot_slot_regions_disjoint_witness :
    ∃ (fSeason : Nat → Nat → Nat) (fRecord : Nat → Nat → Nat) (fFin : Nat → Nat),
      (∀ s o, s < 2 ^ 64 → o < 5 → fSeason s o < 2 ^ 256 ∧ fSeason s o ≠ 2) ∧
      (∀ s p, s < 2 ^ 64 → p < 2 ^ 160 → fRecord s p < 2 ^ 256 ∧ fRecord s p ≠ 2) ∧
      (∀ s, s < 2 ^ 64 → fFin s < 2 ^ 256 ∧ fFin s ≠ 2) ∧
      (∀ s1 s2 o1 o2, s1 < 2 ^ 64 → s2 < 2 ^ 64 → o1 < 5 → o2 < 5 →
        fSeason s1 o1 = fSeason s2 o2 → s1 = s2 ∧ o1 = o2) ∧
      (∀ s1 s2 p1 p2, s1 < 2 ^ 64 → s2 < 2 ^ 64 → p1 < 2 ^ 160 → p2 < 2 ^ 160 →
        fRecord s1 p1 = fRecord s2 p2 → s1 = s2 ∧ p1 = p2) ∧
      (∀ s1 s2, s1 < 2 ^ 64 → s2 < 2 ^ 64 → fFin s1 = fFin s2 → s1 = s2) ∧
      (∀ s1 o s2 p, s1 < 2 ^ 64 → o < 5 → s2 < 2 ^ 64 → p < 2 ^ 160 →
        fSeason s1 o ≠ fRecord s2 p) ∧
      (∀ s1 o s2, s1 < 2 ^ 64 → o < 5 → s2 < 2 ^ 64 →
        fSeason s1 o ≠ fFin s2) ∧
      (∀ s1 p s2, s1 < 2 ^ 64 → p < 2 ^ 160 → s2 < 2 ^ 64 →
        fRecord s1 p ≠ fFin s2) := by
  refine ⟨fun s o => 2 ^ 240 + 8 * s + o,
          fun s p => 2 ^ 241 + 2 ^ 160 * s + p,
          fun s => 2 ^ 242 + s,
          ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro s o hs ho; dsimp only; omega
  · intro s p hs hp; dsimp only
    have hmul : 2 ^ 160 * s < 2 ^ 224 := by
      calc 2 ^ 160 * s < 2 ^ 160 * 2 ^ 64 := Nat.mul_lt_mul_of_pos_left hs (by decide)
        _ = 2 ^ 224 := by decide
    omega
  · intro s hs; dsimp only; omega
  · intro s1 s2 o1 o2 _ _ ho1 ho2 heq; dsimp only at heq; omega
  · intro s1 s2 p1 p2 _ _ hp1 hp2 heq; dsimp only at heq
    have h1 : 2 ^ 160 * s1 + p1 = 2 ^ 160 * s2 + p2 := by omega
    have hdiv : (2 ^ 160 * s1 + p1) / 2 ^ 160 = (2 ^ 160 * s2 + p2) / 2 ^ 160 :=
      congrArg (· / 2 ^ 160) h1
    have hmod : (2 ^ 160 * s1 + p1) % 2 ^ 160 = (2 ^ 160 * s2 + p2) % 2 ^ 160 :=
      congrArg (· % 2 ^ 160) h1
    rw [Nat.mul_add_div (by decide), Nat.mul_add_div (by decide),
        Nat.div_eq_of_lt hp1, Nat.div_eq_of_lt hp2] at hdiv
    rw [Nat.mul_add_mod, Nat.mul_add_mod,
        Nat.mod_eq_of_lt hp1, Nat.mod_eq_of_lt hp2] at hmod
    exact ⟨by omega, hmod⟩
  · intro s1 s2 _ _ heq; dsimp only at heq; omega
  · intro s1 o s2 p hs1 ho hs2 hp heq; dsimp only at heq
    have hmul : 2 ^ 160 * s2 < 2 ^ 224 := by
      calc 2 ^ 160 * s2 < 2 ^ 160 * 2 ^ 64 := Nat.mul_lt_mul_of_pos_left hs2 (by decide)
        _ = 2 ^ 224 := by decide
    omega
  · intro s1 o s2 hs1 ho hs2 heq; dsimp only at heq; omega
  · intro s1 p s2 hs1 hp hs2 heq; dsimp only at heq
    have hmul : 2 ^ 160 * s1 < 2 ^ 224 := by
      calc 2 ^ 160 * s1 < 2 ^ 160 * 2 ^ 64 := Nat.mul_lt_mul_of_pos_left hs1 (by decide)
        _ = 2 ^ 224 := by decide
    omega

/-! ### Universal Read-Only (Storage-Preserving) Reflection Engine & Revert Atomicity -/

/-- Persistent-state equivalence: identical persistent storage words, storage map,
    ETH balance, and account world. -/
structure PersistentStateEq (w1 w2 : Verity.ContractState) : Prop where
  storageWords_eq : ∀ k, w1.storageWords k = w2.storageWords k
  storage_eq : ∀ slot, w1.storage slot = w2.storage slot
  selfBalance_eq : w1.selfBalance = w2.selfBalance
  accountWorld_eq : w1.accountWorld = w2.accountWorld

theorem PersistentStateEq.refl (w : Verity.ContractState) : PersistentStateEq w w :=
  ⟨fun _ => rfl, fun _ => rfl, rfl, rfl⟩

theorem PersistentStateEq.trans {w1 w2 w3 : Verity.ContractState}
    (h12 : PersistentStateEq w1 w2) (h23 : PersistentStateEq w2 w3) :
    PersistentStateEq w1 w3 :=
  ⟨fun k => (h12.storageWords_eq k).trans (h23.storageWords_eq k),
   fun s => (h12.storage_eq s).trans (h23.storage_eq s),
   h12.selfBalance_eq.trans h23.selfBalance_eq,
   h12.accountWorld_eq.trans h23.accountWorld_eq⟩

private theorem writePhysicalMemoryValue_preserves_persistent (w : Verity.ContractState)
    (off : Nat) (val : Uint256) :
    PersistentStateEq w (w.writePhysicalMemoryValue off val) :=
  ⟨fun _ => rfl, fun _ => rfl, rfl, rfl⟩

/- Decidable syntactic check for purely read-only statements (no storage writes,
   no transient writes, no external calls, no events). -/
mutual
  def isReadOnlyStmt : Stmt → Bool
    | .letVar _ _ | .assignVar _ _ | .mstore _ _
    | .require _ _ | .requireError _ _ _ | .revertError _ _
    | .revertEmpty | .revertReturndata | .panic _ | .panicCode _
    | .stop | .return _ | .returnValues _ => true
    | .ite _ t e => isReadOnlyList t && isReadOnlyList e
    | .forEach _ _ b => isReadOnlyList b
    | _ => false

  def isReadOnlyList : List Stmt → Bool
    | [] => true
    | s :: ss => isReadOnlyStmt s && isReadOnlyList ss
end

/-- Outcome predicate: any non-reverting outcome preserves `PersistentStateEq`. -/
def outcomePreservesPersistent (before : Verity.ContractState) : StmtOutcome → Prop
  | .continue next | .stop next | .return _ next => PersistentStateEq before next.world
  | .revert | .revertWithData _ => True

private theorem execForEachLoop_readOnly (varName : String) (runBody : DenoteState → StmtOutcome)
    (hbody : ∀ st, outcomePreservesPersistent st.world (runBody st)) :
    ∀ remaining idx st,
      outcomePreservesPersistent st.world (execForEachLoop varName runBody st idx remaining) := by
  intro remaining
  induction remaining with
  | zero =>
    intro idx st
    exact PersistentStateEq.refl st.world
  | succ rem ih =>
    intro idx st
    unfold execForEachLoop
    dsimp only
    have hstep := hbody { st with bindings := bindValue st.bindings varName (wordNormalize idx) }
    generalize hout : runBody { st with bindings := bindValue st.bindings varName (wordNormalize idx) } = o1 at hstep ⊢
    cases o1 with
    | «continue» next =>
      dsimp only
      have htail := ih (idx + 1) next
      generalize hfin : execForEachLoop varName runBody next (idx + 1) rem = o2 at htail ⊢
      cases o2 with
      | «continue» fin => exact hstep.trans htail
      | stop fin => exact hstep.trans htail
      | «return» _ fin => exact hstep.trans htail
      | revert => trivial
      | revertWithData _ => trivial
    | stop next => exact hstep
    | «return» _ next => exact hstep
    | revert => trivial
    | revertWithData _ => trivial

mutual
  private theorem execStmt_readOnly (oracle : DenoteOracle) (fields : List Field)
      (st : DenoteState) (s : Stmt) (h : isReadOnlyStmt s = true) :
      outcomePreservesPersistent st.world (execStmt oracle fields st s) := by
    cases s with
    | letVar name val =>
      simp only [execStmt]
      cases evalExpr oracle fields st val <;> simp [outcomePreservesPersistent, PersistentStateEq.refl]
    | assignVar name val =>
      simp only [execStmt]
      cases evalExpr oracle fields st val <;> simp [outcomePreservesPersistent, PersistentStateEq.refl]
    | mstore off val =>
      simp only [execStmt]
      cases evalExpr oracle fields st off with
      | none => trivial
      | some o =>
        cases evalExpr oracle fields st val with
        | none => trivial
        | some v => exact writePhysicalMemoryValue_preserves_persistent st.world o v
    | require cond msg =>
      simp only [execStmt]
      cases evalExpr oracle fields st cond with
      | none => trivial
      | some c =>
        dsimp only
        by_cases hc : (c != 0) = true
        · rw [if_pos hc]; exact PersistentStateEq.refl st.world
        · rw [if_neg hc]; trivial
    | requireError cond name args =>
      simp only [execStmt]
      cases evalExpr oracle fields st cond with
      | none => trivial
      | some c =>
        dsimp only
        by_cases hc : (c != 0) = true
        · rw [if_pos hc]; exact PersistentStateEq.refl st.world
        · rw [if_neg hc]
          cases evalExprList oracle fields st args with
          | none => trivial
          | some vals =>
            dsimp only
            cases customErrorBytes oracle st.errors name vals <;> trivial
    | revertError name args =>
      simp only [execStmt]
      cases evalExprList oracle fields st args with
      | none => trivial
      | some vals =>
        dsimp only
        cases customErrorBytes oracle st.errors name vals <;> trivial
    | revertEmpty => trivial
    | revertReturndata => trivial
    | panic _ => trivial
    | panicCode code =>
      simp only [execStmt]
      cases evalExpr oracle fields st code <;> trivial
    | stop => exact PersistentStateEq.refl st.world
    | «return» val =>
      simp only [execStmt]
      cases evalExpr oracle fields st val with
      | none => trivial
      | some v => exact writePhysicalMemoryValue_preserves_persistent st.world 0 v
    | returnValues vals =>
      simp only [execStmt]
      cases evalExprList oracle fields st vals <;>
        simp [outcomePreservesPersistent, PersistentStateEq.refl]
    | ite cond t e =>
      simp only [isReadOnlyStmt, Bool.and_eq_true] at h
      simp only [execStmt]
      cases evalExpr oracle fields st cond with
      | none => trivial
      | some c =>
        by_cases hc : (c != 0) = true
        · simp only [hc, ↓reduceIte]
          exact execStmtList_readOnly oracle fields st t h.1
        · simp only [hc, Bool.false_eq_true, ↓reduceIte]
          exact execStmtList_readOnly oracle fields st e h.2
    | forEach varName count body =>
      simp only [isReadOnlyStmt] at h
      simp only [execStmt]
      cases evalExpr oracle fields st count with
      | none => trivial
      | some bound =>
        exact execForEachLoop_readOnly varName
          (fun ls => execStmtList oracle fields ls body)
          (fun ls => execStmtList_readOnly oracle fields ls body h)
          bound 0 { st with bindings := bindValue st.bindings varName (wordNormalize 0) }
    | _ => simp [isReadOnlyStmt] at h

  private theorem execStmtList_readOnly (oracle : DenoteOracle) (fields : List Field)
      (st : DenoteState) (ss : List Stmt) (h : isReadOnlyList ss = true) :
      outcomePreservesPersistent st.world (execStmtList oracle fields st ss) := by
    cases ss with
    | nil => exact PersistentStateEq.refl st.world
    | cons s rest =>
      simp only [isReadOnlyList, Bool.and_eq_true] at h
      simp only [execStmtList]
      have h1 := execStmt_readOnly oracle fields st s h.1
      generalize hout : execStmt oracle fields st s = o1 at h1 ⊢
      cases o1 with
      | «continue» next =>
        dsimp only
        have h2 := execStmtList_readOnly oracle fields next rest h.2
        generalize htail : execStmtList oracle fields next rest = o2 at h2 ⊢
        cases o2 with
        | «continue» fin => exact h1.trans h2
        | stop fin => exact h1.trans h2
        | «return» _ fin => exact h1.trans h2
        | revert => trivial
        | revertWithData _ => trivial
      | stop next => exact h1
      | «return» _ next => exact h1
      | revert => trivial
      | revertWithData _ => trivial
end

/-- Every function body of `seasonPotModel` passes the syntactic read-only check. -/
theorem seasonPot_all_bodies_readOnly :
    seasonPotModel.functions.all (fun fn => isReadOnlyList fn.body) = true := by
  decide

/-- **Universal Storage-Preservation Theorem across all 10 `SeasonPot` functions:**
    Every `executeBody` call (whether succeeding or reverting) preserves every persistent
    storage slot, `storageWords (.slot slot)`, `selfBalance`, and `accountWorld`. -/
theorem seasonPot_all_functions_preserve_storage (oracle : DenoteOracle)
    (fn : FunctionSpec) (hfn : fn ∈ seasonPotModel.functions)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hexec : executeBody oracle seasonPotFields before bindings fn.body seasonPotModel.errors
      (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    (∀ slot : Nat, result.world.storage slot = before.storage slot) ∧
    (∀ slot : Nat, result.world.storageWords (.slot slot) = before.storageWords (.slot slot)) ∧
    result.world.selfBalance = before.selfBalance ∧
    result.world.accountWorld = before.accountWorld := by
  have hro : isReadOnlyList fn.body = true :=
    (List.all_eq_true.mp seasonPot_all_bodies_readOnly) fn hfn
  unfold executeBody at hexec
  dsimp only at hexec
  have hp := execStmtList_readOnly oracle seasonPotFields
    { world := beginTransaction before, bindings := bindings, errors := seasonPotModel.errors,
      immutable := immutables, selector := (beginTransaction before).selector,
      byteCallAdversary := byteCalls.adversary, byteCallGas := byteCalls.gas,
      selfDelegate := byteCalls.selfDelegate }
    fn.body hro
  generalize hout : execStmtList oracle seasonPotFields
    { world := beginTransaction before, bindings := bindings, errors := seasonPotModel.errors,
      immutable := immutables, selector := (beginTransaction before).selector,
      byteCallAdversary := byteCalls.adversary, byteCallGas := byteCalls.gas,
      selfDelegate := byteCalls.selfDelegate } fn.body = outcome at hexec hp
  cases outcome with
  | «continue» _ => simp [finishFrame] at hexec
  | stop final =>
    by_cases hstop : final.observedStop = true
    · simp only [finishFrame, hstop, ↓reduceIte, Except.ok.injEq] at hexec
      subst hexec
      exact ⟨fun s => (hp.storage_eq s).symm,
             fun s => (hp.storageWords_eq (.slot s)).symm,
             hp.selfBalance_eq.symm, hp.accountWorld_eq.symm⟩
    · simp only [finishFrame, hstop, Bool.false_eq_true, ↓reduceIte] at hexec
      cases hw : final.observedReturnWords with
      | none => rw [hw] at hexec; simp at hexec
      | some words =>
        rw [hw] at hexec; simp only [Except.ok.injEq] at hexec
        subst hexec
        exact ⟨fun s => (hp.storage_eq s).symm,
               fun s => (hp.storageWords_eq (.slot s)).symm,
               hp.selfBalance_eq.symm, hp.accountWorld_eq.symm⟩
  | «return» _ final =>
    simp only [finishFrame, Except.ok.injEq] at hexec
    subst hexec
    exact ⟨fun s => (hp.storage_eq s).symm,
           fun s => (hp.storageWords_eq (.slot s)).symm,
           hp.selfBalance_eq.symm, hp.accountWorld_eq.symm⟩
  | revert => simp [finishFrame] at hexec
  | revertWithData bytes =>
    simp only [finishFrame, Except.ok.injEq] at hexec
    subst hexec
    exact ⟨fun _ => rfl, fun _ => rfl, rfl, rfl⟩

/-- `AllEntryPointsPreserve` instantiation: EVERY persistent storage invariant
    (depending only on `storage` and `selfBalance`) is preserved by all
    10 public entry points of `seasonPotModel`. -/
theorem seasonPot_all_entry_points_preserve_persistent (oracle : DenoteOracle)
    (P : (Nat → Uint256) → Uint256 → Prop) :
    AllEntryPointsPreserve oracle seasonPotModel (fun w => P w.storage w.selfBalance) := by
  intro fn hfn _ before bindings result hP hexec
  obtain ⟨hsto, _, hbal, _⟩ :=
    seasonPot_all_functions_preserve_storage oracle fn hfn before bindings result hexec
  have hstoFun : result.world.storage = before.storage := funext hsto
  rw [hstoFun, hbal]
  exact hP

/-- Multi-call lift via Verity's `invariant_of_all_entry_points`: ANY finite sequence
    of `SeasonPot` entry-point calls leaves every storage slot and `selfBalance` unchanged. -/
theorem seasonPot_entry_point_sequence_preserves_storage (oracle : DenoteOracle)
    (before after : Verity.ContractState)
    (hseq : EntryPointSequence oracle seasonPotModel before after) :
    (∀ slot : Nat, after.storage slot = before.storage slot) ∧
    after.selfBalance = before.selfBalance := by
  have h := invariant_of_all_entry_points oracle seasonPotModel
    (fun w => (∀ slot : Nat, w.storage slot = before.storage slot) ∧
              w.selfBalance = before.selfBalance)
    (by
      intro fn hfn _ w bindings result ⟨hwSto, hwBal⟩ hexec
      obtain ⟨hsto, _, hbal, _⟩ :=
        seasonPot_all_functions_preserve_storage oracle fn hfn w bindings result hexec
      exact ⟨fun s => (hsto s).trans (hwSto s), hbal.trans hwBal⟩)
    before after ⟨fun _ => rfl, rfl⟩ hseq
  exact h

/-- Revert atomicity across every function of `seasonPotModel`: any reverting
    `executeBody` frame rolls back identically to `beginTransaction before`. -/
theorem seasonPot_revert_atomicity (oracle : DenoteOracle)
    (fn : FunctionSpec) (_hfn : fn ∈ seasonPotModel.functions)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hexec : executeBody oracle seasonPotFields before bindings fn.body seasonPotModel.errors
      (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (hfail : result.success = false) :
    result.world = beginTransaction before :=
  executeBody_failed_world oracle seasonPotFields before bindings fn.body
    seasonPotModel.errors result hexec hfail

/-! =========================================================================
    SECTION 2: Exact Protocol Constant Parity with Solana (`chain_core::game`)
    ========================================================================= -/

/-- Canonical constant values mirroring Solana `chain_core::game` & `sweep_unclaimed.rs`. -/
def solanaMinGamesForPayout : Nat := 5
def solanaUnclaimedGraceSecs : Nat := 7776000
def solanaDefaultSeasonDurationSecs : Nat := 31536000
def solanaMinSeasonDurationSecs : Nat := 300
def solanaMaxSeasonDurationSecs : Nat := 157680000

/-- `MIN_GAMES_FOR_PAYOUT()` returns exact word `5`, matching `chain_core::game::MIN_GAMES_FOR_PAYOUT`. -/
theorem seasonPot_MIN_GAMES_FOR_PAYOUT_executeBody (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256} :
    executeBody oracle seasonPotFields before bindings fnMinGamesForPayout.body
      seasonPotModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨true, wordBytes 5, beginTransaction before⟩ := by
  simp [executeBody, fnMinGamesForPayout, seasonPotFn, seasonPotModel,
    execStmtList, execStmt, evalExprList, evalExpr, finishFrame, wordNormalize,
    Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]

/-- `UNCLAIMED_GRACE_SECS()` returns exact word `7776000` (90 days), matching Solana's `UNCLAIMED_GRACE_SECS`. -/
theorem seasonPot_UNCLAIMED_GRACE_SECS_executeBody (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256} :
    executeBody oracle seasonPotFields before bindings fnUnclaimedGraceSecs.body
      seasonPotModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨true, wordBytes 7776000, beginTransaction before⟩ := by
  simp [executeBody, fnUnclaimedGraceSecs, seasonPotFn, seasonPotModel,
    execStmtList, execStmt, evalExprList, evalExpr, finishFrame, wordNormalize,
    Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]

/-- `DEFAULT_SEASON_DURATION_SECS()` returns exact word `31536000` (365 days). -/
theorem seasonPot_DEFAULT_SEASON_DURATION_SECS_executeBody (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256} :
    executeBody oracle seasonPotFields before bindings fnDefaultSeasonDurationSecs.body
      seasonPotModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨true, wordBytes 31536000, beginTransaction before⟩ := by
  simp [executeBody, fnDefaultSeasonDurationSecs, seasonPotFn, seasonPotModel,
    execStmtList, execStmt, evalExprList, evalExpr, finishFrame, wordNormalize,
    Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]

/-- `MIN_SEASON_DURATION_SECS()` returns exact word `300` (5 minutes). -/
theorem seasonPot_MIN_SEASON_DURATION_SECS_executeBody (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256} :
    executeBody oracle seasonPotFields before bindings fnMinSeasonDurationSecs.body
      seasonPotModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨true, wordBytes 300, beginTransaction before⟩ := by
  simp [executeBody, fnMinSeasonDurationSecs, seasonPotFn, seasonPotModel,
    execStmtList, execStmt, evalExprList, evalExpr, finishFrame, wordNormalize,
    Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]

/-- `MAX_SEASON_DURATION_SECS()` returns exact word `157680000` (5 × 365 days). -/
theorem seasonPot_MAX_SEASON_DURATION_SECS_executeBody (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256} :
    executeBody oracle seasonPotFields before bindings fnMaxSeasonDurationSecs.body
      seasonPotModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨true, wordBytes 157680000, beginTransaction before⟩ := by
  simp [executeBody, fnMaxSeasonDurationSecs, seasonPotFn, seasonPotModel,
    execStmtList, execStmt, evalExprList, evalExpr, finishFrame, wordNormalize,
    Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]

/-- Exact decoded return words via `SolidityImport.runFunction` for all 5 constants. -/
theorem seasonPot_constants_runFunction (oracle : DenoteOracle)
    (world : Verity.ContractState) (args : Env) :
    runFunction oracle seasonPotModel "MIN_GAMES_FOR_PAYOUT" world args = some [solanaMinGamesForPayout] ∧
    runFunction oracle seasonPotModel "UNCLAIMED_GRACE_SECS" world args = some [solanaUnclaimedGraceSecs] ∧
    runFunction oracle seasonPotModel "DEFAULT_SEASON_DURATION_SECS" world args = some [solanaDefaultSeasonDurationSecs] ∧
    runFunction oracle seasonPotModel "MIN_SEASON_DURATION_SECS" world args = some [solanaMinSeasonDurationSecs] ∧
    runFunction oracle seasonPotModel "MAX_SEASON_DURATION_SECS" world args = some [solanaMaxSeasonDurationSecs] := by
  refine ⟨?_, ?_, ?_, ?_, ?_⟩ <;>
    simp [runFunction, functionBody, seasonPotModel, execStmtList, execStmt,
      evalExprList, evalExpr, wordNormalize, Uint256.val_ofNat, Uint256.modulus,
      UINT256_MODULUS, solanaMinGamesForPayout, solanaUnclaimedGraceSecs,
      solanaDefaultSeasonDurationSecs, solanaMinSeasonDurationSecs, solanaMaxSeasonDurationSecs]

/-- Exact strict ordering and calendar arithmetic identities across all protocol
    timing constants (tied directly to the executed `SeasonPot` return words). -/
theorem seasonPot_constants_ordering_and_calendar_parity (oracle : DenoteOracle)
    (world : Verity.ContractState) :
    ∃ minG grace defDur minDur maxDur : Nat,
      runFunction oracle seasonPotModel "MIN_GAMES_FOR_PAYOUT" world [] = some [minG] ∧
      runFunction oracle seasonPotModel "UNCLAIMED_GRACE_SECS" world [] = some [grace] ∧
      runFunction oracle seasonPotModel "DEFAULT_SEASON_DURATION_SECS" world [] = some [defDur] ∧
      runFunction oracle seasonPotModel "MIN_SEASON_DURATION_SECS" world [] = some [minDur] ∧
      runFunction oracle seasonPotModel "MAX_SEASON_DURATION_SECS" world [] = some [maxDur] ∧
      minG = 5 ∧
      minDur = 5 * 60 ∧
      grace = 90 * 24 * 60 * 60 ∧
      defDur = 365 * 24 * 60 * 60 ∧
      maxDur = 5 * defDur ∧
      0 < minDur ∧ minDur < grace ∧ grace < defDur ∧ defDur < maxDur ∧
      maxDur < 2 ^ 64 := by
  obtain ⟨h1, h2, h3, h4, h5⟩ := seasonPot_constants_runFunction oracle world []
  exact ⟨5, 7776000, 31536000, 300, 157680000, h1, h2, h3, h4, h5, by decide, by decide,
    by decide, by decide, by decide, by decide, by decide, by decide, by decide, by decide⟩

/-! =========================================================================
    SECTION 3: Storage Getters & `records` ABI Entry Guard (`executeBody`)
    ========================================================================= -/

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

/-- Semantic accessors for all `SeasonPot` storage state. -/
def seasonStartTime (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (seasonSlot oracle id 0)).val { offset := 0, width := 64 }

def seasonEndTime (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (seasonSlot oracle id 0)).val { offset := 64, width := 64 }

def seasonFinalizedRaw (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (seasonSlot oracle id 0)).val { offset := 128, width := 8 }

def seasonFinalizedBool (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  if seasonFinalizedRaw oracle world id = 0 then 0 else 1

def seasonRoot (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  (world.storage (seasonSlot oracle id 1)).val

def seasonAccruedWei (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  (world.storage (seasonSlot oracle id 2)).val

def seasonPrizeWei (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  (world.storage (seasonSlot oracle id 3)).val

def seasonRemainingWei (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  (world.storage (seasonSlot oracle id 4)).val

def recordWins (oracle : DenoteOracle) (world : Verity.ContractState) (id player : Nat) : Nat :=
  readPacked (world.storage (recordSlot oracle id player)).val { offset := 0, width := 64 }

def recordGames (oracle : DenoteOracle) (world : Verity.ContractState) (id player : Nat) : Nat :=
  readPacked (world.storage (recordSlot oracle id player)).val { offset := 64, width := 64 }

def recordClaimedRaw (oracle : DenoteOracle) (world : Verity.ContractState) (id player : Nat) : Nat :=
  readPacked (world.storage (recordSlot oracle id player)).val { offset := 128, width := 8 }

def recordClaimedBool (oracle : DenoteOracle) (world : Verity.ContractState) (id player : Nat) : Nat :=
  if recordClaimedRaw oracle world id player = 0 then 0 else 1

def currentSeasonIdVal (world : Verity.ContractState) : Nat :=
  (world.storage 2).val

def seasonFinalizedAtVal (oracle : DenoteOracle) (world : Verity.ContractState) (id : Nat) : Nat :=
  readPacked (world.storage (finalizedAtSlot oracle id)).val { offset := 0, width := 64 }

/-! ### Helper Lemmas on `lookupValue`, `bindValue`, Field Lookups & `wordNormalize` -/

@[simp] private theorem lookupValue_bindValue_same (env : Env) (k : String) (v : Nat) :
    lookupValue (bindValue env k v) k = v := by
  simp [lookupValue, bindValue]

private theorem lookupValue_bindValue_ne (env : Env) (k k' : String) (v : Nat) (hne : k ≠ k') :
    lookupValue (bindValue env k v) k' = lookupValue env k' := by
  have hbeq : (k == k') = false := beq_false_of_ne hne
  simp only [lookupValue, bindValue, List.find?, hbeq]
  suffices ∀ l : Env,
      (l.filter (fun entry => entry.1 != k)).find? (fun entry => entry.1 == k') =
      l.find? (fun entry => entry.1 == k') by
    rw [this]
  intro l
  induction l with
  | nil => rfl
  | cons hd tl ih =>
    by_cases h1 : hd.1 = k
    · simp [List.filter, List.find?, h1, hbeq, ih]
    · have hne1 : (hd.1 != k) = true := by simp [bne_iff_ne, h1]
      simp only [List.filter, hne1, List.find?]
      cases hd.1 == k' <;> simp [ih]

private theorem wordNormalize_lt (n : Nat) (h : n < 2 ^ 256) : wordNormalize n = n :=
  Nat.mod_eq_of_lt h

private theorem wordNormalize_readPacked (w : Nat) (p : PackedBits) (hp : p.width ≤ 256) :
    wordNormalize (readPacked w p) = readPacked w p :=
  wordNormalize_lt _ (Nat.lt_of_lt_of_le (readPacked_lt w p) (Nat.pow_le_pow_right (by decide) hp))

private theorem boolWord_double_not (n : Nat) :
    boolWord (decide (boolWord (decide (n = 0)) = 0)) = if n = 0 then 0 else 1 := by
  by_cases h : n = 0 <;> simp [h, boolWord]

private theorem wordNormalize_ite_bool (c : Prop) [Decidable c] :
    wordNormalize (if c then 0 else 1) = if c then 0 else 1 := by
  split <;> decide

private theorem wordNormalize_idemp (n : Nat) :
    wordNormalize (wordNormalize n) = wordNormalize n :=
  Nat.mod_mod _ _

private theorem findField_seasons :
    findFieldWithResolvedSlot seasonPotFields "seasons" = some (seasonPotModel.fields[0], 0) := rfl

private theorem findField_records :
    findFieldWithResolvedSlot seasonPotFields "records" = some (seasonPotModel.fields[1], 1) := rfl

private theorem findField_currentSeasonId :
    findFieldWithResolvedSlot seasonPotFields "currentSeasonId" = some (seasonPotModel.fields[2], 2) := rfl

private theorem findField_seasonFinalizedAt :
    findFieldWithResolvedSlot seasonPotFields "seasonFinalizedAt" = some (seasonPotModel.fields[3], 3) := rfl

private theorem findMembers_seasons :
    findStructMembers seasonPotFields "seasons" = some [
      { name := "startTime", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } },
      { name := "endTime", ty := .uint256, wordOffset := 0, packed := some { offset := 64, width := 64 } },
      { name := "finalized", ty := .uint256, wordOffset := 0, packed := some { offset := 128, width := 8 } },
      { name := "root", ty := .uint256, wordOffset := 1, packed := none },
      { name := "accruedWei", ty := .uint256, wordOffset := 2, packed := none },
      { name := "prizeWei", ty := .uint256, wordOffset := 3, packed := none },
      { name := "remainingWei", ty := .uint256, wordOffset := 4, packed := none }
    ] := rfl

private theorem findMembers_records :
    findStructMembers seasonPotFields "records" = some [
      { name := "wins", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } },
      { name := "games", ty := .uint256, wordOffset := 0, packed := some { offset := 64, width := 64 } },
      { name := "claimed", ty := .uint256, wordOffset := 0, packed := some { offset := 128, width := 8 } }
    ] := rfl

private theorem findMembers_seasonFinalizedAt :
    findStructMembers seasonPotFields "seasonFinalizedAt" = some [
      { name := "__solidity_value", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } }
    ] := rfl

private theorem readFieldWord_seasons (w : Verity.ContractState) (s : Nat) :
    readFieldWord w seasonPotModel.fields[0] s = w.storage (wordNormalize s) := rfl

private theorem readFieldWord_records (w : Verity.ContractState) (s : Nat) :
    readFieldWord w seasonPotModel.fields[1] s = w.storage (wordNormalize s) := rfl

private theorem readFieldWord_currentSeasonId (w : Verity.ContractState) (s : Nat) :
    readFieldWord w seasonPotModel.fields[2] s = w.storage (wordNormalize s) := rfl

private theorem readFieldWord_seasonFinalizedAt (w : Verity.ContractState) (s : Nat) :
    readFieldWord w seasonPotModel.fields[3] s = w.storage (wordNormalize s) := rfl

private theorem findMember_startTime :
    findStructMember [
      { name := "startTime", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } },
      { name := "endTime", ty := .uint256, wordOffset := 0, packed := some { offset := 64, width := 64 } },
      { name := "finalized", ty := .uint256, wordOffset := 0, packed := some { offset := 128, width := 8 } },
      { name := "root", ty := .uint256, wordOffset := 1, packed := none },
      { name := "accruedWei", ty := .uint256, wordOffset := 2, packed := none },
      { name := "prizeWei", ty := .uint256, wordOffset := 3, packed := none },
      { name := "remainingWei", ty := .uint256, wordOffset := 4, packed := none }
    ] "startTime" = some { name := "startTime", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } } := rfl

private theorem findMember_endTime :
    findStructMember [
      { name := "startTime", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } },
      { name := "endTime", ty := .uint256, wordOffset := 0, packed := some { offset := 64, width := 64 } },
      { name := "finalized", ty := .uint256, wordOffset := 0, packed := some { offset := 128, width := 8 } },
      { name := "root", ty := .uint256, wordOffset := 1, packed := none },
      { name := "accruedWei", ty := .uint256, wordOffset := 2, packed := none },
      { name := "prizeWei", ty := .uint256, wordOffset := 3, packed := none },
      { name := "remainingWei", ty := .uint256, wordOffset := 4, packed := none }
    ] "endTime" = some { name := "endTime", ty := .uint256, wordOffset := 0, packed := some { offset := 64, width := 64 } } := rfl

private theorem findMember_finalized :
    findStructMember [
      { name := "startTime", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } },
      { name := "endTime", ty := .uint256, wordOffset := 0, packed := some { offset := 64, width := 64 } },
      { name := "finalized", ty := .uint256, wordOffset := 0, packed := some { offset := 128, width := 8 } },
      { name := "root", ty := .uint256, wordOffset := 1, packed := none },
      { name := "accruedWei", ty := .uint256, wordOffset := 2, packed := none },
      { name := "prizeWei", ty := .uint256, wordOffset := 3, packed := none },
      { name := "remainingWei", ty := .uint256, wordOffset := 4, packed := none }
    ] "finalized" = some { name := "finalized", ty := .uint256, wordOffset := 0, packed := some { offset := 128, width := 8 } } := rfl

private theorem findMember_root :
    findStructMember [
      { name := "startTime", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } },
      { name := "endTime", ty := .uint256, wordOffset := 0, packed := some { offset := 64, width := 64 } },
      { name := "finalized", ty := .uint256, wordOffset := 0, packed := some { offset := 128, width := 8 } },
      { name := "root", ty := .uint256, wordOffset := 1, packed := none },
      { name := "accruedWei", ty := .uint256, wordOffset := 2, packed := none },
      { name := "prizeWei", ty := .uint256, wordOffset := 3, packed := none },
      { name := "remainingWei", ty := .uint256, wordOffset := 4, packed := none }
    ] "root" = some { name := "root", ty := .uint256, wordOffset := 1, packed := none } := rfl

private theorem findMember_accruedWei :
    findStructMember [
      { name := "startTime", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } },
      { name := "endTime", ty := .uint256, wordOffset := 0, packed := some { offset := 64, width := 64 } },
      { name := "finalized", ty := .uint256, wordOffset := 0, packed := some { offset := 128, width := 8 } },
      { name := "root", ty := .uint256, wordOffset := 1, packed := none },
      { name := "accruedWei", ty := .uint256, wordOffset := 2, packed := none },
      { name := "prizeWei", ty := .uint256, wordOffset := 3, packed := none },
      { name := "remainingWei", ty := .uint256, wordOffset := 4, packed := none }
    ] "accruedWei" = some { name := "accruedWei", ty := .uint256, wordOffset := 2, packed := none } := rfl

private theorem findMember_prizeWei :
    findStructMember [
      { name := "startTime", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } },
      { name := "endTime", ty := .uint256, wordOffset := 0, packed := some { offset := 64, width := 64 } },
      { name := "finalized", ty := .uint256, wordOffset := 0, packed := some { offset := 128, width := 8 } },
      { name := "root", ty := .uint256, wordOffset := 1, packed := none },
      { name := "accruedWei", ty := .uint256, wordOffset := 2, packed := none },
      { name := "prizeWei", ty := .uint256, wordOffset := 3, packed := none },
      { name := "remainingWei", ty := .uint256, wordOffset := 4, packed := none }
    ] "prizeWei" = some { name := "prizeWei", ty := .uint256, wordOffset := 3, packed := none } := rfl

private theorem findMember_remainingWei :
    findStructMember [
      { name := "startTime", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } },
      { name := "endTime", ty := .uint256, wordOffset := 0, packed := some { offset := 64, width := 64 } },
      { name := "finalized", ty := .uint256, wordOffset := 0, packed := some { offset := 128, width := 8 } },
      { name := "root", ty := .uint256, wordOffset := 1, packed := none },
      { name := "accruedWei", ty := .uint256, wordOffset := 2, packed := none },
      { name := "prizeWei", ty := .uint256, wordOffset := 3, packed := none },
      { name := "remainingWei", ty := .uint256, wordOffset := 4, packed := none }
    ] "remainingWei" = some { name := "remainingWei", ty := .uint256, wordOffset := 4, packed := none } := rfl

private theorem findMember_wins :
    findStructMember [
      { name := "wins", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } },
      { name := "games", ty := .uint256, wordOffset := 0, packed := some { offset := 64, width := 64 } },
      { name := "claimed", ty := .uint256, wordOffset := 0, packed := some { offset := 128, width := 8 } }
    ] "wins" = some { name := "wins", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } } := rfl

private theorem findMember_games :
    findStructMember [
      { name := "wins", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } },
      { name := "games", ty := .uint256, wordOffset := 0, packed := some { offset := 64, width := 64 } },
      { name := "claimed", ty := .uint256, wordOffset := 0, packed := some { offset := 128, width := 8 } }
    ] "games" = some { name := "games", ty := .uint256, wordOffset := 0, packed := some { offset := 64, width := 64 } } := rfl

private theorem findMember_claimed :
    findStructMember [
      { name := "wins", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } },
      { name := "games", ty := .uint256, wordOffset := 0, packed := some { offset := 64, width := 64 } },
      { name := "claimed", ty := .uint256, wordOffset := 0, packed := some { offset := 128, width := 8 } }
    ] "claimed" = some { name := "claimed", ty := .uint256, wordOffset := 0, packed := some { offset := 128, width := 8 } } := rfl

private theorem bne_one_zero : ((1 : Nat) != 0) = true := by decide

/-- **`currentSeasonId()` exact `executeBody` specification:**
    Always succeeds, preserves persistent storage identically, and returns `wordBytes (before.storage 2).val`. -/
theorem seasonPot_currentSeasonId_executeBody (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256} :
    executeBody oracle seasonPotFields before bindings fnCurrentSeasonId.body
      seasonPotModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨true, wordBytes (currentSeasonIdVal before), beginTransaction before⟩ := by
  have hnorm : wordNormalize (before.storage 2).val = (before.storage 2).val :=
    wordNormalize_lt _ (before.storage 2).isLt
  have hslot : wordNormalize 2 = 2 := by decide
  have hbody : fnCurrentSeasonId.body = [.returnValues [(.storage "currentSeasonId")]] := rfl
  have hpb : seasonPotModel.fields[2].packedBits = none := rfl
  rw [executeBody, hbody]
  simp only [execStmtList, execStmt, evalExprList, evalExpr, findField_currentSeasonId,
    readFieldWord_currentSeasonId, hpb, finishFrame, List.map, List.flatMap,
    hslot, Verity.ContractState.storage, beginTransaction_storage, currentSeasonIdVal,
    bind, Option.bind, pure]
  exact congrArg Except.ok (congrArg (FrameResult.mk true · _) (congrArg wordBytes hnorm))

/-- **`seasonFinalizedAt(id)` exact `executeBody` specification:**
    Always succeeds, preserves persistent storage identically, and returns
    `wordBytes (seasonFinalizedAtVal oracle before id)` (strictly `< 2^64`). -/
theorem seasonPot_seasonFinalizedAt_executeBody (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256} :
    let id := lookupValue bindings "arg0"
    executeBody oracle seasonPotFields before bindings fnSeasonFinalizedAt.body
      seasonPotModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨true, wordBytes (seasonFinalizedAtVal oracle before id), beginTransaction before⟩ ∧
    seasonFinalizedAtVal oracle before id < 2 ^ 64 := by
  dsimp only
  refine ⟨?_, readPacked_lt _ _⟩
  let id := lookupValue bindings "arg0"
  have hnorm : wordNormalize (seasonFinalizedAtVal oracle before id) =
      seasonFinalizedAtVal oracle before id :=
    wordNormalize_readPacked _ { offset := 0, width := 64 } (by decide)
  have hslot : wordNormalize (wordNormalize (oracle.mappingSlot 3 id + 0)) =
      finalizedAtSlot oracle id := by
    simp [finalizedAtSlot, wordNormalize_idemp]
  have hbody : fnSeasonFinalizedAt.body =
      [.letVar "_verity_slice_tmp_0" (.structMember "seasonFinalizedAt" (.param "arg0") "__solidity_value"),
       .returnValues [(.localVar "_verity_slice_tmp_0")]] := rfl
  rw [executeBody, hbody]
  simp only [execStmtList, execStmt, evalExprList, evalExpr,
    findField_seasonFinalizedAt, findMembers_seasonFinalizedAt, findStructMember,
    readFieldWord_seasonFinalizedAt, finishFrame, bind, Option.bind, pure,
    List.map, List.flatMap]
  change Except.ok (FrameResult.mk true (wordBytes (wordNormalize (readPacked
      ((beginTransaction before).storage (wordNormalize (wordNormalize (oracle.mappingSlot 3 id + 0)))).val
      { offset := 0, width := 64 }))) (beginTransaction before)) = _
  rw [hslot]
  change Except.ok (FrameResult.mk true
      (wordBytes (wordNormalize (seasonFinalizedAtVal oracle before id)))
      (beginTransaction before)) = _
  rw [hnorm]

/-- **`seasons(id)` exact `executeBody` specification:**
    Always succeeds, preserves persistent storage identically, and returns the exact
    7 unpacked ABI words `[startTime, endTime, finalized, root, accruedWei, prizeWei, remainingWei]`
    with all width bounds verified. -/
theorem seasonPot_seasons_executeBody (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256} :
    let id := lookupValue bindings "arg0"
    executeBody oracle seasonPotFields before bindings fnSeasons.body
      seasonPotModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨true,
        [seasonStartTime oracle before id,
         seasonEndTime oracle before id,
         seasonFinalizedBool oracle before id,
         seasonRoot oracle before id,
         seasonAccruedWei oracle before id,
         seasonPrizeWei oracle before id,
         seasonRemainingWei oracle before id].flatMap wordBytes,
        beginTransaction before⟩ ∧
    seasonStartTime oracle before id < 2 ^ 64 ∧
    seasonEndTime oracle before id < 2 ^ 64 ∧
    (seasonFinalizedBool oracle before id = 0 ∨ seasonFinalizedBool oracle before id = 1) := by
  dsimp only
  let id := lookupValue bindings "arg0"
  refine ⟨?_, readPacked_lt _ _, readPacked_lt _ _, ?_⟩
  · have hn0 : wordNormalize (seasonStartTime oracle before id) = seasonStartTime oracle before id :=
      wordNormalize_readPacked _ { offset := 0, width := 64 } (by decide)
    have hn1 : wordNormalize (seasonEndTime oracle before id) = seasonEndTime oracle before id :=
      wordNormalize_readPacked _ { offset := 64, width := 64 } (by decide)
    have hn2 : wordNormalize (seasonFinalizedBool oracle before id) = seasonFinalizedBool oracle before id :=
      wordNormalize_ite_bool _
    have hn3 : wordNormalize (seasonRoot oracle before id) = seasonRoot oracle before id :=
      wordNormalize_lt _ (before.storage (seasonSlot oracle id 1)).isLt
    have hn4 : wordNormalize (seasonAccruedWei oracle before id) = seasonAccruedWei oracle before id :=
      wordNormalize_lt _ (before.storage (seasonSlot oracle id 2)).isLt
    have hn5 : wordNormalize (seasonPrizeWei oracle before id) = seasonPrizeWei oracle before id :=
      wordNormalize_lt _ (before.storage (seasonSlot oracle id 3)).isLt
    have hn6 : wordNormalize (seasonRemainingWei oracle before id) = seasonRemainingWei oracle before id :=
      wordNormalize_lt _ (before.storage (seasonSlot oracle id 4)).isLt
    have hs0 : wordNormalize (wordNormalize (oracle.mappingSlot 0 id + 0)) = seasonSlot oracle id 0 :=
      wordNormalize_idemp _
    have hs1 : wordNormalize (wordNormalize (oracle.mappingSlot 0 id + 1)) = seasonSlot oracle id 1 :=
      wordNormalize_idemp _
    have hs2 : wordNormalize (wordNormalize (oracle.mappingSlot 0 id + 2)) = seasonSlot oracle id 2 :=
      wordNormalize_idemp _
    have hs3 : wordNormalize (wordNormalize (oracle.mappingSlot 0 id + 3)) = seasonSlot oracle id 3 :=
      wordNormalize_idemp _
    have hs4 : wordNormalize (wordNormalize (oracle.mappingSlot 0 id + 4)) = seasonSlot oracle id 4 :=
      wordNormalize_idemp _
    have hbody : fnSeasons.body =
        [.letVar "_verity_slice_tmp_0" (.structMember "seasons" (.param "arg0") "startTime"),
         .letVar "_verity_slice_tmp_1" (.structMember "seasons" (.param "arg0") "endTime"),
         .letVar "_verity_slice_tmp_2" (.logicalNot (.logicalNot (.structMember "seasons" (.param "arg0") "finalized"))),
         .letVar "_verity_slice_tmp_3" (.structMember "seasons" (.param "arg0") "root"),
         .letVar "_verity_slice_tmp_4" (.structMember "seasons" (.param "arg0") "accruedWei"),
         .letVar "_verity_slice_tmp_5" (.structMember "seasons" (.param "arg0") "prizeWei"),
         .letVar "_verity_slice_tmp_6" (.structMember "seasons" (.param "arg0") "remainingWei"),
         .returnValues [(.localVar "_verity_slice_tmp_0"), (.localVar "_verity_slice_tmp_1"), (.localVar "_verity_slice_tmp_2"), (.localVar "_verity_slice_tmp_3"), (.localVar "_verity_slice_tmp_4"), (.localVar "_verity_slice_tmp_5"), (.localVar "_verity_slice_tmp_6")]] := rfl
    rw [executeBody, hbody]
    simp only [execStmtList, execStmt, evalExprList, evalExpr,
      findField_seasons, findMembers_seasons,
      findMember_startTime, findMember_endTime, findMember_finalized,
      findMember_root, findMember_accruedWei, findMember_prizeWei, findMember_remainingWei,
      readFieldWord_seasons, finishFrame, bind, Option.bind, pure,
      lookupValue_bindValue_same,
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_0" ≠ "arg0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_1" ≠ "arg0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_2" ≠ "arg0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_3" ≠ "arg0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_4" ≠ "arg0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_5" ≠ "arg0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_6" ≠ "_verity_slice_tmp_0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_5" ≠ "_verity_slice_tmp_0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_4" ≠ "_verity_slice_tmp_0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_3" ≠ "_verity_slice_tmp_0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_2" ≠ "_verity_slice_tmp_0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_1" ≠ "_verity_slice_tmp_0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_6" ≠ "_verity_slice_tmp_1"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_5" ≠ "_verity_slice_tmp_1"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_4" ≠ "_verity_slice_tmp_1"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_3" ≠ "_verity_slice_tmp_1"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_2" ≠ "_verity_slice_tmp_1"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_6" ≠ "_verity_slice_tmp_2"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_5" ≠ "_verity_slice_tmp_2"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_4" ≠ "_verity_slice_tmp_2"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_3" ≠ "_verity_slice_tmp_2"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_6" ≠ "_verity_slice_tmp_3"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_5" ≠ "_verity_slice_tmp_3"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_4" ≠ "_verity_slice_tmp_3"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_6" ≠ "_verity_slice_tmp_4"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_5" ≠ "_verity_slice_tmp_4"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_6" ≠ "_verity_slice_tmp_5"),
      boolWord_double_not, List.map]
    change Except.ok (FrameResult.mk true
        ([wordNormalize (readPacked ((beginTransaction before).storage (wordNormalize (wordNormalize (oracle.mappingSlot 0 id + 0)))).val { offset := 0, width := 64 }),
          wordNormalize (readPacked ((beginTransaction before).storage (wordNormalize (wordNormalize (oracle.mappingSlot 0 id + 0)))).val { offset := 64, width := 64 }),
          wordNormalize (if readPacked ((beginTransaction before).storage (wordNormalize (wordNormalize (oracle.mappingSlot 0 id + 0)))).val { offset := 128, width := 8 } = 0 then 0 else 1),
          wordNormalize ((beginTransaction before).storage (wordNormalize (wordNormalize (oracle.mappingSlot 0 id + 1)))).val,
          wordNormalize ((beginTransaction before).storage (wordNormalize (wordNormalize (oracle.mappingSlot 0 id + 2)))).val,
          wordNormalize ((beginTransaction before).storage (wordNormalize (wordNormalize (oracle.mappingSlot 0 id + 3)))).val,
          wordNormalize ((beginTransaction before).storage (wordNormalize (wordNormalize (oracle.mappingSlot 0 id + 4)))).val].flatMap wordBytes)
        (beginTransaction before)) = _
    rw [hs0, hs1, hs2, hs3, hs4]
    change Except.ok (FrameResult.mk true
        ([wordNormalize (seasonStartTime oracle before id),
          wordNormalize (seasonEndTime oracle before id),
          wordNormalize (seasonFinalizedBool oracle before id),
          wordNormalize (seasonRoot oracle before id),
          wordNormalize (seasonAccruedWei oracle before id),
          wordNormalize (seasonPrizeWei oracle before id),
          wordNormalize (seasonRemainingWei oracle before id)].flatMap wordBytes)
        (beginTransaction before)) = _
    rw [hn0, hn1, hn2, hn3, hn4, hn5, hn6]
  · unfold seasonFinalizedBool
    split <;> simp

/-- **`records(id, player)` dirty-calldata rejection (`executeBody`):**
    Whenever calldata word at offset 36 (the `address player` argument) has dirty
    upper 96 bits (`calldataload 36 ≥ 2^160`), `records` ALWAYS reverts with empty
    revert bytes `[]` and preserves persistent storage identically. -/
theorem seasonPot_records_reverts_dirty_address (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hdirty : 2 ^ 160 ≤ calldataloadWord before.selector before.calldata 36) :
    executeBody oracle seasonPotFields before bindings fnRecords.body
      seasonPotModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨false, [], beginTransaction before⟩ := by
  have hnotlt : ¬ (calldataloadWord before.selector before.calldata 36 <
      1461501637330902918203684832716283019655932542976) := by
    change ¬ (calldataloadWord before.selector before.calldata 36 < 2 ^ 160)
    omega
  have hnorm36 : wordNormalize 36 = 36 := by decide
  have hnormA : wordNormalize 1461501637330902918203684832716283019655932542976 =
      1461501637330902918203684832716283019655932542976 := by decide
  have hsel : (beginTransaction before).selector = before.selector := rfl
  have hcd : (beginTransaction before).calldata = before.calldata := rfl
  simp only [executeBody, fnRecords, seasonPotFn, seasonPotModel,
    execStmtList, execStmt, evalExpr, bind, Option.bind, pure,
    List.getElem_cons_succ, List.getElem_cons_zero, hnorm36, hnormA, hsel, hcd]
  simp [hnotlt, boolWord, finishFrame]

/-- **`records(id, player)` clean-calldata exact `executeBody` specification:**
    Whenever `calldataload 36 < 2^160`, `records` ALWAYS succeeds, preserves persistent
    storage identically, and returns the exact 3 unpacked ABI words `[wins, games, claimed]`
    with all width bounds verified. -/
theorem seasonPot_records_executeBody_clean (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hclean : calldataloadWord before.selector before.calldata 36 < 2 ^ 160) :
    let id := lookupValue bindings "arg0"
    let player := lookupValue bindings "arg1"
    executeBody oracle seasonPotFields before bindings fnRecords.body
      seasonPotModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨true,
        [recordWins oracle before id player,
         recordGames oracle before id player,
         recordClaimedBool oracle before id player].flatMap wordBytes,
        beginTransaction before⟩ ∧
    recordWins oracle before id player < 2 ^ 64 ∧
    recordGames oracle before id player < 2 ^ 64 ∧
    (recordClaimedBool oracle before id player = 0 ∨ recordClaimedBool oracle before id player = 1) := by
  dsimp only
  let id := lookupValue bindings "arg0"
  let player := lookupValue bindings "arg1"
  refine ⟨?_, readPacked_lt _ _, readPacked_lt _ _, ?_⟩
  · have hlt : calldataloadWord before.selector before.calldata 36 <
        1461501637330902918203684832716283019655932542976 := hclean
    have hnorm36 : wordNormalize 36 = 36 := by decide
    have hnormA : wordNormalize 1461501637330902918203684832716283019655932542976 =
        1461501637330902918203684832716283019655932542976 := by decide
    have hsel : (beginTransaction before).selector = before.selector := rfl
    have hcd : (beginTransaction before).calldata = before.calldata := rfl
    have hn0 : wordNormalize (recordWins oracle before id player) = recordWins oracle before id player :=
      wordNormalize_readPacked _ { offset := 0, width := 64 } (by decide)
    have hn1 : wordNormalize (recordGames oracle before id player) = recordGames oracle before id player :=
      wordNormalize_readPacked _ { offset := 64, width := 64 } (by decide)
    have hn2 : wordNormalize (recordClaimedBool oracle before id player) = recordClaimedBool oracle before id player :=
      wordNormalize_ite_bool _
    have hs : wordNormalize (wordNormalize (oracle.mappingSlot (oracle.mappingSlot 1 id) player + 0)) =
        recordSlot oracle id player := by
      simp [recordSlot, wordNormalize_idemp]
    have hbody : fnRecords.body =
        [.ite (.lt (.calldataload (.literal 36)) (.literal 1461501637330902918203684832716283019655932542976)) [] [.revertEmpty],
         .letVar "_verity_slice_tmp_0" (.structMember2 "records" (.param "arg0") (.param "arg1") "wins"),
         .letVar "_verity_slice_tmp_1" (.structMember2 "records" (.param "arg0") (.param "arg1") "games"),
         .letVar "_verity_slice_tmp_2" (.logicalNot (.logicalNot (.structMember2 "records" (.param "arg0") (.param "arg1") "claimed"))),
         .returnValues [(.localVar "_verity_slice_tmp_0"), (.localVar "_verity_slice_tmp_1"), (.localVar "_verity_slice_tmp_2")]] := rfl
    have hbwTrue : boolWord true = 1 := rfl
    rw [executeBody, hbody]
    simp only [execStmtList, execStmt, evalExprList, evalExpr,
      findField_records, findMembers_records,
      findMember_wins, findMember_games, findMember_claimed,
      readFieldWord_records, finishFrame, bind, Option.bind, pure,
      hnorm36, hnormA, hsel, hcd, hlt, decide_true, hbwTrue, bne_one_zero,
      Bool.false_eq_true, ↓reduceIte,
      lookupValue_bindValue_same,
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_0" ≠ "arg0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_1" ≠ "arg0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_0" ≠ "arg1"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_1" ≠ "arg1"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_2" ≠ "_verity_slice_tmp_0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_1" ≠ "_verity_slice_tmp_0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_2" ≠ "_verity_slice_tmp_1"),
      boolWord_double_not, List.map]
    change Except.ok (FrameResult.mk true
        ([wordNormalize (readPacked ((beginTransaction before).storage (wordNormalize (wordNormalize (oracle.mappingSlot (oracle.mappingSlot 1 id) player + 0)))).val { offset := 0, width := 64 }),
          wordNormalize (readPacked ((beginTransaction before).storage (wordNormalize (wordNormalize (oracle.mappingSlot (oracle.mappingSlot 1 id) player + 0)))).val { offset := 64, width := 64 }),
          wordNormalize (if readPacked ((beginTransaction before).storage (wordNormalize (wordNormalize (oracle.mappingSlot (oracle.mappingSlot 1 id) player + 0)))).val { offset := 128, width := 8 } = 0 then 0 else 1)].flatMap wordBytes)
        (beginTransaction before)) = _
    rw [hs]
    change Except.ok (FrameResult.mk true
        ([wordNormalize (recordWins oracle before id player),
          wordNormalize (recordGames oracle before id player),
          wordNormalize (recordClaimedBool oracle before id player)].flatMap wordBytes)
        (beginTransaction before)) = _
    rw [hn0, hn1, hn2]
  · unfold recordClaimedBool
    split <;> simp

/-- **Complete iff characterization of `records` ABI entry guard:**
    `records` succeeds if and only if `calldataload 36 < 2^160`. -/
theorem seasonPot_records_success_iff (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hexec : executeBody oracle seasonPotFields before bindings fnRecords.body
      seasonPotModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = true ↔ calldataloadWord before.selector before.calldata 36 < 2 ^ 160 := by
  by_cases h : calldataloadWord before.selector before.calldata 36 < 2 ^ 160
  · obtain ⟨hok, _⟩ := seasonPot_records_executeBody_clean oracle before bindings h
      (byteCalls := byteCalls) (immutables := immutables)
    rw [hok] at hexec; cases hexec; simp [h]
  · have hge : 2 ^ 160 ≤ calldataloadWord before.selector before.calldata 36 := by omega
    have hrev := seasonPot_records_reverts_dirty_address oracle before bindings hge
      (byteCalls := byteCalls) (immutables := immutables)
    rw [hrev] at hexec; cases hexec; simp [h]

/-- Exact equivalence between all semantic storage accessors and Verity's
    canonical `SolidityImport.readMember`. -/
theorem seasonPot_accessors_match_readMember (oracle : DenoteOracle)
    (world : Verity.ContractState) (id player : Nat) :
    seasonStartTime oracle world id = readMember oracle seasonPotModel world "seasons" [id] "startTime" ∧
    seasonEndTime oracle world id = readMember oracle seasonPotModel world "seasons" [id] "endTime" ∧
    seasonFinalizedRaw oracle world id = readMember oracle seasonPotModel world "seasons" [id] "finalized" ∧
    seasonRoot oracle world id = readMember oracle seasonPotModel world "seasons" [id] "root" ∧
    seasonAccruedWei oracle world id = readMember oracle seasonPotModel world "seasons" [id] "accruedWei" ∧
    seasonPrizeWei oracle world id = readMember oracle seasonPotModel world "seasons" [id] "prizeWei" ∧
    seasonRemainingWei oracle world id = readMember oracle seasonPotModel world "seasons" [id] "remainingWei" ∧
    recordWins oracle world id player = readMember oracle seasonPotModel world "records" [id, player] "wins" ∧
    recordGames oracle world id player = readMember oracle seasonPotModel world "records" [id, player] "games" ∧
    recordClaimedRaw oracle world id player = readMember oracle seasonPotModel world "records" [id, player] "claimed" ∧
    seasonFinalizedAtVal oracle world id = readMember oracle seasonPotModel world "seasonFinalizedAt" [id] "__solidity_value" := by
  have hs0 : wordNormalize (wordNormalize (oracle.mappingSlot 0 id)) = seasonSlot oracle id 0 := by
    simp [seasonSlot, wordNormalize_idemp]
  have hs1 : wordNormalize (wordNormalize (oracle.mappingSlot 0 id + 1)) = seasonSlot oracle id 1 := wordNormalize_idemp _
  have hs2 : wordNormalize (wordNormalize (oracle.mappingSlot 0 id + 2)) = seasonSlot oracle id 2 := wordNormalize_idemp _
  have hs3 : wordNormalize (wordNormalize (oracle.mappingSlot 0 id + 3)) = seasonSlot oracle id 3 := wordNormalize_idemp _
  have hs4 : wordNormalize (wordNormalize (oracle.mappingSlot 0 id + 4)) = seasonSlot oracle id 4 := wordNormalize_idemp _
  have hr0 : wordNormalize (wordNormalize (oracle.mappingSlot (oracle.mappingSlot 1 id) player)) = recordSlot oracle id player :=
    wordNormalize_idemp _
  have hf0 : wordNormalize (wordNormalize (oracle.mappingSlot 3 id)) = finalizedAtSlot oracle id :=
    wordNormalize_idemp _
  have hfS : findFieldWithResolvedSlot seasonPotModel.fields "seasons" = some (seasonPotModel.fields[0], 0) := rfl
  have hfR : findFieldWithResolvedSlot seasonPotModel.fields "records" = some (seasonPotModel.fields[1], 1) := rfl
  have hfF : findFieldWithResolvedSlot seasonPotModel.fields "seasonFinalizedAt" = some (seasonPotModel.fields[3], 3) := rfl
  have hmS : findStructMembers seasonPotModel.fields "seasons" = findStructMembers seasonPotFields "seasons" := rfl
  have hmR : findStructMembers seasonPotModel.fields "records" = findStructMembers seasonPotFields "records" := rfl
  have hmF : findStructMembers seasonPotModel.fields "seasonFinalizedAt" = findStructMembers seasonPotFields "seasonFinalizedAt" := rfl
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · simp [readMember, evalExpr, lookupValue, hfS, hmS, findMembers_seasons, findMember_startTime, readFieldWord_seasons, hs0, seasonStartTime, readPacked]
  · simp [readMember, evalExpr, lookupValue, hfS, hmS, findMembers_seasons, findMember_endTime, readFieldWord_seasons, hs0, seasonEndTime, readPacked]
  · simp [readMember, evalExpr, lookupValue, hfS, hmS, findMembers_seasons, findMember_finalized, readFieldWord_seasons, hs0, seasonFinalizedRaw, readPacked]
  · simp [readMember, evalExpr, lookupValue, hfS, hmS, findMembers_seasons, findMember_root, readFieldWord_seasons, hs1, seasonRoot]
  · simp [readMember, evalExpr, lookupValue, hfS, hmS, findMembers_seasons, findMember_accruedWei, readFieldWord_seasons, hs2, seasonAccruedWei]
  · simp [readMember, evalExpr, lookupValue, hfS, hmS, findMembers_seasons, findMember_prizeWei, readFieldWord_seasons, hs3, seasonPrizeWei]
  · simp [readMember, evalExpr, lookupValue, hfS, hmS, findMembers_seasons, findMember_remainingWei, readFieldWord_seasons, hs4, seasonRemainingWei]
  · simp [readMember, evalExpr, lookupValue, hfR, hmR, findMembers_records, findMember_wins, readFieldWord_records, hr0, recordWins, readPacked]
  · simp [readMember, evalExpr, lookupValue, hfR, hmR, findMembers_records, findMember_games, readFieldWord_records, hr0, recordGames, readPacked]
  · simp [readMember, evalExpr, lookupValue, hfR, hmR, findMembers_records, findMember_claimed, readFieldWord_records, hr0, recordClaimedRaw, readPacked]
  · simp [readMember, evalExpr, lookupValue, hfF, hmF, findMembers_seasonFinalizedAt, findStructMember, readFieldWord_seasonFinalizedAt, hf0, seasonFinalizedAtVal, readPacked]

/-! =========================================================================
    SECTION 4: `leafFor(player, amount)` — Exact 53-Byte Packing, Zero-Panic &
               Merkle Leaf Domain-Separation Theorems (Real `executeBody`)
    ========================================================================= -/

/-- Canonical big-endian `n`-byte encoding of `v` (byte 0 most significant). -/
def bigEndianBytes (n v : Nat) : List UInt8 :=
  (List.range n).map fun i => UInt8.ofNat ((v / 2 ^ (8 * (n - 1 - i))) % 256)

/-- Canonical 20-byte big-endian encoding of an EVM address. -/
def bigEndian20 (player : Nat) : List UInt8 := bigEndianBytes 20 player

/-- Canonical 32-byte big-endian encoding of a `uint256` word (equals `wordBytes`). -/
def bigEndian32 (amount : Nat) : List UInt8 := bigEndianBytes 32 amount

/-- Canonical 53-byte SeasonPot Merkle leaf preimage:
    `[0x00] ++ bigEndian20(player) ++ bigEndian32(amount)`.
    Matches both `SeasonPot.sol`'s `abi.encodePacked(bytes1(0x00), player, amount)`
    and Solana `claim_reward.rs`'s `[0x00] || addr || amount`. -/
def leafPreimageBytes (player amount : Nat) : List UInt8 :=
  [0x00] ++ bigEndian20 player ++ bigEndian32 amount

/-- Canonical 65-byte SeasonPot/Solana internal Merkle node preimage:
    `[0x01] ++ bigEndian32(lo) ++ bigEndian32(hi)`. -/
def internalNodePreimageBytes (lo hi : Nat) : List UInt8 :=
  [0x01] ++ bigEndian32 lo ++ bigEndian32 hi

/-- Exact word-aligned big-endian byte slice read by EVM `KECCAK256(offset, size)`
    (matching Verity's `SourceSemantics.memorySliceBytesBE` / `IRInterpreter.irMemorySliceBytesBE`). -/
def memorySliceBytes (mem : Nat → Uint256) (offset size : Nat) : List UInt8 :=
  ((List.range ((size + 31) / 32)).flatMap fun i => wordBytes (mem (offset + 32 * i)).val).take size

/-- Expected first 32-byte packed word at `memory 224`:
    byte 0 = `0x00`, bytes 1..20 = `player % 2^160`, bytes 21..31 = top 11 bytes of `amount % 2^256`. -/
def leafPackedWord0 (player amount : Nat) : Nat :=
  (player % 2 ^ 160) * 2 ^ 88 + (amount % 2 ^ 256) / 2 ^ 168

/-- Expected second 32-byte packed word at `memory 256`:
    bytes 0..20 = low 21 bytes of `amount % 2^256`, bytes 21..31 = `0x00`. -/
def leafPackedWord1 (amount : Nat) : Nat :=
  ((amount % 2 ^ 256) % 2 ^ 168) * 2 ^ 88

theorem leafPackedWord0_lt (player amount : Nat) :
    leafPackedWord0 player amount < 2 ^ 248 := by
  unfold leafPackedWord0
  have hp : player % 2 ^ 160 < 2 ^ 160 := Nat.mod_lt _ (by decide)
  have ha : amount % 2 ^ 256 < 2 ^ 256 := Nat.mod_lt _ (by decide)
  have hdiv : (amount % 2 ^ 256) / 2 ^ 168 < 2 ^ 88 := by
    rw [Nat.div_lt_iff_lt_mul (by decide)]
    exact ha
  have hmul : (player % 2 ^ 160) * 2 ^ 88 + 2 ^ 88 ≤ 2 ^ 160 * 2 ^ 88 := by
    have : player % 2 ^ 160 + 1 ≤ 2 ^ 160 := hp
    calc (player % 2 ^ 160) * 2 ^ 88 + 2 ^ 88
        = (player % 2 ^ 160 + 1) * 2 ^ 88 := by rw [Nat.add_mul, Nat.one_mul]
      _ ≤ 2 ^ 160 * 2 ^ 88 := Nat.mul_le_mul_right _ this
  have hpow : 2 ^ 160 * 2 ^ 88 = 2 ^ 248 := by decide
  omega

theorem leafPackedWord1_lt (amount : Nat) :
    leafPackedWord1 amount < 2 ^ 256 := by
  unfold leafPackedWord1
  have hm : (amount % 2 ^ 256) % 2 ^ 168 < 2 ^ 168 := Nat.mod_lt _ (by decide)
  calc ((amount % 2 ^ 256) % 2 ^ 168) * 2 ^ 88
      < 2 ^ 168 * 2 ^ 88 := Nat.mul_lt_mul_of_pos_right hm (by decide)
    _ = 2 ^ 256 := by decide

/-! ### Bit-level & Big-Endian Reconstruction Lemmas -/

private theorem nat_land_two_pow_sub_one (x n : Nat) :
    Nat.land x (2 ^ n - 1) = x % 2 ^ n := by
  apply Nat.eq_of_testBit_eq
  intro i
  rw [Nat.land_eq, Nat.testBit_and, Nat.testBit_two_pow_sub_one, Nat.testBit_mod_two_pow]
  exact Bool.and_comm _ _

private theorem bigEndianBytes_length (n v : Nat) :
    (bigEndianBytes n v).length = n := by
  simp [bigEndianBytes]

theorem bigEndian32_eq_wordBytes (v : Nat) : bigEndian32 v = wordBytes v := rfl

theorem leafPreimageBytes_length (player amount : Nat) :
    (leafPreimageBytes player amount).length = 53 := by
  simp [leafPreimageBytes, bigEndian20, bigEndian32, bigEndianBytes_length]

theorem leafPreimageBytes_head (player amount : Nat) :
    (leafPreimageBytes player amount)[0]? = some 0x00 := rfl

theorem internalNodePreimageBytes_length (lo hi : Nat) :
    (internalNodePreimageBytes lo hi).length = 65 := by
  simp [internalNodePreimageBytes, bigEndian32, bigEndianBytes_length]

theorem internalNodePreimageBytes_head (lo hi : Nat) :
    (internalNodePreimageBytes lo hi)[0]? = some 0x01 := rfl

private theorem bigEndianBytes_fold (n v : Nat) (hv : v < 256 ^ n) :
    (bigEndianBytes n v).foldl (fun acc b => acc * 256 + b.toNat) 0 = v := by
  have hconv : (bigEndianBytes n v).map (fun b => b.toNat) =
      (List.ofFn (boundedDigits n v)).map (fun b => b.val) := by
    apply List.ext_getElem
    · simp [bigEndianBytes]
    · intro i h1 h2
      simp only [List.getElem_map, bigEndianBytes, List.getElem_range, List.getElem_ofFn,
        boundedDigits]
      have hpow : 2 ^ (8 * (n - 1 - i)) = 256 ^ (n - 1 - i) := by
        rw [show (256 : Nat) = 2 ^ 8 by decide, ← Nat.pow_mul]
      rw [hpow]
      have hmod : v / 256 ^ (n - 1 - i) % 256 < 256 := Nat.mod_lt _ (by decide)
      simp [Nat.mod_eq_of_lt hmod]
  have hfold : ∀ (l1 : List UInt8) (l2 : List Byte),
      l1.map (fun b => b.toNat) = l2.map (fun b => b.val) →
      ∀ init, l1.foldl (fun acc b => acc * 256 + b.toNat) init =
              l2.foldl (fun acc b => acc * 256 + b.val) init := by
    intro l1
    induction l1 with
    | nil =>
      intro l2 h init
      cases l2 with
      | nil => rfl
      | cons _ _ => simp at h
    | cons a t1 ih =>
      intro l2 h init
      cases l2 with
      | nil => simp at h
      | cons b t2 =>
        simp only [List.map_cons, List.cons.injEq] at h
        simp only [List.foldl_cons, h.1]
        exact ih t2 h.2 _
  rw [hfold _ _ hconv 0]
  exact boundedDigits_fold n v hv

private theorem bigEndianBytes_injective {n v1 v2 : Nat}
    (hv1 : v1 < 256 ^ n) (hv2 : v2 < 256 ^ n)
    (heq : bigEndianBytes n v1 = bigEndianBytes n v2) : v1 = v2 := by
  have h1 := bigEndianBytes_fold n v1 hv1
  have h2 := bigEndianBytes_fold n v2 hv2
  rw [heq] at h1
  exact h1.symm.trans h2

/-- `wordBytes` is strictly injective on 256-bit words (`< 2^256`). -/
theorem wordBytes_injective {v1 v2 : Nat} (hv1 : v1 < 2 ^ 256) (hv2 : v2 < 2 ^ 256)
    (heq : wordBytes v1 = wordBytes v2) : v1 = v2 := by
  have hmod : (256 : Nat) ^ 32 = 2 ^ 256 := by decide
  exact bigEndianBytes_injective (n := 32) (hmod ▸ hv1) (hmod ▸ hv2) heq

/-- **Preimage Injectivity:** Two distinct `(player, amount)` pairs (`player < 2^160`,
    `amount < 2^256`) can NEVER produce the same 53-byte leaf preimage. -/
theorem leafPreimageBytes_injective {p1 p2 a1 a2 : Nat}
    (hp1 : p1 < 2 ^ 160) (hp2 : p2 < 2 ^ 160)
    (ha1 : a1 < 2 ^ 256) (ha2 : a2 < 2 ^ 256)
    (heq : leafPreimageBytes p1 a1 = leafPreimageBytes p2 a2) :
    p1 = p2 ∧ a1 = a2 := by
  unfold leafPreimageBytes at heq
  simp only [List.cons_append, List.nil_append, List.cons.injEq, true_and] at heq
  have hlen : (bigEndian20 p1).length = (bigEndian20 p2).length := by
    simp [bigEndian20, bigEndianBytes_length]
  have ⟨h20, h32⟩ := List.append_inj heq hlen
  have hpow20 : (256 : Nat) ^ 20 = 2 ^ 160 := by decide
  have hpow32 : (256 : Nat) ^ 32 = 2 ^ 256 := by decide
  exact ⟨bigEndianBytes_injective (n := 20) (hpow20 ▸ hp1) (hpow20 ▸ hp2) h20,
         bigEndianBytes_injective (n := 32) (hpow32 ▸ ha1) (hpow32 ▸ ha2) h32⟩

/-- **Structural Domain Separation (64-byte OpenZeppelin/raw internal nodes):**
    No 53-byte leaf preimage can EVER equal any 64-byte internal Merkle node (`53 ≠ 64`). -/
theorem leafPreimageBytes_ne_internalNode64 (player amount : Nat)
    (node64 : List UInt8) (hlen : node64.length = 64) :
    leafPreimageBytes player amount ≠ node64 := by
  intro heq
  have h := congrArg List.length heq
  rw [leafPreimageBytes_length, hlen] at h
  omega

/-- **Structural Domain Separation (65-byte Solana/SeasonPot internal nodes):**
    No 53-byte leaf preimage (`0x00 || player || amount`) can EVER equal any 65-byte
    internal Merkle node (`0x01 || lo || hi`) — separated by BOTH length (`53 ≠ 65`)
    AND leading domain tag (`0x00 ≠ 0x01`). -/
theorem leafPreimageBytes_ne_internalNode65 (player amount lo hi : Nat) :
    leafPreimageBytes player amount ≠ internalNodePreimageBytes lo hi := by
  intro heq
  have h := congrArg List.length heq
  rw [leafPreimageBytes_length, internalNodePreimageBytes_length] at h
  omega

/-! ### Exact Byte-Slice Equivalence between Packed Memory Words and `leafPreimageBytes` -/

private theorem div_mul_pow_add_div_mod (x a b : Nat) (h : b < 2 ^ a) :
    (x * 2 ^ a + b) / 2 ^ a = x := by
  rw [Nat.add_comm, Nat.mul_comm, Nat.add_mul_div_left _ _ (Nat.pow_pos (by decide)),
      Nat.div_eq_of_lt h, Nat.zero_add]

private theorem add_mul_256_mod_256 (q r : Nat) :
    (q * 256 + r) % 256 = r % 256 := by
  rw [Nat.add_comm, Nat.mul_comm, Nat.add_mul_mod_self_left]

private theorem mod_pow_div_mod_256 (x k m : Nat) (h : m + 8 ≤ k) :
    ((x % 2 ^ k) / 2 ^ m) % 256 = (x / 2 ^ m) % 256 := by
  let d := k - m - 8
  have hk : k = m + 8 + d := by omega
  have hsplit : x = (x / 2 ^ k) * 2 ^ k + x % 2 ^ k := by
    rw [Nat.mul_comm]; exact (Nat.div_add_mod x (2 ^ k)).symm
  have hmul : (x / 2 ^ k) * 2 ^ k = ((x / 2 ^ k) * 2 ^ d * 256) * 2 ^ m := by
    have hpow : 2 ^ k = 2 ^ m * 256 * 2 ^ d := by
      have h256 : (2 : Nat) ^ 8 = 256 := by decide
      rw [hk, Nat.pow_add, Nat.pow_add, h256]
    rw [hpow]; ac_rfl
  calc ((x % 2 ^ k) / 2 ^ m) % 256
      = (((x / 2 ^ k) * 2 ^ d) * 256 + (x % 2 ^ k) / 2 ^ m) % 256 :=
        (add_mul_256_mod_256 _ _).symm
    _ = (2 ^ m * ((x / 2 ^ k) * 2 ^ d * 256) + x % 2 ^ k) / 2 ^ m % 256 := by
        rw [Nat.mul_add_div (Nat.pow_pos (by decide))]
    _ = ((x / 2 ^ k) * 2 ^ k + x % 2 ^ k) / 2 ^ m % 256 := by
        rw [Nat.mul_comm (2 ^ m), ← hmul]
    _ = (x / 2 ^ m) % 256 := by rw [← hsplit]

private theorem packedWord0_byte_val (player amount : Nat) (k : Nat) (hk : k < 32) :
    (leafPackedWord0 player amount / 2 ^ (8 * (31 - k))) % 256 =
      if k = 0 then 0
      else if k < 21 then ((player % 2 ^ 160) / 2 ^ (8 * (20 - k))) % 256
      else ((amount % 2 ^ 256) / 2 ^ (8 * (52 - k))) % 256 := by
  let p := player % 2 ^ 160
  let a := amount % 2 ^ 256
  have ha_div : a / 2 ^ 168 < 2 ^ 88 := by
    rw [Nat.div_lt_iff_lt_mul (by decide)]
    exact Nat.mod_lt _ (by decide)
  by_cases hk0 : k = 0
  · subst hk0
    simp only [↓reduceIte, Nat.sub_zero]
    rw [Nat.div_eq_of_lt (leafPackedWord0_lt player amount)]
  · simp only [hk0, ↓reduceIte]
    by_cases hk21 : k < 21
    · simp only [hk21, ↓reduceIte]
      unfold leafPackedWord0
      have hexp : 8 * (31 - k) = 88 + 8 * (20 - k) := by omega
      rw [hexp, Nat.pow_add, ← Nat.div_div_eq_div_mul,
          div_mul_pow_add_div_mod p 88 (a / 2 ^ 168) ha_div]
    · simp only [hk21, ↓reduceIte]
      unfold leafPackedWord0
      have hexp88 : (88 : Nat) = 8 * (31 - k) + 8 + 8 * (k - 21) := by omega
      have hdiv_sum : (p * 2 ^ 88 + a / 2 ^ 168) / 2 ^ (8 * (31 - k)) =
          p * 2 ^ (8 * (k - 21)) * 256 + (a / 2 ^ 168) / 2 ^ (8 * (31 - k)) := by
        have hsplit : p * 2 ^ 88 = (p * 2 ^ (8 * (k - 21)) * 256) * 2 ^ (8 * (31 - k)) := by
          rw [hexp88, Nat.pow_add, Nat.pow_add]
          have h256 : (2 : Nat) ^ 8 = 256 := by decide
          rw [h256]
          ac_rfl
        rw [hsplit, Nat.add_comm, Nat.mul_comm _ (2 ^ (8 * (31 - k))),
            Nat.add_mul_div_left _ _ (Nat.pow_pos (by decide)), Nat.add_comm]
      rw [hdiv_sum, add_mul_256_mod_256, Nat.div_div_eq_div_mul, ← Nat.pow_add]
      have hexp2 : 168 + 8 * (31 - k) = 8 * (52 - k) := by omega
      rw [hexp2]

private theorem packedWord1_byte_val (amount : Nat) (r : Nat) (hr : r < 21) :
    (leafPackedWord1 amount / 2 ^ (8 * (31 - r))) % 256 =
      ((amount % 2 ^ 256) / 2 ^ (8 * (20 - r))) % 256 := by
  unfold leafPackedWord1
  have hexp : 8 * (31 - r) = 88 + 8 * (20 - r) := by omega
  rw [hexp, Nat.pow_add, ← Nat.div_div_eq_div_mul,
      Nat.mul_div_cancel _ (Nat.pow_pos (by decide))]
  exact mod_pow_div_mod_256 (amount % 2 ^ 256) 168 (8 * (20 - r)) (by omega)

private theorem bigEndian20_mod_eq (player : Nat) :
    bigEndian20 (player % 2 ^ 160) = bigEndian20 player := by
  apply List.ext_getElem
  · simp [bigEndian20, bigEndianBytes_length]
  · intro i h1 h2
    simp only [bigEndian20, bigEndianBytes, List.getElem_map, List.getElem_range] at h1 ⊢
    have hi : i < 20 := by simpa [bigEndian20, bigEndianBytes] using h1
    congr 1
    exact mod_pow_div_mod_256 player 160 (8 * (20 - 1 - i)) (by omega)

private theorem bigEndian32_mod_eq (amount : Nat) :
    bigEndian32 (amount % 2 ^ 256) = bigEndian32 amount := by
  apply List.ext_getElem
  · simp [bigEndian32, bigEndianBytes_length]
  · intro i h1 h2
    simp only [bigEndian32, bigEndianBytes, List.getElem_map, List.getElem_range] at h1 ⊢
    have hi : i < 32 := by simpa [bigEndian32, bigEndianBytes] using h1
    congr 1
    exact mod_pow_div_mod_256 amount 256 (8 * (32 - 1 - i)) (by omega)

/-- Word-aligned 53-byte slice of `(leafPackedWord0 player amount, leafPackedWord1 amount)`
    equals the exact canonical `[0x00] ++ bigEndian20(player) ++ bigEndian32(amount)`! -/
theorem memorySliceBytes_leafPacked (mem : Nat → Uint256) (player amount : Nat)
    (h0 : mem 224 = Uint256.ofNat (leafPackedWord0 player amount))
    (h1 : mem 256 = Uint256.ofNat (leafPackedWord1 amount)) :
    memorySliceBytes mem 224 53 = leafPreimageBytes player amount := by
  have hw0 : (mem 224).val = leafPackedWord0 player amount := by
    rw [h0, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
    have hlt := Nat.lt_trans (leafPackedWord0_lt player amount) (by decide : 2 ^ 248 < 2 ^ 256)
    exact Nat.mod_eq_of_lt hlt
  have hw1 : (mem 256).val = leafPackedWord1 amount := by
    rw [h1, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
    exact Nat.mod_eq_of_lt (leafPackedWord1_lt amount)
  have hrange2 : List.range ((53 + 31) / 32) = [0, 1] := by decide
  unfold memorySliceBytes leafPreimageBytes
  rw [← bigEndian20_mod_eq player, ← bigEndian32_mod_eq amount, hrange2]
  simp only [List.flatMap_cons, List.flatMap_nil, List.append_nil,
    Nat.mul_zero, Nat.add_zero, Nat.mul_one]
  rw [hw0, hw1]
  apply List.ext_getElem
  · simp [wordBytes_length, bigEndian20, bigEndian32, bigEndianBytes_length]
  · intro k hk1 hk2
    have hk53 : k < 53 := by
      simpa [bigEndian20, bigEndian32, bigEndianBytes_length] using hk2
    rw [List.getElem_take]
    by_cases hk32 : k < 32
    · rw [List.getElem_append_left (by simp [wordBytes_length, hk32])]
      simp only [wordBytes, List.getElem_map, List.getElem_range]
      rw [packedWord0_byte_val player amount k hk32]
      by_cases hk0 : k = 0
      · subst hk0; rfl
      · simp only [hk0, ↓reduceIte]
        by_cases hk21 : k < 21
        · simp only [hk21, ↓reduceIte]
          have hidx : k < (([0x00] : List UInt8) ++ bigEndian20 (player % 2 ^ 160)).length := by
            simp [bigEndian20, bigEndianBytes_length]; omega
          rw [List.getElem_append_left hidx, List.getElem_append_right (by simp; omega)]
          simp only [List.length_singleton, bigEndian20, bigEndianBytes,
            List.getElem_map, List.getElem_range]
          have heq : 20 - 1 - (k - 1) = 20 - k := by omega
          rw [heq]
        · simp only [hk21, ↓reduceIte]
          have hge : (([0x00] : List UInt8) ++ bigEndian20 (player % 2 ^ 160)).length ≤ k := by
            simp [bigEndian20, bigEndianBytes_length]; omega
          rw [List.getElem_append_right hge]
          simp only [List.length_append, List.length_singleton, bigEndian20, bigEndian32,
            bigEndianBytes, List.length_map, List.length_range, List.getElem_map, List.getElem_range]
          have heq : 32 - 1 - (k - (1 + 20)) = 52 - k := by omega
          rw [heq]
    · rw [List.getElem_append_right (by simp [wordBytes_length]; omega)]
      simp only [wordBytes, List.length_map, List.length_range, List.getElem_map, List.getElem_range]
      have hr : k - 32 < 21 := by omega
      rw [packedWord1_byte_val amount (k - 32) hr]
      have hge : (([0x00] : List UInt8) ++ bigEndian20 (player % 2 ^ 160)).length ≤ k := by
        simp [bigEndian20, bigEndianBytes_length]; omega
      rw [List.getElem_append_right hge]
      simp only [List.length_append, List.length_singleton, bigEndian20, bigEndian32,
        bigEndianBytes, List.length_map, List.length_range, List.getElem_map, List.getElem_range]
      have heq : 32 - 1 - (k - (1 + 20)) = 20 - (k - 32) := by omega
      rw [heq]

/-- Physical byte-memory slice (`world.byteMemory.slice 224 53`) ALSO equals
    `leafPreimageBytes player amount` whenever `world` is `Coherent` with
    `memory 224 = leafPackedWord0` and `memory 256 = leafPackedWord1`! -/
theorem byteMemory_slice_leafPacked (world : Verity.ContractState) (player amount : Nat)
    (hcoh : Coherent world)
    (h0 : world.memory 224 = Uint256.ofNat (leafPackedWord0 player amount))
    (h1 : world.memory 256 = Uint256.ofNat (leafPackedWord1 amount)) :
    (world.byteMemory.slice 224 53).map (fun b => UInt8.ofNat b.val) =
      leafPreimageBytes player amount := by
  rw [← memorySliceBytes_leafPacked world.memory player amount h0 h1]
  have hbyte_eq_word : ∀ (base : Nat) (j : Fin 32),
      world.byteMemory.readByte (base + j.val) = valueWord (world.memory base) j := by
    intro base j
    have hc : world.memory base = wordValue (world.byteMemory.readWord base) := hcoh base
    rw [hc]
    have hround : valueWord (wordValue (world.byteMemory.readWord base)) =
        world.byteMemory.readWord base := by
      funext idx
      have hfold_lt : (List.ofFn (world.byteMemory.readWord base)).foldl
          (fun acc byte => acc * 256 + byte.val) 0 < 2 ^ 256 := by
        have hstep : ∀ (n : Nat) (f : Fin n → Byte),
            (List.ofFn f).foldl (fun acc byte => acc * 256 + byte.val) 0 < 256 ^ n := by
          intro n
          induction n with
          | zero => intro f; simp
          | succ m ih =>
            intro f
            rw [List.ofFn_succ_last, List.foldl_append]
            simp only [List.foldl_cons, List.foldl_nil]
            have h1 := ih (fun x => f x.castSucc)
            have h2 := (f (Fin.last m)).isLt
            rw [Nat.pow_succ]
            omega
        have hpow : (256 : Nat) ^ 32 = 2 ^ 256 := by decide
        exact hpow ▸ hstep 32 _
      let w := world.byteMemory.readWord base
      have hfold1 : (List.ofFn (valueWord (wordValue w))).foldl
          (fun acc byte => acc * 256 + byte.val) 0 = (wordValue w).val := by
        have h2 : (wordValue w).val < 256 ^ 32 := by
          have hp : (256 : Nat) ^ 32 = 2 ^ 256 := by decide
          exact hp ▸ (wordValue w).isLt
        exact boundedDigits_fold 32 (wordValue w).val h2
      have hfold2 : (List.ofFn w).foldl
          (fun acc byte => acc * 256 + byte.val) 0 = (wordValue w).val := by
        unfold wordValue
        rw [Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
        exact (Nat.mod_eq_of_lt hfold_lt).symm
      have huniq : ∀ (n : Nat) (f g : Fin n → Byte),
          (List.ofFn f).foldl (fun acc byte => acc * 256 + byte.val) 0 =
          (List.ofFn g).foldl (fun acc byte => acc * 256 + byte.val) 0 →
          f = g := by
        intro n
        induction n with
        | zero => intro f g _; funext x; exact x.elim0
        | succ m ih =>
          intro f g heq
          rw [List.ofFn_succ_last, List.ofFn_succ_last, List.foldl_append, List.foldl_append] at heq
          simp only [List.foldl_cons, List.foldl_nil] at heq
          have hfl := (f (Fin.last m)).isLt
          have hgl := (g (Fin.last m)).isLt
          have hlast : f (Fin.last m) = g (Fin.last m) := Fin.ext (by omega)
          have hinit : (List.ofFn (fun x : Fin m => f x.castSucc)).foldl
              (fun acc byte => acc * 256 + byte.val) 0 =
              (List.ofFn (fun x : Fin m => g x.castSucc)).foldl
              (fun acc byte => acc * 256 + byte.val) 0 := by omega
          have hpref := ih _ _ hinit
          funext x
          refine Fin.lastCases hlast ?_ x
          intro y
          exact congrFun hpref y
      exact congrFun (huniq 32 _ _ (hfold1.trans hfold2.symm)) idx
    rw [hround]; rfl
  have hrange2 : List.range ((53 + 31) / 32) = [0, 1] := by decide
  unfold memorySliceBytes Memory.slice
  rw [hrange2]
  simp only [List.flatMap_cons, List.flatMap_nil, List.append_nil,
    Nat.mul_zero, Nat.add_zero, Nat.mul_one]
  apply List.ext_getElem
  · simp [wordBytes_length]
  · intro k hk1 hk2
    have hk53 : k < 53 := by simpa using hk1
    simp only [List.getElem_map, List.getElem_range, List.getElem_take]
    by_cases hk32 : k < 32
    · rw [List.getElem_append_left (by simp [wordBytes_length, hk32])]
      have hb := hbyte_eq_word 224 ⟨k, hk32⟩
      rw [hb]
      simp only [valueWord, wordBytes, List.getElem_map, List.getElem_range]
      have hpow : (256 : Nat) ^ (31 - k) = 2 ^ (8 * (31 - k)) := by
        rw [show (256 : Nat) = 2 ^ 8 by decide, ← Nat.pow_mul]
      rw [hpow]
    · rw [List.getElem_append_right (by simp [wordBytes_length]; omega)]
      have hr : k - 32 < 32 := by omega
      have h256 : 224 + k = 256 + (k - 32) := by omega
      rw [h256, hbyte_eq_word 256 ⟨k - 32, hr⟩]
      simp only [valueWord, wordBytes, List.length_map, List.length_range,
        List.getElem_map, List.getElem_range]
      have hpow : (256 : Nat) ^ (31 - (k - 32)) = 2 ^ (8 * (31 - (k - 32))) := by
        rw [show (256 : Nat) = 2 ^ 8 by decide, ← Nat.pow_mul]
      rw [hpow]

/-! ### Stepping Through `leafFor.body` (All Allocations & All 3 `.forEach` Loops!) -/

private theorem execStmtList_append (oracle : DenoteOracle) (fields : List Field)
    (st : DenoteState) (l1 l2 : List Stmt) :
    execStmtList oracle fields st (l1 ++ l2) =
      match execStmtList oracle fields st l1 with
      | .continue s' => execStmtList oracle fields s' l2
      | other => other := by
  induction l1 generalizing st with
  | nil => rfl
  | cons hd tl ih =>
    simp only [List.cons_append, execStmtList]
    cases execStmt oracle fields st hd with
    | «continue» next => exact ih next
    | stop _ | «return» _ _ | revert | revertWithData _ => rfl

private theorem execForEachLoop_add (varName : String) (runBody : DenoteState → StmtOutcome) :
    ∀ n m idx st,
      execForEachLoop varName runBody st idx (n + m) =
        match execForEachLoop varName runBody st idx n with
        | .continue s' => execForEachLoop varName runBody s' (idx + n) m
        | other => other := by
  intro n
  induction n with
  | zero =>
    intro m idx st
    simp [execForEachLoop]
  | succ k ih =>
    intro m idx st
    have hsucc : k + 1 + m = (k + m) + 1 := by omega
    rw [hsucc]
    simp only [execForEachLoop]
    cases runBody { st with bindings := bindValue st.bindings varName (wordNormalize idx) } with
    | «continue» next =>
      dsimp only
      rw [ih m (idx + 1) next, show idx + 1 + k = idx + (k + 1) by omega]
    | stop _ | «return» _ _ | revert | revertWithData _ => rfl

private theorem writePhysicalMemoryValue_outside (world : Verity.ContractState)
    (offset query : Nat) (value : Uint256) (hcoh : Coherent world)
    (hdisj : query + 32 ≤ offset ∨ offset + 32 ≤ query) :
    (world.writePhysicalMemoryValue offset value).memory query = world.memory query :=
  writePhysicalMemoryWord_outside world offset (valueWord value) query hcoh hdisj

private theorem u256_add_val (x y : Nat) (hx : x < 2 ^ 256) (hy : y < 2 ^ 256)
    (hxy : x + y < 2 ^ 256) : ((Uint256.ofNat x) + (Uint256.ofNat y)).val = x + y := by
  have hsum : (Uint256.ofNat x).val + (Uint256.ofNat y).val < Uint256.modulus := by
    simp only [Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
      Nat.mod_eq_of_lt hx, Nat.mod_eq_of_lt hy]
    exact hxy
  change (Uint256.add (Uint256.ofNat x) (Uint256.ofNat y)).val = x + y
  rw [Uint256.addNoWrap hsum]
  simp only [Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
    Nat.mod_eq_of_lt hx, Nat.mod_eq_of_lt hy]

private theorem u256_sub_val (x y : Nat) (hx : x < 2 ^ 256) (hy : y < 2 ^ 256)
    (hle : y ≤ x) : ((Uint256.ofNat x) - (Uint256.ofNat y)).val = x - y := by
  change (Uint256.sub _ _).val = x - y
  have hlt : x - y < 2 ^ 256 := by omega
  simp [Uint256.sub, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
    Nat.mod_eq_of_lt hx, Nat.mod_eq_of_lt hy, hle, Nat.mod_eq_of_lt hlt]

private theorem u256_mul_val (x y : Nat) (hx : x < 2 ^ 256) (hy : y < 2 ^ 256)
    (hxy : x * y < 2 ^ 256) : ((Uint256.ofNat x) * (Uint256.ofNat y)).val = x * y := by
  change (Uint256.mul _ _).val = x * y
  simp [Uint256.mul, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
    Nat.mod_eq_of_lt hx, Nat.mod_eq_of_lt hy, Nat.mod_eq_of_lt hxy]

private theorem u256_div_val (x y : Nat) (hx : x < 2 ^ 256) (hy : y < 2 ^ 256)
    (hy0 : y ≠ 0) : ((Uint256.ofNat x) / (Uint256.ofNat y)).val = x / y := by
  change (Uint256.div _ _).val = x / y
  have hlt : x / y < 2 ^ 256 := Nat.lt_of_le_of_lt (Nat.div_le_self _ _) hx
  simp [Uint256.div, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
    Nat.mod_eq_of_lt hx, Nat.mod_eq_of_lt hy, hy0, Nat.mod_eq_of_lt hlt]

private theorem u256_shr_and_255_val (w sh : Nat) (hw : w < 2 ^ 256) (hsh : sh < 2 ^ 256) :
    (Uint256.and (Uint256.ofNat (Uint256.shr (Uint256.ofNat sh) (Uint256.ofNat w)).val) (Uint256.ofNat 255)).val =
      (w / 2 ^ sh) % 256 := by
  simp only [Uint256.and, Uint256.shr, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
    Nat.mod_eq_of_lt hw, Nat.mod_eq_of_lt hsh,
    Nat.mod_eq_of_lt (show 255 < 2 ^ 256 by decide), Nat.shiftRight_eq_div_pow]
  have hdiv_lt : w / 2 ^ sh < 2 ^ 256 := Nat.lt_of_le_of_lt (Nat.div_le_self _ _) hw
  rw [Nat.mod_eq_of_lt hdiv_lt, Nat.mod_eq_of_lt hdiv_lt,
      show (255 : Nat) = 2 ^ 8 - 1 by decide, nat_land_two_pow_sub_one,
      Nat.mod_eq_of_lt (Nat.lt_trans (Nat.mod_lt _ (by decide)) (by decide))]

private theorem u256_shl_val (sh v : Nat) (hsh : sh < 2 ^ 256) (hv : v < 2 ^ 256)
    (hlt : v * 2 ^ sh < 2 ^ 256) :
    (Uint256.shl (Uint256.ofNat sh) (Uint256.ofNat v)).val = v * 2 ^ sh := by
  simp only [Uint256.shl, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS,
    Nat.mod_eq_of_lt hsh, Nat.mod_eq_of_lt hv, Nat.shiftLeft_eq, Nat.mod_eq_of_lt hlt]

/-- **`leafFor(player, amount)` dirty-calldata rejection (`executeBody`):**
    Whenever calldata word at offset 4 (the `address player` argument) has dirty
    upper 96 bits (`calldataload 4 ≥ 2^160`), `leafFor` ALWAYS reverts with empty
    revert bytes `[]` and preserves persistent storage identically. -/
theorem seasonPot_leafFor_reverts_dirty_player (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hdirty : 2 ^ 160 ≤ calldataloadWord before.selector before.calldata 4) :
    executeBody oracle seasonPotFields before bindings fnLeafFor.body
      seasonPotModel.errors (byteCalls := byteCalls) (immutables := immutables) =
      .ok ⟨false, [], beginTransaction before⟩ := by
  have hnotlt : ¬ (calldataloadWord before.selector before.calldata 4 <
      1461501637330902918203684832716283019655932542976) := by
    change ¬ (calldataloadWord before.selector before.calldata 4 < 2 ^ 160)
    omega
  have hnorm64 : wordNormalize 64 = 64 := by decide
  have hnorm128 : wordNormalize 128 = 128 := by decide
  have hnorm4 : wordNormalize 4 = 4 := by decide
  have hnormA : wordNormalize 1461501637330902918203684832716283019655932542976 =
      1461501637330902918203684832716283019655932542976 := by decide
  have hsel : (beginTransaction before).selector = before.selector := rfl
  have hcd : ((beginTransaction before).writePhysicalMemoryValue 64 (Uint256.ofNat 128)).calldata =
      before.calldata := rfl
  simp only [executeBody, fnLeafFor, seasonPotFn, seasonPotModel,
    execStmtList, execStmt, evalExpr, bind, Option.bind, pure,
    List.getElem_cons_succ, List.getElem_cons_zero, hnorm64, hnorm128, hnorm4, hnormA, hsel, hcd]
  simp [hnotlt, boolWord, finishFrame]

/-! #### Inductive Loop Proofs for Loop 2 (20 bytes of `player`) and Loop 3 (32 bytes of `amount`) -/

private def leafForLoop1Body : List Stmt :=
  [.letVar "_verity_slice_tmp_12" (.bitAnd (.shr (.mul (.literal 8) (.sub (.literal 31) (.sub (.localVar "_verity_slice_tmp_11") (.mul (.div (.localVar "_verity_slice_tmp_11") (.literal 32)) (.literal 32))))) (.mload (.add (.localVar "_verity_slice_tmp_0") (.mul (.div (.localVar "_verity_slice_tmp_11") (.literal 32)) (.literal 32))))) (.literal 255)),
   .letVar "_verity_slice_tmp_13" (.add (.localVar "_verity_slice_tmp_7") (.mul (.div (.add (.localVar "_verity_slice_tmp_10") (.localVar "_verity_slice_tmp_11")) (.literal 32)) (.literal 32))),
   .mstore (.localVar "_verity_slice_tmp_13") (.add (.mload (.localVar "_verity_slice_tmp_13")) (.shl (.mul (.literal 8) (.sub (.literal 31) (.sub (.add (.localVar "_verity_slice_tmp_10") (.localVar "_verity_slice_tmp_11")) (.mul (.div (.add (.localVar "_verity_slice_tmp_10") (.localVar "_verity_slice_tmp_11")) (.literal 32)) (.literal 32))))) (.localVar "_verity_slice_tmp_12")))]

private def leafForLoop2Body : List Stmt :=
  [.letVar "_verity_slice_tmp_15" (.bitAnd (.shr (.mul (.literal 8) (.sub (.literal 31) (.sub (.localVar "_verity_slice_tmp_14") (.mul (.div (.localVar "_verity_slice_tmp_14") (.literal 32)) (.literal 32))))) (.mload (.add (.localVar "_verity_slice_tmp_2") (.mul (.div (.localVar "_verity_slice_tmp_14") (.literal 32)) (.literal 32))))) (.literal 255)),
   .letVar "_verity_slice_tmp_16" (.add (.localVar "_verity_slice_tmp_7") (.mul (.div (.add (.localVar "_verity_slice_tmp_10") (.localVar "_verity_slice_tmp_14")) (.literal 32)) (.literal 32))),
   .mstore (.localVar "_verity_slice_tmp_16") (.add (.mload (.localVar "_verity_slice_tmp_16")) (.shl (.mul (.literal 8) (.sub (.literal 31) (.sub (.add (.localVar "_verity_slice_tmp_10") (.localVar "_verity_slice_tmp_14")) (.mul (.div (.add (.localVar "_verity_slice_tmp_10") (.localVar "_verity_slice_tmp_14")) (.literal 32)) (.literal 32))))) (.localVar "_verity_slice_tmp_15")))]

private def leafForLoop3Body : List Stmt :=
  [.letVar "_verity_slice_tmp_18" (.bitAnd (.shr (.mul (.literal 8) (.sub (.literal 31) (.sub (.localVar "_verity_slice_tmp_17") (.mul (.div (.localVar "_verity_slice_tmp_17") (.literal 32)) (.literal 32))))) (.mload (.add (.localVar "_verity_slice_tmp_4") (.mul (.div (.localVar "_verity_slice_tmp_17") (.literal 32)) (.literal 32))))) (.literal 255)),
   .letVar "_verity_slice_tmp_19" (.add (.localVar "_verity_slice_tmp_7") (.mul (.div (.add (.localVar "_verity_slice_tmp_10") (.localVar "_verity_slice_tmp_17")) (.literal 32)) (.literal 32))),
   .mstore (.localVar "_verity_slice_tmp_19") (.add (.mload (.localVar "_verity_slice_tmp_19")) (.shl (.mul (.literal 8) (.sub (.literal 31) (.sub (.add (.localVar "_verity_slice_tmp_10") (.localVar "_verity_slice_tmp_17")) (.mul (.div (.add (.localVar "_verity_slice_tmp_10") (.localVar "_verity_slice_tmp_17")) (.literal 32)) (.literal 32))))) (.localVar "_verity_slice_tmp_18")))]

/-- Generic single-step evaluation for the byte-copy loop body shared by Loops 2 and 3. -/
private theorem byteCopyBody_step (oracle : DenoteOracle) (st : DenoteState)
    (srcPtrVar idxVar byteVar dstPtrVar : String)
    (srcBase dstBase dstOff idx : Nat) (srcWord oldDstWord : Nat)
    (hsrcBase : srcBase < 2 ^ 256) (hdstBase : dstBase < 2 ^ 256)
    (hdstOff : dstOff < 2 ^ 256) (hidx : idx < 32)
    (hsum_lt : dstOff + idx < 2 ^ 256)
    (hdst_target_lt : dstBase + ((dstOff + idx) / 32) * 32 < 2 ^ 256)
    (hsrcWord : srcWord < 2 ^ 256) (holdDstWord : oldDstWord < 2 ^ 256)
    (hnew_lt : oldDstWord + ((srcWord / 2 ^ (8 * (31 - idx))) % 256) *
        2 ^ (8 * (31 - (dstOff + idx) % 32)) < 2 ^ 256)
    (hne1 : byteVar ≠ "_verity_slice_tmp_7")
    (hne2 : byteVar ≠ "_verity_slice_tmp_10")
    (hne3 : byteVar ≠ idxVar)
    (hne4 : dstPtrVar ≠ "_verity_slice_tmp_10")
    (hne5 : dstPtrVar ≠ idxVar)
    (hne6 : dstPtrVar ≠ byteVar)
    (hb_src : lookupValue st.bindings srcPtrVar = srcBase)
    (hb_dst : lookupValue st.bindings "_verity_slice_tmp_7" = dstBase)
    (hb_off : lookupValue st.bindings "_verity_slice_tmp_10" = dstOff)
    (hb_idx : lookupValue st.bindings idxVar = idx)
    (hm_src : (st.world.memory srcBase).val = srcWord)
    (hm_dst : (st.world.memory (dstBase + ((dstOff + idx) / 32) * 32)).val = oldDstWord) :
    let byteVal := (srcWord / 2 ^ (8 * (31 - idx))) % 256
    let dstAddr := dstBase + ((dstOff + idx) / 32) * 32
    let newWord := oldDstWord + byteVal * 2 ^ (8 * (31 - (dstOff + idx) % 32))
    execStmtList oracle seasonPotFields st
      [.letVar byteVar (.bitAnd (.shr (.mul (.literal 8) (.sub (.literal 31) (.sub (.localVar idxVar) (.mul (.div (.localVar idxVar) (.literal 32)) (.literal 32))))) (.mload (.add (.localVar srcPtrVar) (.mul (.div (.localVar idxVar) (.literal 32)) (.literal 32))))) (.literal 255)),
       .letVar dstPtrVar (.add (.localVar "_verity_slice_tmp_7") (.mul (.div (.add (.localVar "_verity_slice_tmp_10") (.localVar idxVar)) (.literal 32)) (.literal 32))),
       .mstore (.localVar dstPtrVar) (.add (.mload (.localVar dstPtrVar)) (.shl (.mul (.literal 8) (.sub (.literal 31) (.sub (.add (.localVar "_verity_slice_tmp_10") (.localVar idxVar)) (.mul (.div (.add (.localVar "_verity_slice_tmp_10") (.localVar idxVar)) (.literal 32)) (.literal 32))))) (.localVar byteVar)))] =
    .continue { st with
      bindings := bindValue (bindValue st.bindings byteVar byteVal) dstPtrVar dstAddr,
      world := st.world.writePhysicalMemoryValue dstAddr (Uint256.ofNat newWord) } := by
  dsimp only
  have hwn8 : wordNormalize 8 = 8 := by decide
  have hwn31 : wordNormalize 31 = 31 := by decide
  have hwn32 : wordNormalize 32 = 32 := by decide
  have hwn255 : wordNormalize 255 = 255 := by decide
  have hidx_lt : idx < 2 ^ 256 := by omega
  have hdiv_idx : idx / 32 = 0 := Nat.div_eq_of_lt hidx
  have hq_lt : (dstOff + idx) / 32 < 2 ^ 256 := Nat.lt_of_le_of_lt (Nat.div_le_self _ _) hsum_lt
  have hq32_lt : ((dstOff + idx) / 32) * 32 < 2 ^ 256 := by omega
  have hq32_le : ((dstOff + idx) / 32) * 32 ≤ dstOff + idx := by
    have := Nat.div_add_mod (dstOff + idx) 32; omega
  have hrem_eq : dstOff + idx - ((dstOff + idx) / 32) * 32 = (dstOff + idx) % 32 := by
    have := Nat.div_add_mod (dstOff + idx) 32; omega
  have hrem_le31 : (dstOff + idx) % 32 ≤ 31 := by
    have := Nat.mod_lt (dstOff + idx) (by decide : 0 < 32); omega
  have hrem_lt : (dstOff + idx) % 32 < 2 ^ 256 := by omega
  -- Evaluate statement 1 (extract byte)
  have he1 : evalExpr oracle seasonPotFields st
      (.bitAnd (.shr (.mul (.literal 8) (.sub (.literal 31) (.sub (.localVar idxVar) (.mul (.div (.localVar idxVar) (.literal 32)) (.literal 32))))) (.mload (.add (.localVar srcPtrVar) (.mul (.div (.localVar idxVar) (.literal 32)) (.literal 32))))) (.literal 255)) =
      some ((srcWord / 2 ^ (8 * (31 - idx))) % 256) := by
    simp only [evalExpr, bind, Option.bind, pure, hb_idx, hb_src, hwn8, hwn31, hwn32, hwn255]
    rw [u256_div_val idx 32 hidx_lt (by decide) (by decide), hdiv_idx,
        u256_mul_val 0 32 (by decide) (by decide) (by decide), Nat.zero_mul,
        u256_sub_val idx 0 hidx_lt (by decide) (by omega), Nat.sub_zero,
        u256_sub_val 31 idx (by decide) hidx_lt (by omega),
        u256_mul_val 8 (31 - idx) (by decide) (by omega) (by omega),
        u256_add_val srcBase 0 hsrcBase (by decide) (by omega), Nat.add_zero, hm_src,
        u256_shr_and_255_val srcWord (8 * (31 - idx)) hsrcWord (by omega)]
  -- Evaluate statement 2 (destination address)
  let s1 : DenoteState := { st with bindings := bindValue st.bindings byteVar ((srcWord / 2 ^ (8 * (31 - idx))) % 256) }
  have he2 : evalExpr oracle seasonPotFields s1
      (.add (.localVar "_verity_slice_tmp_7") (.mul (.div (.add (.localVar "_verity_slice_tmp_10") (.localVar idxVar)) (.literal 32)) (.literal 32))) =
      some (dstBase + ((dstOff + idx) / 32) * 32) := by
    simp only [evalExpr, bind, Option.bind, pure, s1, hwn32,
      lookupValue_bindValue_ne _ _ _ _ hne1,
      lookupValue_bindValue_ne _ _ _ _ hne2,
      lookupValue_bindValue_ne _ _ _ _ hne3, hb_dst, hb_off, hb_idx]
    rw [u256_add_val dstOff idx hdstOff hidx_lt hsum_lt,
        u256_div_val (dstOff + idx) 32 hsum_lt (by decide) (by decide),
        u256_mul_val ((dstOff + idx) / 32) 32 hq_lt (by decide) hq32_lt,
        u256_add_val dstBase (((dstOff + idx) / 32) * 32) hdstBase hq32_lt hdst_target_lt]
  -- Evaluate statement 3 (mstore value)
  let s2 : DenoteState := { s1 with bindings := bindValue s1.bindings dstPtrVar (dstBase + ((dstOff + idx) / 32) * 32) }
  have he3_off : evalExpr oracle seasonPotFields s2 (.localVar dstPtrVar) =
      some (dstBase + ((dstOff + idx) / 32) * 32) := by
    simp [evalExpr, s2]
  have hshl_lt : ((srcWord / 2 ^ (8 * (31 - idx))) % 256) *
      2 ^ (8 * (31 - (dstOff + idx) % 32)) < 2 ^ 256 := by omega
  have he3_val : evalExpr oracle seasonPotFields s2
      (.add (.mload (.localVar dstPtrVar)) (.shl (.mul (.literal 8) (.sub (.literal 31) (.sub (.add (.localVar "_verity_slice_tmp_10") (.localVar idxVar)) (.mul (.div (.add (.localVar "_verity_slice_tmp_10") (.localVar idxVar)) (.literal 32)) (.literal 32))))) (.localVar byteVar))) =
      some (oldDstWord + ((srcWord / 2 ^ (8 * (31 - idx))) % 256) * 2 ^ (8 * (31 - (dstOff + idx) % 32))) := by
    simp only [evalExpr, bind, Option.bind, pure, s2, s1, hwn8, hwn31, hwn32,
      lookupValue_bindValue_same,
      lookupValue_bindValue_ne _ _ _ _ hne4,
      lookupValue_bindValue_ne _ _ _ _ hne5,
      lookupValue_bindValue_ne _ _ _ _ hne6,
      lookupValue_bindValue_ne _ _ _ _ hne2,
      lookupValue_bindValue_ne _ _ _ _ hne3, hb_off, hb_idx, hm_dst]
    rw [u256_add_val dstOff idx hdstOff hidx_lt hsum_lt,
        u256_div_val (dstOff + idx) 32 hsum_lt (by decide) (by decide),
        u256_mul_val ((dstOff + idx) / 32) 32 hq_lt (by decide) hq32_lt,
        u256_sub_val (dstOff + idx) (((dstOff + idx) / 32) * 32) hsum_lt hq32_lt hq32_le,
        hrem_eq,
        u256_sub_val 31 ((dstOff + idx) % 32) (by decide) hrem_lt hrem_le31,
        u256_mul_val 8 (31 - (dstOff + idx) % 32) (by decide) (by omega) (by omega),
        u256_shl_val (8 * (31 - (dstOff + idx) % 32)) ((srcWord / 2 ^ (8 * (31 - idx))) % 256)
          (by omega) (Nat.lt_trans (Nat.mod_lt _ (by decide)) (by decide)) hshl_lt,
        u256_add_val oldDstWord _ holdDstWord hshl_lt hnew_lt]
  -- Stitch the 3 statements together
  rw [execStmtList, execStmt, he1]; dsimp only
  have h2 : execStmt oracle seasonPotFields s1
      (.letVar dstPtrVar (.add (.localVar "_verity_slice_tmp_7") (.mul (.div (.add (.localVar "_verity_slice_tmp_10") (.localVar idxVar)) (.literal 32)) (.literal 32)))) =
      .continue s2 := by
    simp only [execStmt, he2]; rfl
  rw [execStmtList, h2]; dsimp only
  have h3 : execStmt oracle seasonPotFields s2
      (.mstore (.localVar dstPtrVar) (.add (.mload (.localVar dstPtrVar)) (.shl (.mul (.literal 8) (.sub (.literal 31) (.sub (.add (.localVar "_verity_slice_tmp_10") (.localVar idxVar)) (.mul (.div (.add (.localVar "_verity_slice_tmp_10") (.localVar idxVar)) (.literal 32)) (.literal 32))))) (.localVar byteVar)))) =
      .continue { s2 with
        world := s2.world.writePhysicalMemoryValue (dstBase + ((dstOff + idx) / 32) * 32)
          (Uint256.ofNat (oldDstWord + ((srcWord / 2 ^ (8 * (31 - idx))) % 256) *
            2 ^ (8 * (31 - (dstOff + idx) % 32)))) } := by
    simp only [execStmt, he3_off, he3_val]
  rw [execStmtList, h3]; rfl

private theorem loop2_step_arith (p idx : Nat) (hp : p < 2 ^ 160) (hidx : idx < 20) :
    let oldVal := (p / 2 ^ (8 * (20 - idx))) * 2 ^ (8 * (31 - idx))
    let byteVal := (p * 2 ^ 96 / 2 ^ (8 * (31 - idx))) % 256
    oldVal + byteVal * 2 ^ (8 * (30 - idx)) =
      (p / 2 ^ (8 * (19 - idx))) * 2 ^ (8 * (30 - idx)) ∧
    (p / 2 ^ (8 * (19 - idx))) * 2 ^ (8 * (30 - idx)) < 2 ^ 256 := by
  dsimp only
  have hexp96 : 8 * (31 - idx) = 96 + 8 * (19 - idx) := by omega
  have hbyte : p * 2 ^ 96 / 2 ^ (8 * (31 - idx)) = p / 2 ^ (8 * (19 - idx)) := by
    rw [hexp96, Nat.pow_add, ← Nat.div_div_eq_div_mul,
        Nat.mul_div_cancel _ (Nat.pow_pos (by decide))]
  have hexp20 : 8 * (20 - idx) = 8 * (19 - idx) + 8 := by omega
  have hexp31 : 8 * (31 - idx) = 8 + 8 * (30 - idx) := by omega
  have h256 : (2 : Nat) ^ 8 = 256 := by decide
  have hold : (p / 2 ^ (8 * (20 - idx))) * 2 ^ (8 * (31 - idx)) =
      ((p / 2 ^ (8 * (19 - idx))) / 256) * 256 * 2 ^ (8 * (30 - idx)) := by
    rw [hexp20, hexp31, Nat.pow_add, Nat.pow_add, h256, ← Nat.div_div_eq_div_mul, Nat.mul_assoc]
  have hsum : (p / 2 ^ (8 * (20 - idx))) * 2 ^ (8 * (31 - idx)) +
      (p * 2 ^ 96 / 2 ^ (8 * (31 - idx))) % 256 * 2 ^ (8 * (30 - idx)) =
      (p / 2 ^ (8 * (19 - idx))) * 2 ^ (8 * (30 - idx)) := by
    rw [hold, hbyte, ← Nat.add_mul]
    congr 1
    have := Nat.div_add_mod (p / 2 ^ (8 * (19 - idx))) 256
    omega
  refine ⟨hsum, ?_⟩
  have hdiv_lt : p / 2 ^ (8 * (19 - idx)) < 2 ^ (8 * (idx + 1)) := by
    rw [Nat.div_lt_iff_lt_mul (Nat.pow_pos (by decide)), ← Nat.pow_add]
    have h160 : 8 * (idx + 1) + 8 * (19 - idx) = 160 := by omega
    rw [h160]; exact hp
  calc (p / 2 ^ (8 * (19 - idx))) * 2 ^ (8 * (30 - idx))
      < 2 ^ (8 * (idx + 1)) * 2 ^ (8 * (30 - idx)) :=
        Nat.mul_lt_mul_of_pos_right hdiv_lt (Nat.pow_pos (by decide))
    _ = 2 ^ (8 * (idx + 1) + 8 * (30 - idx)) := (Nat.pow_add _ _ _).symm
    _ = 2 ^ 248 := by congr 1; omega
    _ < 2 ^ 256 := by decide

private theorem loop2_exec (oracle : DenoteOracle) (p a : Nat)
    (hp : p < 2 ^ 160) :
    ∀ rem idx (st : DenoteState),
      idx + rem = 20 →
      lookupValue st.bindings "_verity_slice_tmp_2" = 160 →
      lookupValue st.bindings "_verity_slice_tmp_4" = 192 →
      lookupValue st.bindings "_verity_slice_tmp_6" = 53 →
      lookupValue st.bindings "_verity_slice_tmp_7" = 224 →
      lookupValue st.bindings "_verity_slice_tmp_10" = 1 →
      Coherent st.world →
      st.world.memory 160 = Uint256.ofNat (p * 2 ^ 96) →
      st.world.memory 192 = Uint256.ofNat a →
      st.world.memory 224 = Uint256.ofNat ((p / 2 ^ (8 * (20 - idx))) * 2 ^ (8 * (31 - idx))) →
      st.world.memory 256 = Uint256.ofNat 0 →
      ∃ st' : DenoteState,
        execForEachLoop "_verity_slice_tmp_14"
          (fun ls => execStmtList oracle seasonPotFields ls leafForLoop2Body)
          st idx rem = .continue st' ∧
        lookupValue st'.bindings "_verity_slice_tmp_4" = 192 ∧
        lookupValue st'.bindings "_verity_slice_tmp_6" = 53 ∧
        lookupValue st'.bindings "_verity_slice_tmp_7" = 224 ∧
        lookupValue st'.bindings "_verity_slice_tmp_10" = 1 ∧
        Coherent st'.world ∧
        st'.world.memory 192 = Uint256.ofNat a ∧
        st'.world.memory 224 = Uint256.ofNat (p * 2 ^ 88) ∧
        st'.world.memory 256 = Uint256.ofNat 0 ∧
        PersistentStateEq st.world st'.world := by
  intro rem
  induction rem with
  | zero =>
    intro idx st hsum _ h4 h6 h7 h10 hcoh _ hm192 hm224 hm256
    have hidx : idx = 20 := by omega
    subst hidx
    refine ⟨st, rfl, h4, h6, h7, h10, hcoh, hm192, ?_, hm256, PersistentStateEq.refl _⟩
    simpa using hm224
  | succ r ih =>
    intro idx st hsum h2 h4 h6 h7 h10 hcoh hm160 hm192 hm224 hm256
    have hidx : idx < 20 := by omega
    have hnorm_idx : wordNormalize idx = idx := wordNormalize_lt _ (by omega)
    have hp96_lt : p * 2 ^ 96 < 2 ^ 256 := by
      calc p * 2 ^ 96 < 2 ^ 160 * 2 ^ 96 := Nat.mul_lt_mul_of_pos_right hp (by decide)
        _ = 2 ^ 256 := by decide
    have hold_lt : (p / 2 ^ (8 * (20 - idx))) * 2 ^ (8 * (31 - idx)) < 2 ^ 256 := by
      have hdiv_lt : p / 2 ^ (8 * (20 - idx)) < 2 ^ (8 * idx) := by
        rw [Nat.div_lt_iff_lt_mul (Nat.pow_pos (by decide)), ← Nat.pow_add]
        have : 8 * idx + 8 * (20 - idx) = 160 := by omega
        rw [this]; exact hp
      calc (p / 2 ^ (8 * (20 - idx))) * 2 ^ (8 * (31 - idx))
          < 2 ^ (8 * idx) * 2 ^ (8 * (31 - idx)) :=
            Nat.mul_lt_mul_of_pos_right hdiv_lt (Nat.pow_pos (by decide))
        _ = 2 ^ (8 * idx + 8 * (31 - idx)) := (Nat.pow_add _ _ _).symm
        _ = 2 ^ 248 := by congr 1; omega
        _ < 2 ^ 256 := by decide
    have h160_val : (st.world.memory 160).val = p * 2 ^ 96 := by
      rw [hm160, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt hp96_lt]
    have h224_val : (st.world.memory 224).val =
        (p / 2 ^ (8 * (20 - idx))) * 2 ^ (8 * (31 - idx)) := by
      rw [hm224, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt hold_lt]
    obtain ⟨harith, hnew_lt⟩ := loop2_step_arith p idx hp hidx
    have hq0 : (1 + idx) / 32 = 0 := by omega
    have hmod_eq : (1 + idx) % 32 = 1 + idx := Nat.mod_eq_of_lt (by omega)
    have h30 : 31 - (1 + idx) % 32 = 30 - idx := by rw [hmod_eq]; omega
    let ls0 : DenoteState := { st with bindings := bindValue st.bindings "_verity_slice_tmp_14" idx }
    have hb2 : lookupValue ls0.bindings "_verity_slice_tmp_2" = 160 := by
      rw [lookupValue_bindValue_ne _ _ _ _ (by decide)]; exact h2
    have hb7 : lookupValue ls0.bindings "_verity_slice_tmp_7" = 224 := by
      rw [lookupValue_bindValue_ne _ _ _ _ (by decide)]; exact h7
    have hb10 : lookupValue ls0.bindings "_verity_slice_tmp_10" = 1 := by
      rw [lookupValue_bindValue_ne _ _ _ _ (by decide)]; exact h10
    have hstep := byteCopyBody_step oracle ls0
      "_verity_slice_tmp_2" "_verity_slice_tmp_14" "_verity_slice_tmp_15" "_verity_slice_tmp_16"
      160 224 1 idx (p * 2 ^ 96) ((p / 2 ^ (8 * (20 - idx))) * 2 ^ (8 * (31 - idx)))
      (by decide) (by decide) (by decide) (by omega) (by omega) (by rw [hq0]; decide)
      hp96_lt hold_lt (by rw [h30, harith]; exact hnew_lt)
      (by decide) (by decide) (by decide) (by decide) (by decide) (by decide)
      hb2 hb7 hb10 (lookupValue_bindValue_same _ _ _) h160_val (by rw [hq0]; simpa using h224_val)
    simp only [hq0, Nat.zero_mul, Nat.add_zero, h30, harith] at hstep
    unfold execForEachLoop
    dsimp only
    rw [hnorm_idx]
    have hstep' : execStmtList oracle seasonPotFields ls0 leafForLoop2Body =
        .continue { ls0 with
          bindings := bindValue (bindValue ls0.bindings "_verity_slice_tmp_15"
            ((p * 2 ^ 96 / 2 ^ (8 * (31 - idx))) % 256)) "_verity_slice_tmp_16" 224,
          world := st.world.writePhysicalMemoryValue 224
            (Uint256.ofNat ((p / 2 ^ (8 * (19 - idx))) * 2 ^ (8 * (30 - idx)))) } := hstep
    rw [show execStmtList oracle seasonPotFields
        { st with bindings := bindValue st.bindings "_verity_slice_tmp_14" idx } leafForLoop2Body =
        execStmtList oracle seasonPotFields ls0 leafForLoop2Body from rfl, hstep']
    let st1 : DenoteState := { ls0 with
      bindings := bindValue (bindValue ls0.bindings "_verity_slice_tmp_15"
        ((p * 2 ^ 96 / 2 ^ (8 * (31 - idx))) % 256)) "_verity_slice_tmp_16" 224,
      world := st.world.writePhysicalMemoryValue 224
        (Uint256.ofNat ((p / 2 ^ (8 * (19 - idx))) * 2 ^ (8 * (30 - idx)))) }
    have h1_2 : lookupValue st1.bindings "_verity_slice_tmp_2" = 160 := by
      simp only [st1,
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_16" ≠ "_verity_slice_tmp_2"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_15" ≠ "_verity_slice_tmp_2")]
      exact hb2
    have h1_4 : lookupValue st1.bindings "_verity_slice_tmp_4" = 192 := by
      simp only [st1, ls0,
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_16" ≠ "_verity_slice_tmp_4"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_15" ≠ "_verity_slice_tmp_4"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_14" ≠ "_verity_slice_tmp_4")]
      exact h4
    have h1_6 : lookupValue st1.bindings "_verity_slice_tmp_6" = 53 := by
      simp only [st1, ls0,
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_16" ≠ "_verity_slice_tmp_6"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_15" ≠ "_verity_slice_tmp_6"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_14" ≠ "_verity_slice_tmp_6")]
      exact h6
    have h1_7 : lookupValue st1.bindings "_verity_slice_tmp_7" = 224 := by
      simp only [st1,
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_16" ≠ "_verity_slice_tmp_7"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_15" ≠ "_verity_slice_tmp_7")]
      exact hb7
    have h1_10 : lookupValue st1.bindings "_verity_slice_tmp_10" = 1 := by
      simp only [st1,
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_16" ≠ "_verity_slice_tmp_10"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_15" ≠ "_verity_slice_tmp_10")]
      exact hb10
    have hm160_1 : st1.world.memory 160 = Uint256.ofNat (p * 2 ^ 96) := by
      rw [writePhysicalMemoryValue_outside _ 224 160 _ hcoh (Or.inl (by decide))]; exact hm160
    have hm192_1 : st1.world.memory 192 = Uint256.ofNat a := by
      rw [writePhysicalMemoryValue_outside _ 224 192 _ hcoh (Or.inl (by decide))]; exact hm192
    have hm256_1 : st1.world.memory 256 = Uint256.ofNat 0 := by
      rw [writePhysicalMemoryValue_outside _ 224 256 _ hcoh (Or.inr (by decide))]; exact hm256
    have hm224_1 : st1.world.memory 224 =
        Uint256.ofNat ((p / 2 ^ (8 * (20 - (idx + 1)))) * 2 ^ (8 * (31 - (idx + 1)))) := by
      have h19 : 20 - (idx + 1) = 19 - idx := by omega
      have h30' : 31 - (idx + 1) = 30 - idx := by omega
      rw [h19, h30']
      exact writePhysicalMemoryValue_at st.world 224 _
    obtain ⟨st', hrun, h4', h6', h7', h10', hcoh', hm192', hm224', hm256', hpers'⟩ :=
      ih (idx + 1) st1 (by omega) h1_2 h1_4 h1_6 h1_7 h1_10
        (writePhysicalMemoryValue_coherent _ _ _) hm160_1 hm192_1 hm224_1 hm256_1
    exact ⟨st', hrun, h4', h6', h7', h10', hcoh', hm192', hm224', hm256',
      (writePhysicalMemoryValue_preserves_persistent _ _ _).trans hpers'⟩

private theorem loop3A_step_arith (p a idx : Nat) (hp : p < 2 ^ 160) (ha : a < 2 ^ 256) (hidx : idx < 11) :
    let oldVal := p * 2 ^ 88 + (a / 2 ^ (8 * (32 - idx))) * 2 ^ (8 * (11 - idx))
    let byteVal := (a / 2 ^ (8 * (31 - idx))) % 256
    oldVal + byteVal * 2 ^ (8 * (10 - idx)) =
      p * 2 ^ 88 + (a / 2 ^ (8 * (31 - idx))) * 2 ^ (8 * (10 - idx)) ∧
    p * 2 ^ 88 + (a / 2 ^ (8 * (31 - idx))) * 2 ^ (8 * (10 - idx)) < 2 ^ 256 := by
  dsimp only
  have hexp32 : 8 * (32 - idx) = 8 * (31 - idx) + 8 := by omega
  have hexp11 : 8 * (11 - idx) = 8 + 8 * (10 - idx) := by omega
  have h256 : (2 : Nat) ^ 8 = 256 := by decide
  have hold : (a / 2 ^ (8 * (32 - idx))) * 2 ^ (8 * (11 - idx)) =
      ((a / 2 ^ (8 * (31 - idx))) / 256) * 256 * 2 ^ (8 * (10 - idx)) := by
    rw [hexp32, hexp11, Nat.pow_add, Nat.pow_add, h256, ← Nat.div_div_eq_div_mul, Nat.mul_assoc]
  have hsum : p * 2 ^ 88 + (a / 2 ^ (8 * (32 - idx))) * 2 ^ (8 * (11 - idx)) +
      (a / 2 ^ (8 * (31 - idx))) % 256 * 2 ^ (8 * (10 - idx)) =
      p * 2 ^ 88 + (a / 2 ^ (8 * (31 - idx))) * 2 ^ (8 * (10 - idx)) := by
    rw [Nat.add_assoc, hold, ← Nat.add_mul]
    congr 1; congr 1
    have := Nat.div_add_mod (a / 2 ^ (8 * (31 - idx))) 256
    omega
  refine ⟨hsum, ?_⟩
  have hdiv_lt : a / 2 ^ (8 * (31 - idx)) < 2 ^ (8 * (idx + 1)) := by
    rw [Nat.div_lt_iff_lt_mul (Nat.pow_pos (by decide)), ← Nat.pow_add]
    have h256e : 8 * (idx + 1) + 8 * (31 - idx) = 256 := by omega
    rw [h256e]; exact ha
  have hterm_lt : (a / 2 ^ (8 * (31 - idx))) * 2 ^ (8 * (10 - idx)) < 2 ^ 88 := by
    calc (a / 2 ^ (8 * (31 - idx))) * 2 ^ (8 * (10 - idx))
        < 2 ^ (8 * (idx + 1)) * 2 ^ (8 * (10 - idx)) :=
          Nat.mul_lt_mul_of_pos_right hdiv_lt (Nat.pow_pos (by decide))
      _ = 2 ^ (8 * (idx + 1) + 8 * (10 - idx)) := (Nat.pow_add _ _ _).symm
      _ = 2 ^ 88 := by congr 1; omega
  have hmul : p * 2 ^ 88 + 2 ^ 88 ≤ 2 ^ 248 := by
    calc p * 2 ^ 88 + 2 ^ 88 = (p + 1) * 2 ^ 88 := by rw [Nat.add_mul, Nat.one_mul]
      _ ≤ 2 ^ 160 * 2 ^ 88 := Nat.mul_le_mul_right _ hp
      _ = 2 ^ 248 := by decide
  have h248 : (2 : Nat) ^ 248 < 2 ^ 256 := by decide
  omega

private theorem loop3A_exec (oracle : DenoteOracle) (p a : Nat)
    (hp : p < 2 ^ 160) (ha : a < 2 ^ 256) :
    ∀ rem idx (st : DenoteState),
      idx + rem = 11 →
      lookupValue st.bindings "_verity_slice_tmp_4" = 192 →
      lookupValue st.bindings "_verity_slice_tmp_6" = 53 →
      lookupValue st.bindings "_verity_slice_tmp_7" = 224 →
      lookupValue st.bindings "_verity_slice_tmp_10" = 21 →
      Coherent st.world →
      st.world.memory 192 = Uint256.ofNat a →
      st.world.memory 224 =
        Uint256.ofNat (p * 2 ^ 88 + (a / 2 ^ (8 * (32 - idx))) * 2 ^ (8 * (11 - idx))) →
      st.world.memory 256 = Uint256.ofNat 0 →
      ∃ st' : DenoteState,
        execForEachLoop "_verity_slice_tmp_17"
          (fun ls => execStmtList oracle seasonPotFields ls leafForLoop3Body)
          st idx rem = .continue st' ∧
        lookupValue st'.bindings "_verity_slice_tmp_4" = 192 ∧
        lookupValue st'.bindings "_verity_slice_tmp_6" = 53 ∧
        lookupValue st'.bindings "_verity_slice_tmp_7" = 224 ∧
        lookupValue st'.bindings "_verity_slice_tmp_10" = 21 ∧
        Coherent st'.world ∧
        st'.world.memory 192 = Uint256.ofNat a ∧
        st'.world.memory 224 = Uint256.ofNat (p * 2 ^ 88 + a / 2 ^ 168) ∧
        st'.world.memory 256 = Uint256.ofNat 0 ∧
        PersistentStateEq st.world st'.world := by
  intro rem
  induction rem with
  | zero =>
    intro idx st hsum h4 h6 h7 h10 hcoh hm192 hm224 hm256
    have hidx : idx = 11 := by omega
    subst hidx
    refine ⟨st, rfl, h4, h6, h7, h10, hcoh, hm192, ?_, hm256, PersistentStateEq.refl _⟩
    simpa using hm224
  | succ r ih =>
    intro idx st hsum h4 h6 h7 h10 hcoh hm192 hm224 hm256
    have hidx : idx < 11 := by omega
    have hnorm_idx : wordNormalize idx = idx := wordNormalize_lt _ (by omega)
    have h192_val : (st.world.memory 192).val = a := by
      rw [hm192, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt ha]
    have hold_lt : p * 2 ^ 88 + (a / 2 ^ (8 * (32 - idx))) * 2 ^ (8 * (11 - idx)) < 2 ^ 256 := by
      have hdiv_lt : a / 2 ^ (8 * (32 - idx)) < 2 ^ (8 * idx) := by
        rw [Nat.div_lt_iff_lt_mul (Nat.pow_pos (by decide)), ← Nat.pow_add]
        have : 8 * idx + 8 * (32 - idx) = 256 := by omega
        rw [this]; exact ha
      have hterm_lt : (a / 2 ^ (8 * (32 - idx))) * 2 ^ (8 * (11 - idx)) < 2 ^ 88 := by
        calc (a / 2 ^ (8 * (32 - idx))) * 2 ^ (8 * (11 - idx))
            < 2 ^ (8 * idx) * 2 ^ (8 * (11 - idx)) :=
              Nat.mul_lt_mul_of_pos_right hdiv_lt (Nat.pow_pos (by decide))
          _ = 2 ^ (8 * idx + 8 * (11 - idx)) := (Nat.pow_add _ _ _).symm
          _ = 2 ^ 88 := by congr 1; omega
      have hmul : p * 2 ^ 88 + 2 ^ 88 ≤ 2 ^ 248 := by
        calc p * 2 ^ 88 + 2 ^ 88 = (p + 1) * 2 ^ 88 := by rw [Nat.add_mul, Nat.one_mul]
          _ ≤ 2 ^ 160 * 2 ^ 88 := Nat.mul_le_mul_right _ hp
          _ = 2 ^ 248 := by decide
      have h248 : (2 : Nat) ^ 248 < 2 ^ 256 := by decide
      omega
    have h224_val : (st.world.memory 224).val =
        p * 2 ^ 88 + (a / 2 ^ (8 * (32 - idx))) * 2 ^ (8 * (11 - idx)) := by
      rw [hm224, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt hold_lt]
    obtain ⟨harith, hnew_lt⟩ := loop3A_step_arith p a idx hp ha hidx
    have hq0 : (21 + idx) / 32 = 0 := by omega
    have hmod_eq : (21 + idx) % 32 = 21 + idx := Nat.mod_eq_of_lt (by omega)
    have h10e : 31 - (21 + idx) % 32 = 10 - idx := by rw [hmod_eq]; omega
    let ls0 : DenoteState := { st with bindings := bindValue st.bindings "_verity_slice_tmp_17" idx }
    have hb4 : lookupValue ls0.bindings "_verity_slice_tmp_4" = 192 := by
      rw [lookupValue_bindValue_ne _ _ _ _ (by decide)]; exact h4
    have hb7 : lookupValue ls0.bindings "_verity_slice_tmp_7" = 224 := by
      rw [lookupValue_bindValue_ne _ _ _ _ (by decide)]; exact h7
    have hb10 : lookupValue ls0.bindings "_verity_slice_tmp_10" = 21 := by
      rw [lookupValue_bindValue_ne _ _ _ _ (by decide)]; exact h10
    have hstep := byteCopyBody_step oracle ls0
      "_verity_slice_tmp_4" "_verity_slice_tmp_17" "_verity_slice_tmp_18" "_verity_slice_tmp_19"
      192 224 21 idx a (p * 2 ^ 88 + (a / 2 ^ (8 * (32 - idx))) * 2 ^ (8 * (11 - idx)))
      (by decide) (by decide) (by decide) (by omega) (by omega) (by rw [hq0]; decide)
      ha hold_lt (by rw [h10e, harith]; exact hnew_lt)
      (by decide) (by decide) (by decide) (by decide) (by decide) (by decide)
      hb4 hb7 hb10 (lookupValue_bindValue_same _ _ _) h192_val (by rw [hq0]; simpa using h224_val)
    simp only [hq0, Nat.zero_mul, Nat.add_zero, h10e, harith] at hstep
    unfold execForEachLoop
    dsimp only
    rw [hnorm_idx]
    have hstep' : execStmtList oracle seasonPotFields ls0 leafForLoop3Body =
        .continue { ls0 with
          bindings := bindValue (bindValue ls0.bindings "_verity_slice_tmp_18"
            ((a / 2 ^ (8 * (31 - idx))) % 256)) "_verity_slice_tmp_19" 224,
          world := st.world.writePhysicalMemoryValue 224
            (Uint256.ofNat (p * 2 ^ 88 + (a / 2 ^ (8 * (31 - idx))) * 2 ^ (8 * (10 - idx)))) } := hstep
    rw [show execStmtList oracle seasonPotFields
        { st with bindings := bindValue st.bindings "_verity_slice_tmp_17" idx } leafForLoop3Body =
        execStmtList oracle seasonPotFields ls0 leafForLoop3Body from rfl, hstep']
    let st1 : DenoteState := { ls0 with
      bindings := bindValue (bindValue ls0.bindings "_verity_slice_tmp_18"
        ((a / 2 ^ (8 * (31 - idx))) % 256)) "_verity_slice_tmp_19" 224,
      world := st.world.writePhysicalMemoryValue 224
        (Uint256.ofNat (p * 2 ^ 88 + (a / 2 ^ (8 * (31 - idx))) * 2 ^ (8 * (10 - idx)))) }
    have h1_4 : lookupValue st1.bindings "_verity_slice_tmp_4" = 192 := by
      simp only [st1,
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_19" ≠ "_verity_slice_tmp_4"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_18" ≠ "_verity_slice_tmp_4")]
      exact hb4
    have h1_6 : lookupValue st1.bindings "_verity_slice_tmp_6" = 53 := by
      simp only [st1, ls0,
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_19" ≠ "_verity_slice_tmp_6"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_18" ≠ "_verity_slice_tmp_6"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_17" ≠ "_verity_slice_tmp_6")]
      exact h6
    have h1_7 : lookupValue st1.bindings "_verity_slice_tmp_7" = 224 := by
      simp only [st1,
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_19" ≠ "_verity_slice_tmp_7"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_18" ≠ "_verity_slice_tmp_7")]
      exact hb7
    have h1_10 : lookupValue st1.bindings "_verity_slice_tmp_10" = 21 := by
      simp only [st1,
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_19" ≠ "_verity_slice_tmp_10"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_18" ≠ "_verity_slice_tmp_10")]
      exact hb10
    have hm192_1 : st1.world.memory 192 = Uint256.ofNat a := by
      rw [writePhysicalMemoryValue_outside _ 224 192 _ hcoh (Or.inl (by decide))]; exact hm192
    have hm256_1 : st1.world.memory 256 = Uint256.ofNat 0 := by
      rw [writePhysicalMemoryValue_outside _ 224 256 _ hcoh (Or.inr (by decide))]; exact hm256
    have hm224_1 : st1.world.memory 224 =
        Uint256.ofNat (p * 2 ^ 88 + (a / 2 ^ (8 * (32 - (idx + 1)))) * 2 ^ (8 * (11 - (idx + 1)))) := by
      have h31 : 32 - (idx + 1) = 31 - idx := by omega
      have h10' : 11 - (idx + 1) = 10 - idx := by omega
      rw [h31, h10']
      exact writePhysicalMemoryValue_at st.world 224 _
    obtain ⟨st', hrun, h4', h6', h7', h10', hcoh', hm192', hm224', hm256', hpers'⟩ :=
      ih (idx + 1) st1 (by omega) h1_4 h1_6 h1_7 h1_10
        (writePhysicalMemoryValue_coherent _ _ _) hm192_1 hm224_1 hm256_1
    exact ⟨st', hrun, h4', h6', h7', h10', hcoh', hm192', hm224', hm256',
      (writePhysicalMemoryValue_preserves_persistent _ _ _).trans hpers'⟩

private theorem loop3B_step_arith (a k : Nat) (hk : k < 21) :
    let lo := a % 2 ^ 168
    let oldVal := (lo / 2 ^ (8 * (21 - k))) * 2 ^ (8 * (32 - k))
    let byteVal := (a / 2 ^ (8 * (20 - k))) % 256
    oldVal + byteVal * 2 ^ (8 * (31 - k)) =
      (lo / 2 ^ (8 * (20 - k))) * 2 ^ (8 * (31 - k)) ∧
    (lo / 2 ^ (8 * (20 - k))) * 2 ^ (8 * (31 - k)) < 2 ^ 256 := by
  dsimp only
  let lo := a % 2 ^ 168
  have hlo : lo < 2 ^ 168 := Nat.mod_lt _ (by decide)
  have hbyte : (a / 2 ^ (8 * (20 - k))) % 256 = (lo / 2 ^ (8 * (20 - k))) % 256 :=
    (mod_pow_div_mod_256 a 168 (8 * (20 - k)) (by omega)).symm
  have hexp21 : 8 * (21 - k) = 8 * (20 - k) + 8 := by omega
  have hexp32 : 8 * (32 - k) = 8 + 8 * (31 - k) := by omega
  have h256 : (2 : Nat) ^ 8 = 256 := by decide
  have hold : (lo / 2 ^ (8 * (21 - k))) * 2 ^ (8 * (32 - k)) =
      ((lo / 2 ^ (8 * (20 - k))) / 256) * 256 * 2 ^ (8 * (31 - k)) := by
    rw [hexp21, hexp32, Nat.pow_add, Nat.pow_add, h256, ← Nat.div_div_eq_div_mul, Nat.mul_assoc]
  have hsum : (lo / 2 ^ (8 * (21 - k))) * 2 ^ (8 * (32 - k)) +
      (a / 2 ^ (8 * (20 - k))) % 256 * 2 ^ (8 * (31 - k)) =
      (lo / 2 ^ (8 * (20 - k))) * 2 ^ (8 * (31 - k)) := by
    rw [hold, hbyte, ← Nat.add_mul]
    congr 1
    have := Nat.div_add_mod (lo / 2 ^ (8 * (20 - k))) 256
    omega
  refine ⟨hsum, ?_⟩
  have hdiv_lt : lo / 2 ^ (8 * (20 - k)) < 2 ^ (8 * (k + 1)) := by
    rw [Nat.div_lt_iff_lt_mul (Nat.pow_pos (by decide)), ← Nat.pow_add]
    have h168e : 8 * (k + 1) + 8 * (20 - k) = 168 := by omega
    rw [h168e]; exact hlo
  calc (lo / 2 ^ (8 * (20 - k))) * 2 ^ (8 * (31 - k))
      < 2 ^ (8 * (k + 1)) * 2 ^ (8 * (31 - k)) :=
        Nat.mul_lt_mul_of_pos_right hdiv_lt (Nat.pow_pos (by decide))
    _ = 2 ^ (8 * (k + 1) + 8 * (31 - k)) := (Nat.pow_add _ _ _).symm
    _ = 2 ^ 256 := by congr 1; omega

private theorem loop3B_exec (oracle : DenoteOracle) (w224 : Uint256) (a : Nat)
    (ha : a < 2 ^ 256) :
    ∀ rem k (st : DenoteState),
      k + rem = 21 →
      lookupValue st.bindings "_verity_slice_tmp_4" = 192 →
      lookupValue st.bindings "_verity_slice_tmp_6" = 53 →
      lookupValue st.bindings "_verity_slice_tmp_7" = 224 →
      lookupValue st.bindings "_verity_slice_tmp_10" = 21 →
      Coherent st.world →
      st.world.memory 192 = Uint256.ofNat a →
      st.world.memory 224 = w224 →
      st.world.memory 256 =
        Uint256.ofNat (((a % 2 ^ 168) / 2 ^ (8 * (21 - k))) * 2 ^ (8 * (32 - k))) →
      ∃ st' : DenoteState,
        execForEachLoop "_verity_slice_tmp_17"
          (fun ls => execStmtList oracle seasonPotFields ls leafForLoop3Body)
          st (11 + k) rem = .continue st' ∧
        lookupValue st'.bindings "_verity_slice_tmp_6" = 53 ∧
        lookupValue st'.bindings "_verity_slice_tmp_7" = 224 ∧
        Coherent st'.world ∧
        st'.world.memory 224 = w224 ∧
        st'.world.memory 256 = Uint256.ofNat ((a % 2 ^ 168) * 2 ^ 88) ∧
        PersistentStateEq st.world st'.world := by
  intro rem
  induction rem with
  | zero =>
    intro k st hsum _ h6 h7 _ hcoh _ hm224 hm256
    have hk : k = 21 := by omega
    subst hk
    refine ⟨st, rfl, h6, h7, hcoh, hm224, ?_, PersistentStateEq.refl _⟩
    simpa using hm256
  | succ r ih =>
    intro k st hsum h4 h6 h7 h10 hcoh hm192 hm224 hm256
    have hk : k < 21 := by omega
    have hnorm_idx : wordNormalize (11 + k) = 11 + k := wordNormalize_lt _ (by omega)
    have h192_val : (st.world.memory 192).val = a := by
      rw [hm192, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt ha]
    have hold_lt : ((a % 2 ^ 168) / 2 ^ (8 * (21 - k))) * 2 ^ (8 * (32 - k)) < 2 ^ 256 := by
      have hlo : a % 2 ^ 168 < 2 ^ 168 := Nat.mod_lt _ (by decide)
      have hdiv_lt : (a % 2 ^ 168) / 2 ^ (8 * (21 - k)) < 2 ^ (8 * k) := by
        rw [Nat.div_lt_iff_lt_mul (Nat.pow_pos (by decide)), ← Nat.pow_add]
        have : 8 * k + 8 * (21 - k) = 168 := by omega
        rw [this]; exact hlo
      calc ((a % 2 ^ 168) / 2 ^ (8 * (21 - k))) * 2 ^ (8 * (32 - k))
          < 2 ^ (8 * k) * 2 ^ (8 * (32 - k)) :=
            Nat.mul_lt_mul_of_pos_right hdiv_lt (Nat.pow_pos (by decide))
        _ = 2 ^ (8 * k + 8 * (32 - k)) := (Nat.pow_add _ _ _).symm
        _ = 2 ^ 256 := by congr 1; omega
    have h256_val : (st.world.memory 256).val =
        ((a % 2 ^ 168) / 2 ^ (8 * (21 - k))) * 2 ^ (8 * (32 - k)) := by
      rw [hm256, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, Nat.mod_eq_of_lt hold_lt]
    obtain ⟨harith, hnew_lt⟩ := loop3B_step_arith a k hk
    have hq1 : (21 + (11 + k)) / 32 = 1 := by omega
    have hmod_eq : (21 + (11 + k)) % 32 = k := by omega
    have h20 : 31 - (11 + k) = 20 - k := by omega
    let ls0 : DenoteState := { st with bindings := bindValue st.bindings "_verity_slice_tmp_17" (11 + k) }
    have hb4 : lookupValue ls0.bindings "_verity_slice_tmp_4" = 192 := by
      rw [lookupValue_bindValue_ne _ _ _ _ (by decide)]; exact h4
    have hb7 : lookupValue ls0.bindings "_verity_slice_tmp_7" = 224 := by
      rw [lookupValue_bindValue_ne _ _ _ _ (by decide)]; exact h7
    have hb10 : lookupValue ls0.bindings "_verity_slice_tmp_10" = 21 := by
      rw [lookupValue_bindValue_ne _ _ _ _ (by decide)]; exact h10
    have hstep := byteCopyBody_step oracle ls0
      "_verity_slice_tmp_4" "_verity_slice_tmp_17" "_verity_slice_tmp_18" "_verity_slice_tmp_19"
      192 224 21 (11 + k) a (((a % 2 ^ 168) / 2 ^ (8 * (21 - k))) * 2 ^ (8 * (32 - k)))
      (by decide) (by decide) (by decide) (by omega) (by omega) (by rw [hq1]; decide)
      ha hold_lt (by rw [h20, hmod_eq, harith]; exact hnew_lt)
      (by decide) (by decide) (by decide) (by decide) (by decide) (by decide)
      hb4 hb7 hb10 (lookupValue_bindValue_same _ _ _) h192_val (by rw [hq1]; simpa using h256_val)
    simp only [hq1, Nat.one_mul, h20, hmod_eq, harith] at hstep
    unfold execForEachLoop
    dsimp only
    rw [hnorm_idx]
    have hstep' : execStmtList oracle seasonPotFields ls0 leafForLoop3Body =
        .continue { ls0 with
          bindings := bindValue (bindValue ls0.bindings "_verity_slice_tmp_18"
            ((a / 2 ^ (8 * (20 - k))) % 256)) "_verity_slice_tmp_19" 256,
          world := st.world.writePhysicalMemoryValue 256
            (Uint256.ofNat (((a % 2 ^ 168) / 2 ^ (8 * (20 - k))) * 2 ^ (8 * (31 - k)))) } := hstep
    rw [show execStmtList oracle seasonPotFields
        { st with bindings := bindValue st.bindings "_verity_slice_tmp_17" (11 + k) } leafForLoop3Body =
        execStmtList oracle seasonPotFields ls0 leafForLoop3Body from rfl, hstep']
    let st1 : DenoteState := { ls0 with
      bindings := bindValue (bindValue ls0.bindings "_verity_slice_tmp_18"
        ((a / 2 ^ (8 * (20 - k))) % 256)) "_verity_slice_tmp_19" 256,
      world := st.world.writePhysicalMemoryValue 256
        (Uint256.ofNat (((a % 2 ^ 168) / 2 ^ (8 * (20 - k))) * 2 ^ (8 * (31 - k)))) }
    have h1_4 : lookupValue st1.bindings "_verity_slice_tmp_4" = 192 := by
      simp only [st1,
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_19" ≠ "_verity_slice_tmp_4"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_18" ≠ "_verity_slice_tmp_4")]
      exact hb4
    have h1_6 : lookupValue st1.bindings "_verity_slice_tmp_6" = 53 := by
      simp only [st1, ls0,
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_19" ≠ "_verity_slice_tmp_6"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_18" ≠ "_verity_slice_tmp_6"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_17" ≠ "_verity_slice_tmp_6")]
      exact h6
    have h1_7 : lookupValue st1.bindings "_verity_slice_tmp_7" = 224 := by
      simp only [st1,
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_19" ≠ "_verity_slice_tmp_7"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_18" ≠ "_verity_slice_tmp_7")]
      exact hb7
    have h1_10 : lookupValue st1.bindings "_verity_slice_tmp_10" = 21 := by
      simp only [st1,
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_19" ≠ "_verity_slice_tmp_10"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_18" ≠ "_verity_slice_tmp_10")]
      exact hb10
    have hm192_1 : st1.world.memory 192 = Uint256.ofNat a := by
      rw [writePhysicalMemoryValue_outside _ 256 192 _ hcoh (Or.inl (by decide))]; exact hm192
    have hm224_1 : st1.world.memory 224 = w224 := by
      rw [writePhysicalMemoryValue_outside _ 256 224 _ hcoh (Or.inl (by decide))]; exact hm224
    have hm256_1 : st1.world.memory 256 =
        Uint256.ofNat (((a % 2 ^ 168) / 2 ^ (8 * (21 - (k + 1)))) * 2 ^ (8 * (32 - (k + 1)))) := by
      have h20' : 21 - (k + 1) = 20 - k := by omega
      have h31 : 32 - (k + 1) = 31 - k := by omega
      rw [h20', h31]
      exact writePhysicalMemoryValue_at st.world 256 _
    have hk_succ : 11 + k + 1 = 11 + (k + 1) := by omega
    rw [hk_succ]
    obtain ⟨st', hrun, h6', h7', hcoh', hm224', hm256', hpers'⟩ :=
      ih (k + 1) st1 (by omega) h1_4 h1_6 h1_7 h1_10
        (writePhysicalMemoryValue_coherent _ _ _) hm192_1 hm224_1 hm256_1
    exact ⟨st', hrun, h6', h7', hcoh', hm224', hm256',
      (writePhysicalMemoryValue_preserves_persistent _ _ _).trans hpers'⟩

/-- Modular 32-byte bump-allocator step helper (proves zero `panicCode 65`!). -/
private theorem leafFor_alloc32_step (oracle : DenoteOracle) (st : DenoteState)
    (ptrVar nextVar : String) (fmp : Nat) (valExpr : Expr) (val : Nat)
    (hfmp : fmp + 32 ≤ 18446744073709551615)
    (hne : nextVar ≠ ptrVar)
    (hm64 : (st.world.memory 64).val = fmp)
    (hval : evalExpr oracle seasonPotFields
      { st with
        bindings := bindValue (bindValue st.bindings ptrVar fmp) nextVar (fmp + 32),
        world := st.world.writePhysicalMemoryValue 64 (Uint256.ofNat (fmp + 32)) } valExpr = some val) :
    execStmtList oracle seasonPotFields st
      [.letVar ptrVar (.mload (.literal 64)),
       .letVar nextVar (.add (.localVar ptrVar) (.literal 32)),
       .ite (.le (.localVar nextVar) (.literal 18446744073709551615)) [] [.panicCode (.literal 65)],
       .ite (.ge (.localVar nextVar) (.localVar ptrVar)) [] [.panicCode (.literal 65)],
       .mstore (.literal 64) (.localVar nextVar),
       .mstore (.add (.localVar ptrVar) (.literal 0)) valExpr] =
    .continue { st with
      bindings := bindValue (bindValue st.bindings ptrVar fmp) nextVar (fmp + 32),
      world := (st.world.writePhysicalMemoryValue 64 (Uint256.ofNat (fmp + 32))).writePhysicalMemoryValue
        fmp (Uint256.ofNat val) } := by
  have hwn0 : wordNormalize 0 = 0 := by decide
  have hwn32 : wordNormalize 32 = 32 := by decide
  have hwn64 : wordNormalize 64 = 64 := by decide
  have hwnMax : wordNormalize 18446744073709551615 = 18446744073709551615 := by decide
  have hfmp_lt : fmp < 2 ^ 256 := by omega
  have hfmp32_lt : fmp + 32 < 2 ^ 256 := by omega
  have hle_ge : fmp ≤ fmp + 32 := by omega
  simp only [execStmtList, execStmt, evalExpr, bind, Option.bind, pure,
    hwn0, hwn32, hwn64, hwnMax, hm64,
    lookupValue_bindValue_same, lookupValue_bindValue_ne _ _ _ _ hne,
    u256_add_val fmp 32 hfmp_lt (by decide) hfmp32_lt,
    u256_add_val fmp 0 hfmp_lt (by decide) (by omega), Nat.add_zero,
    hfmp, hle_ge, decide_true, boolWord, bne_one_zero, ↓reduceIte, hval]

/-- Modular 64-byte output-buffer allocation + zeroing step (`fnLeafFor.body` stmts 20..27). -/
private theorem leafFor_alloc53_zero_step (oracle : DenoteOracle) (st : DenoteState)
    (hm64 : (st.world.memory 64).val = 224) :
    execStmtList oracle seasonPotFields st
      [.letVar "_verity_slice_tmp_6" (.add (.add (.add (.literal 0) (.literal 1)) (.literal 20)) (.literal 32)),
       .letVar "_verity_slice_tmp_7" (.mload (.literal 64)),
       .letVar "_verity_slice_tmp_8" (.add (.localVar "_verity_slice_tmp_7") (.mul (.div (.add (.localVar "_verity_slice_tmp_6") (.literal 31)) (.literal 32)) (.literal 32))),
       .ite (.le (.localVar "_verity_slice_tmp_8") (.literal 18446744073709551615)) [] [.panicCode (.literal 65)],
       .ite (.ge (.localVar "_verity_slice_tmp_8") (.localVar "_verity_slice_tmp_7")) [] [.panicCode (.literal 65)],
       .mstore (.literal 64) (.localVar "_verity_slice_tmp_8"),
       .forEach "_verity_slice_tmp_9" (.div (.add (.localVar "_verity_slice_tmp_6") (.literal 31)) (.literal 32)) [.mstore (.add (.localVar "_verity_slice_tmp_7") (.mul (.localVar "_verity_slice_tmp_9") (.literal 32))) (.literal 0)],
       .letVar "_verity_slice_tmp_10" (.literal 0)] =
    .continue { st with
      bindings := bindValue (bindValue (bindValue (bindValue (bindValue st.bindings
        "_verity_slice_tmp_6" 53) "_verity_slice_tmp_7" 224) "_verity_slice_tmp_8" 288)
        "_verity_slice_tmp_9" 1) "_verity_slice_tmp_10" 0,
      world := ((st.world.writePhysicalMemoryValue 64 (Uint256.ofNat 288)).writePhysicalMemoryValue
        224 (Uint256.ofNat 0)).writePhysicalMemoryValue 256 (Uint256.ofNat 0) } := by
  have hwn0 : wordNormalize 0 = 0 := by decide
  have hwn1 : wordNormalize 1 = 1 := by decide
  have hwn20 : wordNormalize 20 = 20 := by decide
  have hwn31 : wordNormalize 31 = 31 := by decide
  have hwn32 : wordNormalize 32 = 32 := by decide
  have hwn64 : wordNormalize 64 = 64 := by decide
  have hwnMax : wordNormalize 18446744073709551615 = 18446744073709551615 := by decide
  have ha1 : ((Uint256.ofNat 0) + (Uint256.ofNat 1)).val = 1 := by decide
  have ha21 : ((Uint256.ofNat 1) + (Uint256.ofNat 20)).val = 21 := by decide
  have ha53 : ((Uint256.ofNat 21) + (Uint256.ofNat 32)).val = 53 := by decide
  have ha84 : ((Uint256.ofNat 53) + (Uint256.ofNat 31)).val = 84 := by decide
  have hd2 : ((Uint256.ofNat 84) / (Uint256.ofNat 32)).val = 2 := by decide
  have hm64' : ((Uint256.ofNat 2) * (Uint256.ofNat 32)).val = 64 := by decide
  have ha288 : ((Uint256.ofNat 224) + (Uint256.ofNat 64)).val = 288 := by decide
  have hm0 : ((Uint256.ofNat 0) * (Uint256.ofNat 32)).val = 0 := by decide
  have ha224 : ((Uint256.ofNat 224) + (Uint256.ofNat 0)).val = 224 := by decide
  have hm32 : ((Uint256.ofNat 1) * (Uint256.ofNat 32)).val = 32 := by decide
  have ha256 : ((Uint256.ofNat 224) + (Uint256.ofNat 32)).val = 256 := by decide
  have hle1 : (288 : Nat) ≤ 18446744073709551615 := by decide
  have hge1 : (224 : Nat) ≤ 288 := by decide
  have hbv9 : ∀ e : Env, bindValue (bindValue e "_verity_slice_tmp_9" 0) "_verity_slice_tmp_9" 0 =
      bindValue e "_verity_slice_tmp_9" 0 := by
    intro e; simp [bindValue]
  have hbv9' : ∀ e : Env, bindValue (bindValue e "_verity_slice_tmp_9" 0) "_verity_slice_tmp_9" 1 =
      bindValue e "_verity_slice_tmp_9" 1 := by
    intro e; simp [bindValue]
  simp only [execStmtList, execStmt, execForEachLoop, evalExpr, bind, Option.bind, pure,
    hwn0, hwn1, hwn20, hwn31, hwn32, hwn64, hwnMax, hm64,
    lookupValue_bindValue_same,
    lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_7" ≠ "_verity_slice_tmp_6"),
    lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_8" ≠ "_verity_slice_tmp_7"),
    lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_8" ≠ "_verity_slice_tmp_6"),
    lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_9" ≠ "_verity_slice_tmp_7"),
    ha1, ha21, ha53, ha84, hd2, hm64', ha288, hm0, ha224, hm32, ha256,
    hle1, hge1, decide_true, boolWord, bne_one_zero, ↓reduceIte, hbv9, hbv9']

/-- Modular Loop 1 + cursor increment step (`fnLeafFor.body` stmts 28..29): copies the
    1-byte domain tag `0x00` from `m[128]` into `m[224]` and sets `tmp_10 := 1`. -/
private theorem leafFor_loop1_step (oracle : DenoteOracle) (st : DenoteState)
    (hcoh : Coherent st.world)
    (hb0 : lookupValue st.bindings "_verity_slice_tmp_0" = 128)
    (hb2 : lookupValue st.bindings "_verity_slice_tmp_2" = 160)
    (hb4 : lookupValue st.bindings "_verity_slice_tmp_4" = 192)
    (hb6 : lookupValue st.bindings "_verity_slice_tmp_6" = 53)
    (hb7 : lookupValue st.bindings "_verity_slice_tmp_7" = 224)
    (hb10 : lookupValue st.bindings "_verity_slice_tmp_10" = 0)
    (hm128 : (st.world.memory 128).val = 0)
    (hm160 : st.world.memory 160 = w160)
    (hm192 : st.world.memory 192 = w192)
    (hm224 : (st.world.memory 224).val = 0)
    (hm256 : st.world.memory 256 = Uint256.ofNat 0) :
    ∃ st' : DenoteState,
      execStmtList oracle seasonPotFields st
        [.forEach "_verity_slice_tmp_11" (.literal 1) leafForLoop1Body,
         .assignVar "_verity_slice_tmp_10" (.add (.localVar "_verity_slice_tmp_10") (.literal 1))] =
        .continue st' ∧
      lookupValue st'.bindings "_verity_slice_tmp_2" = 160 ∧
      lookupValue st'.bindings "_verity_slice_tmp_4" = 192 ∧
      lookupValue st'.bindings "_verity_slice_tmp_6" = 53 ∧
      lookupValue st'.bindings "_verity_slice_tmp_7" = 224 ∧
      lookupValue st'.bindings "_verity_slice_tmp_10" = 1 ∧
      Coherent st'.world ∧
      st'.world.memory 160 = w160 ∧
      st'.world.memory 192 = w192 ∧
      st'.world.memory 224 = Uint256.ofNat 0 ∧
      st'.world.memory 256 = Uint256.ofNat 0 ∧
      PersistentStateEq st.world st'.world := by
  have hwn0 : wordNormalize 0 = 0 := by decide
  have hwn1 : wordNormalize 1 = 1 := by decide
  let s_l1 : DenoteState := { st with bindings := bindValue st.bindings "_verity_slice_tmp_11" 0 }
  have hbody := byteCopyBody_step oracle s_l1
    "_verity_slice_tmp_0" "_verity_slice_tmp_11" "_verity_slice_tmp_12" "_verity_slice_tmp_13"
    128 224 0 0 0 0 (by decide) (by decide) (by decide) (by decide) (by decide) (by decide)
    (by decide) (by decide) (by decide)
    (by decide) (by decide) (by decide) (by decide) (by decide) (by decide)
    (by rw [lookupValue_bindValue_ne _ _ _ _ (by decide)]; exact hb0)
    (by rw [lookupValue_bindValue_ne _ _ _ _ (by decide)]; exact hb7)
    (by rw [lookupValue_bindValue_ne _ _ _ _ (by decide)]; exact hb10)
    (lookupValue_bindValue_same _ _ _) hm128 hm224
  have hzero : 0 + 0 / 2 ^ (8 * (31 - 0)) % 256 * 2 ^ (8 * (31 - (0 + 0) % 32)) = 0 := by decide
  simp only [hzero, Nat.add_zero, Nat.zero_div, Nat.zero_mul] at hbody
  have hbody' : execStmtList oracle seasonPotFields s_l1 leafForLoop1Body =
      .continue { s_l1 with
        bindings := bindValue (bindValue s_l1.bindings "_verity_slice_tmp_12" 0) "_verity_slice_tmp_13" 224,
        world := st.world.writePhysicalMemoryValue 224 (Uint256.ofNat 0) } := by
    simpa only [leafForLoop1Body, show (0 : Nat) % 256 = 0 by decide] using hbody
  have hbv11 : bindValue (bindValue st.bindings "_verity_slice_tmp_11" 0) "_verity_slice_tmp_11" 0 =
      bindValue st.bindings "_verity_slice_tmp_11" 0 := by
    simp [bindValue]
  let env' : Env := bindValue (bindValue (bindValue (bindValue st.bindings
    "_verity_slice_tmp_11" 0) "_verity_slice_tmp_12" 0) "_verity_slice_tmp_13" 224)
    "_verity_slice_tmp_10" 1
  let w' := st.world.writePhysicalMemoryValue 224 (Uint256.ofNat 0)
  refine ⟨{ st with bindings := env', world := w' }, ?_, ?_, ?_, ?_, ?_, ?_,
    writePhysicalMemoryValue_coherent _ _ _,
    ?_, ?_, writePhysicalMemoryValue_at _ 224 _, ?_,
    writePhysicalMemoryValue_preserves_persistent _ _ _⟩
  · simp only [execStmtList, execStmt, execForEachLoop, evalExpr, bind, Option.bind, pure, hwn0, hwn1]
    rw [hbv11, show execStmtList oracle seasonPotFields
        { st with bindings := bindValue st.bindings "_verity_slice_tmp_11" 0 } leafForLoop1Body =
        execStmtList oracle seasonPotFields s_l1 leafForLoop1Body from rfl, hbody']
    dsimp only [execForEachLoop, execStmtList, execStmt, evalExpr, bind, Option.bind, pure]
    simp only [s_l1,
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_13" ≠ "_verity_slice_tmp_10"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_12" ≠ "_verity_slice_tmp_10"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_11" ≠ "_verity_slice_tmp_10"),
      hb10, u256_add_val 0 1 (by decide) (by decide) (by decide), Nat.zero_add]
    rfl
  · simp only [env',
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_10" ≠ "_verity_slice_tmp_2"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_13" ≠ "_verity_slice_tmp_2"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_12" ≠ "_verity_slice_tmp_2"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_11" ≠ "_verity_slice_tmp_2"),
      hb2]
  · simp only [env',
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_10" ≠ "_verity_slice_tmp_4"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_13" ≠ "_verity_slice_tmp_4"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_12" ≠ "_verity_slice_tmp_4"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_11" ≠ "_verity_slice_tmp_4"),
      hb4]
  · simp only [env',
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_10" ≠ "_verity_slice_tmp_6"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_13" ≠ "_verity_slice_tmp_6"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_12" ≠ "_verity_slice_tmp_6"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_11" ≠ "_verity_slice_tmp_6"),
      hb6]
  · simp only [env',
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_10" ≠ "_verity_slice_tmp_7"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_13" ≠ "_verity_slice_tmp_7"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_12" ≠ "_verity_slice_tmp_7"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_11" ≠ "_verity_slice_tmp_7"),
      hb7]
  · exact lookupValue_bindValue_same _ _ _
  · rw [writePhysicalMemoryValue_outside _ 224 160 _ hcoh (Or.inl (by decide))]; exact hm160
  · rw [writePhysicalMemoryValue_outside _ 224 192 _ hcoh (Or.inl (by decide))]; exact hm192
  · rw [writePhysicalMemoryValue_outside _ 224 256 _ hcoh (Or.inr (by decide))]; exact hm256

private theorem leafFor_body_take30_split :
    fnLeafFor.body.take 30 =
      fnLeafFor.body.take 2 ++ (fnLeafFor.body.drop 2).take 6 ++
      (fnLeafFor.body.drop 8).take 6 ++ (fnLeafFor.body.drop 14).take 6 ++
      (fnLeafFor.body.drop 20).take 8 ++ (fnLeafFor.body.drop 28).take 2 := rfl

private theorem leafFor_body_drop30 :
    fnLeafFor.body.drop 30 =
      [.forEach "_verity_slice_tmp_14" (.literal 20) leafForLoop2Body,
       .assignVar "_verity_slice_tmp_10" (.add (.localVar "_verity_slice_tmp_10") (.literal 20)),
       .forEach "_verity_slice_tmp_17" (.literal 32) leafForLoop3Body,
       .assignVar "_verity_slice_tmp_10" (.add (.localVar "_verity_slice_tmp_10") (.literal 32)),
       .letVar "_verity_slice_tmp_20" (.keccak256 (.localVar "_verity_slice_tmp_7") (.localVar "_verity_slice_tmp_6")),
       .returnValues [(.localVar "_verity_slice_tmp_20")]] := rfl

private theorem leafFor_body_take2 :
    fnLeafFor.body.take 2 =
      [.mstore (.literal 64) (.literal 128),
       .ite (.lt (.calldataload (.literal 4)) (.literal 1461501637330902918203684832716283019655932542976)) [] [.revertEmpty]] := rfl

private theorem leafFor_body_drop20_take8 :
    (fnLeafFor.body.drop 20).take 8 =
      [.letVar "_verity_slice_tmp_6" (.add (.add (.add (.literal 0) (.literal 1)) (.literal 20)) (.literal 32)),
       .letVar "_verity_slice_tmp_7" (.mload (.literal 64)),
       .letVar "_verity_slice_tmp_8" (.add (.localVar "_verity_slice_tmp_7") (.mul (.div (.add (.localVar "_verity_slice_tmp_6") (.literal 31)) (.literal 32)) (.literal 32))),
       .ite (.le (.localVar "_verity_slice_tmp_8") (.literal 18446744073709551615)) [] [.panicCode (.literal 65)],
       .ite (.ge (.localVar "_verity_slice_tmp_8") (.localVar "_verity_slice_tmp_7")) [] [.panicCode (.literal 65)],
       .mstore (.literal 64) (.localVar "_verity_slice_tmp_8"),
       .forEach "_verity_slice_tmp_9" (.div (.add (.localVar "_verity_slice_tmp_6") (.literal 31)) (.literal 32)) [.mstore (.add (.localVar "_verity_slice_tmp_7") (.mul (.localVar "_verity_slice_tmp_9") (.literal 32))) (.literal 0)],
       .letVar "_verity_slice_tmp_10" (.literal 0)] := rfl

private theorem leafFor_body_drop28_take2 :
    (fnLeafFor.body.drop 28).take 2 =
      [.forEach "_verity_slice_tmp_11" (.literal 1) leafForLoop1Body,
       .assignVar "_verity_slice_tmp_10" (.add (.localVar "_verity_slice_tmp_10") (.literal 1))] := rfl

/-- Modular prefix theorem for `fnLeafFor.body.take 30`: proves zero `panicCode 65`
    across all 4 memory allocations, zeroing loop, and Loop 1 (`0x00` domain tag). -/
private theorem leafFor_prefix_exec (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    (byteCalls : ByteCallEnvironment) (immutables : String → Uint256)
    (hclean : calldataloadWord before.selector before.calldata 4 < 2 ^ 160) :
    let w0 := beginTransaction before
    let s0 : DenoteState :=
      { world := w0, bindings := bindings, errors := seasonPotModel.errors,
        immutable := immutables, selector := w0.selector,
        byteCallAdversary := byteCalls.adversary, byteCallGas := byteCalls.gas,
        selfDelegate := byteCalls.selfDelegate }
    let p := lookupValue bindings "player" % 2 ^ 160
    let a := lookupValue bindings "amount" % 2 ^ 256
    ∃ sAfterL1 : DenoteState,
      execStmtList oracle seasonPotFields s0 (fnLeafFor.body.take 30) = .continue sAfterL1 ∧
      lookupValue sAfterL1.bindings "_verity_slice_tmp_2" = 160 ∧
      lookupValue sAfterL1.bindings "_verity_slice_tmp_4" = 192 ∧
      lookupValue sAfterL1.bindings "_verity_slice_tmp_6" = 53 ∧
      lookupValue sAfterL1.bindings "_verity_slice_tmp_7" = 224 ∧
      lookupValue sAfterL1.bindings "_verity_slice_tmp_10" = 1 ∧
      Coherent sAfterL1.world ∧
      sAfterL1.world.memory 160 = Uint256.ofNat (p * 2 ^ 96) ∧
      sAfterL1.world.memory 192 = Uint256.ofNat a ∧
      sAfterL1.world.memory 224 = Uint256.ofNat 0 ∧
      sAfterL1.world.memory 256 = Uint256.ofNat 0 ∧
      PersistentStateEq w0 sAfterL1.world := by
  dsimp only
  let player := lookupValue bindings "player"
  let amount := lookupValue bindings "amount"
  let p := player % 2 ^ 160
  let a := amount % 2 ^ 256
  have hp : p < 2 ^ 160 := Nat.mod_lt _ (by decide)
  have ha : a < 2 ^ 256 := Nat.mod_lt _ (by decide)
  have hp96_lt : p * 2 ^ 96 < 2 ^ 256 := by
    calc p * 2 ^ 96 < 2 ^ 160 * 2 ^ 96 := Nat.mul_lt_mul_of_pos_right hp (by decide)
      _ = 2 ^ 256 := by decide
  have hplayer_expr :
      ((Uint256.ofNat (Uint256.and (Uint256.ofNat player)
        (Uint256.ofNat 1461501637330902918203684832716283019655932542975)).val) *
       (Uint256.ofNat 79228162514264337593543950336)).val = p * 2 ^ 96 := by
    change (Uint256.mul _ _).val = p * 2 ^ 96
    have hand : (Uint256.and (Uint256.ofNat player)
        (Uint256.ofNat 1461501637330902918203684832716283019655932542975)).val = p := by
      simp only [Uint256.and, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
      rw [Nat.mod_eq_of_lt (show 1461501637330902918203684832716283019655932542975 < 2 ^ 256 by decide),
          show (1461501637330902918203684832716283019655932542975 : Nat) = 2 ^ 160 - 1 by decide,
          nat_land_two_pow_sub_one]
      have hmod160 : (player % 2 ^ 256) % 2 ^ 160 = player % 2 ^ 160 := by
        rw [Nat.mod_mod_of_dvd _ (by decide : 2 ^ 160 ∣ 2 ^ 256)]
      rw [hmod160, Nat.mod_eq_of_lt (Nat.lt_trans hp (by decide : 2 ^ 160 < 2 ^ 256))]
    rw [hand]
    simp only [Uint256.mul, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS]
    rw [Nat.mod_eq_of_lt (Nat.lt_trans hp (by decide : 2 ^ 160 < 2 ^ 256)),
        Nat.mod_eq_of_lt (show 79228162514264337593543950336 < 2 ^ 256 by decide),
        show (79228162514264337593543950336 : Nat) = 2 ^ 96 by decide,
        Nat.mod_eq_of_lt hp96_lt]
  have hamount_expr : ((Uint256.ofNat amount) * (Uint256.ofNat 1)).val = a := by
    change (Uint256.mul _ _).val = a
    simp [Uint256.mul, Uint256.val_ofNat, Uint256.modulus, UINT256_MODULUS, a,
      Nat.mod_eq_of_lt ha]
  let w0 := beginTransaction before
  let s0 : DenoteState :=
    { world := w0, bindings := bindings, errors := seasonPotModel.errors,
      immutable := immutables, selector := w0.selector,
      byteCallAdversary := byteCalls.adversary, byteCallGas := byteCalls.gas,
      selfDelegate := byteCalls.selfDelegate }
  let w1 := w0.writePhysicalMemoryValue 64 (Uint256.ofNat 128)
  let w2 := w1.writePhysicalMemoryValue 64 (Uint256.ofNat 160)
  let w3 := w2.writePhysicalMemoryValue 128 (Uint256.ofNat 0)
  let w4 := w3.writePhysicalMemoryValue 64 (Uint256.ofNat 192)
  let w5 := w4.writePhysicalMemoryValue 160 (Uint256.ofNat (p * 2 ^ 96))
  let w6 := w5.writePhysicalMemoryValue 64 (Uint256.ofNat 224)
  let w7 := w6.writePhysicalMemoryValue 192 (Uint256.ofNat a)
  let w8 := w7.writePhysicalMemoryValue 64 (Uint256.ofNat 288)
  let w9 := w8.writePhysicalMemoryValue 224 (Uint256.ofNat 0)
  let w10 := w9.writePhysicalMemoryValue 256 (Uint256.ofNat 0)
  have hcoh2 : Coherent w2 := writePhysicalMemoryValue_coherent _ _ _
  have hcoh3 : Coherent w3 := writePhysicalMemoryValue_coherent _ _ _
  have hcoh4 : Coherent w4 := writePhysicalMemoryValue_coherent _ _ _
  have hcoh5 : Coherent w5 := writePhysicalMemoryValue_coherent _ _ _
  have hcoh6 : Coherent w6 := writePhysicalMemoryValue_coherent _ _ _
  have hcoh7 : Coherent w7 := writePhysicalMemoryValue_coherent _ _ _
  have hcoh8 : Coherent w8 := writePhysicalMemoryValue_coherent _ _ _
  have hcoh9 : Coherent w9 := writePhysicalMemoryValue_coherent _ _ _
  have hcoh10 : Coherent w10 := writePhysicalMemoryValue_coherent _ _ _
  have hm_w1_64 : (w1.memory 64).val = 128 := by rw [writePhysicalMemoryValue_at]; decide
  have hm_w3_64 : (w3.memory 64).val = 160 := by
    rw [writePhysicalMemoryValue_outside _ 128 64 _ hcoh2 (Or.inl (by decide)),
        writePhysicalMemoryValue_at]; decide
  have hm_w5_64 : (w5.memory 64).val = 192 := by
    rw [writePhysicalMemoryValue_outside _ 160 64 _ hcoh4 (Or.inl (by decide)),
        writePhysicalMemoryValue_at]; decide
  have hm_w7_64 : (w7.memory 64).val = 224 := by
    rw [writePhysicalMemoryValue_outside _ 192 64 _ hcoh6 (Or.inl (by decide)),
        writePhysicalMemoryValue_at]; decide
  have hm_w10_128 : (w10.memory 128).val = 0 := by
    rw [writePhysicalMemoryValue_outside _ 256 128 _ hcoh9 (Or.inl (by decide)),
        writePhysicalMemoryValue_outside _ 224 128 _ hcoh8 (Or.inl (by decide)),
        writePhysicalMemoryValue_outside _ 64 128 _ hcoh7 (Or.inr (by decide)),
        writePhysicalMemoryValue_outside _ 192 128 _ hcoh6 (Or.inl (by decide)),
        writePhysicalMemoryValue_outside _ 64 128 _ hcoh5 (Or.inr (by decide)),
        writePhysicalMemoryValue_outside _ 160 128 _ hcoh4 (Or.inl (by decide)),
        writePhysicalMemoryValue_outside _ 64 128 _ hcoh3 (Or.inr (by decide)),
        writePhysicalMemoryValue_at]; decide
  have hm_w10_160 : w10.memory 160 = Uint256.ofNat (p * 2 ^ 96) := by
    rw [writePhysicalMemoryValue_outside _ 256 160 _ hcoh9 (Or.inl (by decide)),
        writePhysicalMemoryValue_outside _ 224 160 _ hcoh8 (Or.inl (by decide)),
        writePhysicalMemoryValue_outside _ 64 160 _ hcoh7 (Or.inr (by decide)),
        writePhysicalMemoryValue_outside _ 192 160 _ hcoh6 (Or.inl (by decide)),
        writePhysicalMemoryValue_outside _ 64 160 _ hcoh5 (Or.inr (by decide))]
    exact writePhysicalMemoryValue_at _ 160 _
  have hm_w10_192 : w10.memory 192 = Uint256.ofNat a := by
    rw [writePhysicalMemoryValue_outside _ 256 192 _ hcoh9 (Or.inl (by decide)),
        writePhysicalMemoryValue_outside _ 224 192 _ hcoh8 (Or.inl (by decide)),
        writePhysicalMemoryValue_outside _ 64 192 _ hcoh7 (Or.inr (by decide))]
    exact writePhysicalMemoryValue_at _ 192 _
  have hm_w10_224 : (w10.memory 224).val = 0 := by
    rw [writePhysicalMemoryValue_outside _ 256 224 _ hcoh9 (Or.inl (by decide)),
        writePhysicalMemoryValue_at]; decide
  have hm_w10_256 : w10.memory 256 = Uint256.ofNat 0 := writePhysicalMemoryValue_at _ 256 _
  have hpers_w10 : PersistentStateEq w0 w10 :=
    (writePhysicalMemoryValue_preserves_persistent _ _ _).trans <|
    (writePhysicalMemoryValue_preserves_persistent _ _ _).trans <|
    (writePhysicalMemoryValue_preserves_persistent _ _ _).trans <|
    (writePhysicalMemoryValue_preserves_persistent _ _ _).trans <|
    (writePhysicalMemoryValue_preserves_persistent _ _ _).trans <|
    (writePhysicalMemoryValue_preserves_persistent _ _ _).trans <|
    (writePhysicalMemoryValue_preserves_persistent _ _ _).trans <|
    (writePhysicalMemoryValue_preserves_persistent _ _ _).trans <|
    (writePhysicalMemoryValue_preserves_persistent _ _ _).trans <|
    writePhysicalMemoryValue_preserves_persistent _ _ _
  -- Step 1 (stmts 0..1)
  let s1 : DenoteState := { s0 with world := w1 }
  have hstep1 : execStmtList oracle seasonPotFields s0 (fnLeafFor.body.take 2) = .continue s1 := by
    have hlt_clean : calldataloadWord before.selector before.calldata 4 <
        1461501637330902918203684832716283019655932542976 := hclean
    have hwn4 : wordNormalize 4 = 4 := by decide
    have hwn64 : wordNormalize 64 = 64 := by decide
    have hwn128 : wordNormalize 128 = 128 := by decide
    have hwnA : wordNormalize 1461501637330902918203684832716283019655932542976 =
        1461501637330902918203684832716283019655932542976 := by decide
    have hcd1 : (w0.writePhysicalMemoryValue 64 (Uint256.ofNat 128)).calldata = before.calldata := rfl
    have hsel0 : w0.selector = before.selector := rfl
    rw [leafFor_body_take2]
    simp only [execStmtList, execStmt, evalExpr, bind, Option.bind, pure,
      s0, s1, hwn4, hwn64, hwn128, hwnA, hsel0, hcd1, hlt_clean, decide_true, boolWord,
      bne_one_zero, ↓reduceIte]
    rfl
  -- Step 2 (stmts 2..7)
  let env2 : Env := bindValue (bindValue bindings "_verity_slice_tmp_0" 128) "_verity_slice_tmp_1" 160
  let s2 : DenoteState := { s1 with bindings := env2, world := w3 }
  have hstep2 : execStmtList oracle seasonPotFields s1 ((fnLeafFor.body.drop 2).take 6) = .continue s2 :=
    leafFor_alloc32_step oracle s1 "_verity_slice_tmp_0" "_verity_slice_tmp_1" 128 (.literal 0) 0
      (by decide) (by decide) hm_w1_64 (by simp [evalExpr, wordNormalize])
  -- Step 3 (stmts 8..13)
  let env3 : Env := bindValue (bindValue env2 "_verity_slice_tmp_2" 160) "_verity_slice_tmp_3" 192
  let s3 : DenoteState := { s2 with bindings := env3, world := w5 }
  have hstep3 : execStmtList oracle seasonPotFields s2 ((fnLeafFor.body.drop 8).take 6) = .continue s3 := by
    have hlp : lookupValue env3 "player" = player := by
      simp only [env3, env2,
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_3" ≠ "player"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_2" ≠ "player"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_1" ≠ "player"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_0" ≠ "player")]
      rfl
    have hev : evalExpr oracle seasonPotFields { s2 with bindings := env3, world := w4 }
        (.mul (.bitAnd (.param "player") (.literal 1461501637330902918203684832716283019655932542975))
              (.literal 79228162514264337593543950336)) = some (p * 2 ^ 96) := by
      have hwnM : wordNormalize 1461501637330902918203684832716283019655932542975 =
          1461501637330902918203684832716283019655932542975 := by decide
      have hwn96 : wordNormalize 79228162514264337593543950336 =
          79228162514264337593543950336 := by decide
      simp only [evalExpr, bind, Option.bind, pure, hlp, hwnM, hwn96]
      exact congrArg some hplayer_expr
    exact leafFor_alloc32_step oracle s2 "_verity_slice_tmp_2" "_verity_slice_tmp_3" 160 _ (p * 2 ^ 96)
      (by decide) (by decide) hm_w3_64 hev
  -- Step 4 (stmts 14..19)
  let env4 : Env := bindValue (bindValue env3 "_verity_slice_tmp_4" 192) "_verity_slice_tmp_5" 224
  let s4 : DenoteState := { s3 with bindings := env4, world := w7 }
  have hstep4 : execStmtList oracle seasonPotFields s3 ((fnLeafFor.body.drop 14).take 6) = .continue s4 := by
    have hla : lookupValue env4 "amount" = amount := by
      simp only [env4, env3, env2,
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_5" ≠ "amount"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_4" ≠ "amount"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_3" ≠ "amount"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_2" ≠ "amount"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_1" ≠ "amount"),
        lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_0" ≠ "amount")]
      rfl
    have hev : evalExpr oracle seasonPotFields { s3 with bindings := env4, world := w6 }
        (.mul (.param "amount") (.literal 1)) = some a := by
      have hwn1 : wordNormalize 1 = 1 := by decide
      simp only [evalExpr, bind, Option.bind, pure, hla, hwn1]
      exact congrArg some hamount_expr
    exact leafFor_alloc32_step oracle s3 "_verity_slice_tmp_4" "_verity_slice_tmp_5" 192 _ a
      (by decide) (by decide) hm_w5_64 hev
  -- Step 5 (stmts 20..27)
  let env5 : Env :=
    bindValue (bindValue (bindValue (bindValue (bindValue env4
      "_verity_slice_tmp_6" 53) "_verity_slice_tmp_7" 224) "_verity_slice_tmp_8" 288)
      "_verity_slice_tmp_9" 1) "_verity_slice_tmp_10" 0
  let s5 : DenoteState := { s4 with bindings := env5, world := w10 }
  have hstep5 : execStmtList oracle seasonPotFields s4 ((fnLeafFor.body.drop 20).take 8) = .continue s5 := by
    rw [leafFor_body_drop20_take8]
    exact leafFor_alloc53_zero_step oracle s4 hm_w7_64
  -- Step 6 (stmts 28..29) via `leafFor_loop1_step`
  have hb0_5 : lookupValue env5 "_verity_slice_tmp_0" = 128 := by
    simp only [env5, env4, env3, env2,
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_10" ≠ "_verity_slice_tmp_0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_9" ≠ "_verity_slice_tmp_0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_8" ≠ "_verity_slice_tmp_0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_7" ≠ "_verity_slice_tmp_0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_6" ≠ "_verity_slice_tmp_0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_5" ≠ "_verity_slice_tmp_0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_4" ≠ "_verity_slice_tmp_0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_3" ≠ "_verity_slice_tmp_0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_2" ≠ "_verity_slice_tmp_0"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_1" ≠ "_verity_slice_tmp_0"),
      lookupValue_bindValue_same]
  have hb2_5 : lookupValue env5 "_verity_slice_tmp_2" = 160 := by
    simp only [env5, env4, env3,
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_10" ≠ "_verity_slice_tmp_2"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_9" ≠ "_verity_slice_tmp_2"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_8" ≠ "_verity_slice_tmp_2"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_7" ≠ "_verity_slice_tmp_2"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_6" ≠ "_verity_slice_tmp_2"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_5" ≠ "_verity_slice_tmp_2"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_4" ≠ "_verity_slice_tmp_2"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_3" ≠ "_verity_slice_tmp_2"),
      lookupValue_bindValue_same]
  have hb4_5 : lookupValue env5 "_verity_slice_tmp_4" = 192 := by
    simp only [env5, env4,
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_10" ≠ "_verity_slice_tmp_4"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_9" ≠ "_verity_slice_tmp_4"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_8" ≠ "_verity_slice_tmp_4"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_7" ≠ "_verity_slice_tmp_4"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_6" ≠ "_verity_slice_tmp_4"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_5" ≠ "_verity_slice_tmp_4"),
      lookupValue_bindValue_same]
  have hb6_5 : lookupValue env5 "_verity_slice_tmp_6" = 53 := by
    simp only [env5,
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_10" ≠ "_verity_slice_tmp_6"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_9" ≠ "_verity_slice_tmp_6"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_8" ≠ "_verity_slice_tmp_6"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_7" ≠ "_verity_slice_tmp_6"),
      lookupValue_bindValue_same]
  have hb7_5 : lookupValue env5 "_verity_slice_tmp_7" = 224 := by
    simp only [env5,
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_10" ≠ "_verity_slice_tmp_7"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_9" ≠ "_verity_slice_tmp_7"),
      lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_8" ≠ "_verity_slice_tmp_7"),
      lookupValue_bindValue_same]
  have hb10_5 : lookupValue env5 "_verity_slice_tmp_10" = 0 := lookupValue_bindValue_same _ _ _
  obtain ⟨sAfterL1, hstep6, hb2, hb4, hb6, hb7, hb10, hcoh_l1, hm160_l1, hm192_l1, hm224_l1, hm256_l1, hpers_l1⟩ :=
    leafFor_loop1_step oracle s5 hcoh10 hb0_5 hb2_5 hb4_5 hb6_5 hb7_5 hb10_5
      hm_w10_128 hm_w10_160 hm_w10_192 hm_w10_224 hm_w10_256
  refine ⟨sAfterL1, ?_, hb2, hb4, hb6, hb7, hb10, hcoh_l1, hm160_l1, hm192_l1, hm224_l1, hm256_l1,
    hpers_w10.trans hpers_l1⟩
  change execStmtList oracle seasonPotFields s0 (fnLeafFor.body.take 30) = .continue sAfterL1
  rw [leafFor_body_take30_split]
  simp only [execStmtList_append, hstep1, hstep2, hstep3, hstep4, hstep5, leafFor_body_drop28_take2, hstep6]

private theorem execStmtList_forEach_lit_continue (oracle : DenoteOracle) (fields : List Field)
    (st st' : DenoteState) (varName : String) (n : Nat) (body rest : List Stmt)
    (hn : n < 2 ^ 256)
    (hloop : execForEachLoop varName (fun ls => execStmtList oracle fields ls body)
      { st with bindings := bindValue st.bindings varName 0 } 0 n = .continue st') :
    execStmtList oracle fields st (.forEach varName (.literal n) body :: rest) =
      execStmtList oracle fields st' rest := by
  have hwn0 : wordNormalize 0 = 0 := by decide
  have hwnn : wordNormalize n = n := wordNormalize_lt _ hn
  rw [execStmtList, execStmt]
  simp only [evalExpr, hwnn, hwn0]
  rw [hloop]

/-- **THE CROWN JEWEL — `leafFor(player, amount)` Exact `executeBody` Theorem:**
    For EVERY clean call (`calldataload 4 < 2^160`), `leafFor`:
    1. NEVER hits a memory-allocation panic (`panicCode 65`) and ALWAYS succeeds;
    2. Invokes `oracle.keccakMemorySlice` at offset **`224`** with exact length **`53`**
       (`53 ≠ 64` and `53 ≠ 65`, proving structural domain separation from internal Merkle nodes);
    3. Packs the exact 2 words `leafPackedWord0 player amount` (at 224) and
       `leafPackedWord1 amount` (at 256) in `Denote` memory;
    4. Stores the exact 53-byte preimage `[0x00] ++ bigEndian20(player) ++ bigEndian32(amount)`
       in BOTH word-aligned `memorySliceBytes finalWorld.memory 224 53` AND physical
       `finalWorld.byteMemory.slice 224 53`;
    5. Preserves every persistent storage slot and `selfBalance`. -/
theorem seasonPot_leafFor_executeBody_clean (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hclean : calldataloadWord before.selector before.calldata 4 < 2 ^ 160) :
    let player := lookupValue bindings "player"
    let amount := lookupValue bindings "amount"
    ∃ finalWorld : Verity.ContractState,
      executeBody oracle seasonPotFields before bindings fnLeafFor.body
        seasonPotModel.errors (byteCalls := byteCalls) (immutables := immutables) =
        .ok ⟨true, wordBytes (wordNormalize (oracle.keccakMemorySlice finalWorld.memory 224 53)),
             finalWorld⟩ ∧
      Coherent finalWorld ∧
      finalWorld.memory 224 = Uint256.ofNat (leafPackedWord0 player amount) ∧
      finalWorld.memory 256 = Uint256.ofNat (leafPackedWord1 amount) ∧
      memorySliceBytes finalWorld.memory 224 53 = leafPreimageBytes player amount ∧
      (finalWorld.byteMemory.slice 224 53).map (fun b => UInt8.ofNat b.val) =
        leafPreimageBytes player amount ∧
      (∀ slot : Nat, finalWorld.storage slot = before.storage slot) ∧
      finalWorld.selfBalance = before.selfBalance := by
  dsimp only
  let player := lookupValue bindings "player"
  let amount := lookupValue bindings "amount"
  let p := player % 2 ^ 160
  let a := amount % 2 ^ 256
  have hp : p < 2 ^ 160 := Nat.mod_lt _ (by decide)
  have ha : a < 2 ^ 256 := Nat.mod_lt _ (by decide)
  let w0 := beginTransaction before
  let s0 : DenoteState :=
    { world := w0, bindings := bindings, errors := seasonPotModel.errors,
      immutable := immutables, selector := w0.selector,
      byteCallAdversary := byteCalls.adversary, byteCallGas := byteCalls.gas,
      selfDelegate := byteCalls.selfDelegate }
  obtain ⟨sAfterL1, hsPre, hb2, hb4, hb6, hb7, hb10, hcoh1, hm160_1, hm192_1, hm224_1, hm256_1, hpers_1⟩ :=
    leafFor_prefix_exec oracle before bindings byteCalls immutables hclean
  -- Run Loop 2 (20 iterations: pack `player`)
  let sLoop2Init : DenoteState := { sAfterL1 with bindings := bindValue sAfterL1.bindings "_verity_slice_tmp_14" 0 }
  have hL2_m224 : sLoop2Init.world.memory 224 =
      Uint256.ofNat ((p / 2 ^ (8 * (20 - 0))) * 2 ^ (8 * (31 - 0))) := by
    rw [hm224_1]
    have hdiv0 : p / 2 ^ (8 * (20 - 0)) = 0 := Nat.div_eq_of_lt hp
    simp [hdiv0]
  obtain ⟨sAfterL2, hL2, hb4_2, hb6_2, hb7_2, hb10_2, hcoh_2, hm192_2, hm224_2, hm256_2, hpers_2⟩ :=
    loop2_exec oracle p a hp 20 0 sLoop2Init rfl
      (by rw [lookupValue_bindValue_ne _ _ _ _ (by decide)]; exact hb2)
      (by rw [lookupValue_bindValue_ne _ _ _ _ (by decide)]; exact hb4)
      (by rw [lookupValue_bindValue_ne _ _ _ _ (by decide)]; exact hb6)
      (by rw [lookupValue_bindValue_ne _ _ _ _ (by decide)]; exact hb7)
      (by rw [lookupValue_bindValue_ne _ _ _ _ (by decide)]; exact hb10)
      hcoh1 hm160_1 hm192_1 hL2_m224 hm256_1
  -- Assign `tmp_10 := 1 + 20 = 21` and run Loop 3 (32 iterations: pack `amount`)
  let sL3Init : DenoteState := { sAfterL2 with
    bindings := bindValue (bindValue sAfterL2.bindings "_verity_slice_tmp_10" 21) "_verity_slice_tmp_17" 0 }
  have hL3A_m224 : sL3Init.world.memory 224 =
      Uint256.ofNat (p * 2 ^ 88 + (a / 2 ^ (8 * (32 - 0))) * 2 ^ (8 * (11 - 0))) := by
    rw [hm224_2]
    have hdiv0 : a / 2 ^ (8 * (32 - 0)) = 0 := Nat.div_eq_of_lt ha
    simp [hdiv0]
  obtain ⟨sMidL3, hL3A, hb4_3a, hb6_3a, hb7_3a, hb10_3a, hcoh_3a, hm192_3a, hm224_3a, hm256_3a, hpers_3a⟩ :=
    loop3A_exec oracle p a hp ha 11 0 sL3Init rfl
      (by simp only [sL3Init,
            lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_17" ≠ "_verity_slice_tmp_4"),
            lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_10" ≠ "_verity_slice_tmp_4")]
          exact hb4_2)
      (by simp only [sL3Init,
            lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_17" ≠ "_verity_slice_tmp_6"),
            lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_10" ≠ "_verity_slice_tmp_6")]
          exact hb6_2)
      (by simp only [sL3Init,
            lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_17" ≠ "_verity_slice_tmp_7"),
            lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_10" ≠ "_verity_slice_tmp_7")]
          exact hb7_2)
      (by simp only [sL3Init,
            lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_17" ≠ "_verity_slice_tmp_10"),
            lookupValue_bindValue_same])
      hcoh_2 hm192_2 hL3A_m224 hm256_2
  have hL3B_m256 : sMidL3.world.memory 256 =
      Uint256.ofNat (((a % 2 ^ 168) / 2 ^ (8 * (21 - 0))) * 2 ^ (8 * (32 - 0))) := by
    rw [hm256_3a]
    have hdiv0 : (a % 2 ^ 168) / 2 ^ (8 * (21 - 0)) = 0 :=
      Nat.div_eq_of_lt (Nat.mod_lt _ (by decide))
    simp [hdiv0]
  obtain ⟨sAfterL3, hL3B, hb6_3b, hb7_3b, hcoh_3b, hm224_3b, hm256_3b, hpers_3b⟩ :=
    loop3B_exec oracle (Uint256.ofNat (p * 2 ^ 88 + a / 2 ^ 168)) a ha 21 0 sMidL3 rfl
      hb4_3a hb6_3a hb7_3a hb10_3a hcoh_3a hm192_3a hm224_3a hL3B_m256
  have hL3 : execForEachLoop "_verity_slice_tmp_17"
      (fun ls => execStmtList oracle seasonPotFields ls leafForLoop3Body)
      sL3Init 0 32 = .continue sAfterL3 := by
    have h32 : (32 : Nat) = 11 + 21 := rfl
    rw [h32, execForEachLoop_add, hL3A]
    simpa using hL3B
  have hpers_all : PersistentStateEq w0 sAfterL3.world :=
    hpers_1.trans (hpers_2.trans (hpers_3a.trans hpers_3b))
  have hslice_mem := memorySliceBytes_leafPacked sAfterL3.world.memory player amount hm224_3b hm256_3b
  have hslice_byte := byteMemory_slice_leafPacked sAfterL3.world player amount hcoh_3b hm224_3b hm256_3b
  refine ⟨sAfterL3.world, ?_, hcoh_3b, hm224_3b, hm256_3b, hslice_mem, hslice_byte,
    fun s => (hpers_all.storage_eq s).symm, hpers_all.selfBalance_eq.symm⟩
  unfold executeBody
  change finishFrame w0 (execStmtList oracle seasonPotFields s0 fnLeafFor.body) = _
  rw [← List.take_append_drop 30 fnLeafFor.body, execStmtList_append, hsPre, leafFor_body_drop30]
  dsimp only
  rw [execStmtList_forEach_lit_continue oracle seasonPotFields sAfterL1 sAfterL2
        "_verity_slice_tmp_14" 20 leafForLoop2Body _ (by decide) hL2]
  have hassign20 :
      execStmtList oracle seasonPotFields sAfterL2
        (.assignVar "_verity_slice_tmp_10" (.add (.localVar "_verity_slice_tmp_10") (.literal 20)) ::
         .forEach "_verity_slice_tmp_17" (.literal 32) leafForLoop3Body ::
         .assignVar "_verity_slice_tmp_10" (.add (.localVar "_verity_slice_tmp_10") (.literal 32)) ::
         .letVar "_verity_slice_tmp_20" (.keccak256 (.localVar "_verity_slice_tmp_7") (.localVar "_verity_slice_tmp_6")) ::
         [.returnValues [(.localVar "_verity_slice_tmp_20")]]) =
      execStmtList oracle seasonPotFields
        { sAfterL2 with bindings := bindValue sAfterL2.bindings "_verity_slice_tmp_10" 21 }
        (.forEach "_verity_slice_tmp_17" (.literal 32) leafForLoop3Body ::
         .assignVar "_verity_slice_tmp_10" (.add (.localVar "_verity_slice_tmp_10") (.literal 32)) ::
         .letVar "_verity_slice_tmp_20" (.keccak256 (.localVar "_verity_slice_tmp_7") (.localVar "_verity_slice_tmp_6")) ::
         [.returnValues [(.localVar "_verity_slice_tmp_20")]]) := by
    have hwn20 : wordNormalize 20 = 20 := by decide
    have hadd21 : ((Uint256.ofNat 1) + (Uint256.ofNat 20)).val = 21 := by decide
    rw [execStmtList, execStmt]
    simp only [evalExpr, bind, Option.bind, pure, hb10_2, hwn20, hadd21]
  rw [hassign20]
  rw [execStmtList_forEach_lit_continue oracle seasonPotFields
        { sAfterL2 with bindings := bindValue sAfterL2.bindings "_verity_slice_tmp_10" 21 } sAfterL3
        "_verity_slice_tmp_17" 32 leafForLoop3Body _ (by decide) hL3]
  have hwn32 : wordNormalize 32 = 32 := by decide
  simp only [execStmtList, execStmt, evalExpr, evalExprList, bind, Option.bind, pure, hwn32,
    lookupValue_bindValue_same,
    lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_10" ≠ "_verity_slice_tmp_7"),
    lookupValue_bindValue_ne _ _ _ _ (by decide : "_verity_slice_tmp_10" ≠ "_verity_slice_tmp_6"),
    hb7_3b, hb6_3b, finishFrame, List.map, List.flatMap]
  rfl

/-- **Zero-Panic Guarantee for `leafFor`:**
    Across ALL possible inputs (both clean and dirty calldata), `leafFor` NEVER reverts
    with a Solidity `Panic(uint256)` payload (including memory-allocation `panicCode 65`):
    every reverting call is strictly an empty ABI-guard revert (`data = []`). -/
theorem seasonPot_leafFor_never_panics (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hexec : executeBody oracle seasonPotFields before bindings fnLeafFor.body
      seasonPotModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (code : Nat) :
    ¬ (result.success = false ∧ result.data = panicBytes code) := by
  intro ⟨hfail, hdata⟩
  by_cases h : calldataloadWord before.selector before.calldata 4 < 2 ^ 160
  · obtain ⟨_, hok, _⟩ := seasonPot_leafFor_executeBody_clean oracle before bindings h
      (byteCalls := byteCalls) (immutables := immutables)
    rw [hok] at hexec; cases hexec; cases hfail
  · have hge : 2 ^ 160 ≤ calldataloadWord before.selector before.calldata 4 := by omega
    have hrev := seasonPot_leafFor_reverts_dirty_player oracle before bindings hge
      (byteCalls := byteCalls) (immutables := immutables)
    rw [hrev] at hexec; cases hexec
    have hlen := congrArg List.length hdata
    rw [panicBytes_length] at hlen
    simp at hlen

/-- **Complete iff characterization of `leafFor` ABI entry guard & zero-panic guarantee:**
    `leafFor` succeeds (never hitting `panicCode 65`) if and only if `calldataload 4 < 2^160`. -/
theorem seasonPot_leafFor_success_iff (oracle : DenoteOracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hexec : executeBody oracle seasonPotFields before bindings fnLeafFor.body
      seasonPotModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result) :
    result.success = true ↔ calldataloadWord before.selector before.calldata 4 < 2 ^ 160 := by
  by_cases h : calldataloadWord before.selector before.calldata 4 < 2 ^ 160
  · obtain ⟨_, hok, _⟩ := seasonPot_leafFor_executeBody_clean oracle before bindings h
      (byteCalls := byteCalls) (immutables := immutables)
    rw [hok] at hexec; cases hexec; simp [h]
  · have hge : 2 ^ 160 ≤ calldataloadWord before.selector before.calldata 4 := by omega
    have hrev := seasonPot_leafFor_reverts_dirty_player oracle before bindings hge
      (byteCalls := byteCalls) (immutables := immutables)
    rw [hrev] at hexec; cases hexec; simp [h]

/-! ### Cryptographic Consequences: Byte-Faithful Keccak, Strict Leaf Injectivity & Merkle Domain Separation -/

/-- A `DenoteOracle` whose `keccakMemorySlice` computes a 256-bit hash function `hashFn`
    of the exact big-endian byte slice `memorySliceBytes mem off size` (mirroring EVM
    `KECCAK256` and Verity's `SourceSemantics.keccakMemorySlice`). -/
structure ByteFaithfulKeccak (oracle : DenoteOracle) where
  hashFn : List UInt8 → Nat
  hash_lt : ∀ bs, hashFn bs < 2 ^ 256
  spec : ∀ mem off size, oracle.keccakMemorySlice mem off size = hashFn (memorySliceBytes mem off size)

/-- Constructive witness that `ByteFaithfulKeccak` is non-vacuous (satisfiable with zero axioms). -/
theorem byteFaithfulKeccak_satisfiable :
    ∃ oracle : DenoteOracle, Nonempty (ByteFaithfulKeccak oracle) := by
  let oracle : DenoteOracle :=
    { mappingSlot := fun _ _ => 0
      keccakMemorySlice := fun mem off size => (memorySliceBytes mem off size).length % 2 ^ 256 }
  exact ⟨oracle, ⟨{ hashFn := fun bs => bs.length % 2 ^ 256
                    hash_lt := fun bs => Nat.mod_lt _ (by decide)
                    spec := fun _ _ _ => rfl }⟩⟩

/-- **Exact Hash-Input Determinism under any Byte-Faithful Keccak Oracle:**
    For EVERY clean call to `leafFor(player, amount)`, the returned 32 bytes equal
    `wordBytes (hbf.hashFn ([0x00] ++ bigEndian20(player) ++ bigEndian32(amount)))` —
    completely independent of storage, caller, timestamp, or initial memory! -/
theorem seasonPot_leafFor_byteFaithful_exact (oracle : DenoteOracle)
    (hbf : ByteFaithfulKeccak oracle)
    (before : Verity.ContractState) (bindings : Env)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hclean : calldataloadWord before.selector before.calldata 4 < 2 ^ 160) :
    let player := lookupValue bindings "player"
    let amount := lookupValue bindings "amount"
    ∃ finalWorld : Verity.ContractState,
      executeBody oracle seasonPotFields before bindings fnLeafFor.body
        seasonPotModel.errors (byteCalls := byteCalls) (immutables := immutables) =
        .ok ⟨true, wordBytes (hbf.hashFn (leafPreimageBytes player amount)), finalWorld⟩ := by
  dsimp only
  obtain ⟨fw, hok, _, _, _, hslice, _, _, _⟩ :=
    seasonPot_leafFor_executeBody_clean oracle before bindings hclean
      (byteCalls := byteCalls) (immutables := immutables)
  refine ⟨fw, ?_⟩
  rw [hok, hbf.spec, hslice, wordNormalize_lt _ (hbf.hash_lt _)]

/-- **Strict Leaf Injectivity (Collision-Reduction Form, 100% Non-Vacuous):**
    If two clean `executeBody` calls to `leafFor(p1, a1)` and `leafFor(p2, a2)`
    (with canonical `p1, p2 < 2^160`, `a1, a2 < 2^256`) produce identical return bytes,
    then EITHER `(p1, a1) = (p2, a2)` OR we have an explicit Keccak-256 hash collision
    between their distinct 53-byte preimages! -/
theorem seasonPot_leafFor_injective_or_collision (oracle : DenoteOracle)
    (hbf : ByteFaithfulKeccak oracle)
    (before1 before2 : Verity.ContractState) (bindings1 bindings2 : Env)
    (res1 res2 : FrameResult)
    {bc1 bc2 : ByteCallEnvironment} {imm1 imm2 : String → Uint256}
    (hclean1 : calldataloadWord before1.selector before1.calldata 4 < 2 ^ 160)
    (hclean2 : calldataloadWord before2.selector before2.calldata 4 < 2 ^ 160)
    (hp1 : lookupValue bindings1 "player" < 2 ^ 160)
    (hp2 : lookupValue bindings2 "player" < 2 ^ 160)
    (ha1 : lookupValue bindings1 "amount" < 2 ^ 256)
    (ha2 : lookupValue bindings2 "amount" < 2 ^ 256)
    (hexec1 : executeBody oracle seasonPotFields before1 bindings1 fnLeafFor.body
      seasonPotModel.errors (byteCalls := bc1) (immutables := imm1) = .ok res1)
    (hexec2 : executeBody oracle seasonPotFields before2 bindings2 fnLeafFor.body
      seasonPotModel.errors (byteCalls := bc2) (immutables := imm2) = .ok res2)
    (heq : res1.data = res2.data) :
    (lookupValue bindings1 "player" = lookupValue bindings2 "player" ∧
     lookupValue bindings1 "amount" = lookupValue bindings2 "amount") ∨
    (leafPreimageBytes (lookupValue bindings1 "player") (lookupValue bindings1 "amount") ≠
       leafPreimageBytes (lookupValue bindings2 "player") (lookupValue bindings2 "amount") ∧
     hbf.hashFn (leafPreimageBytes (lookupValue bindings1 "player") (lookupValue bindings1 "amount")) =
       hbf.hashFn (leafPreimageBytes (lookupValue bindings2 "player") (lookupValue bindings2 "amount"))) := by
  obtain ⟨_, h1⟩ := seasonPot_leafFor_byteFaithful_exact oracle hbf before1 bindings1 hclean1
    (byteCalls := bc1) (immutables := imm1)
  obtain ⟨_, h2⟩ := seasonPot_leafFor_byteFaithful_exact oracle hbf before2 bindings2 hclean2
    (byteCalls := bc2) (immutables := imm2)
  rw [h1] at hexec1; rw [h2] at hexec2
  cases hexec1; cases hexec2
  have hhash : hbf.hashFn (leafPreimageBytes (lookupValue bindings1 "player") (lookupValue bindings1 "amount")) =
      hbf.hashFn (leafPreimageBytes (lookupValue bindings2 "player") (lookupValue bindings2 "amount")) :=
    wordBytes_injective (hbf.hash_lt _) (hbf.hash_lt _) heq
  by_cases hpre : leafPreimageBytes (lookupValue bindings1 "player") (lookupValue bindings1 "amount") =
      leafPreimageBytes (lookupValue bindings2 "player") (lookupValue bindings2 "amount")
  · exact Or.inl (leafPreimageBytes_injective hp1 hp2 ha1 ha2 hpre)
  · exact Or.inr ⟨hpre, hhash⟩

/-- **Strict Leaf Injectivity under Collision-Free Keccak:**
    For any collision-free oracle pair, two distinct `(player, amount)` entitlements
    (`player < 2^160`, `amount < 2^256`) can NEVER share a `leafFor` output. -/
theorem seasonPot_leafFor_strictly_injective (oracle : DenoteOracle)
    (hbf : ByteFaithfulKeccak oracle)
    (before1 before2 : Verity.ContractState) (bindings1 bindings2 : Env)
    (res1 res2 : FrameResult)
    {bc1 bc2 : ByteCallEnvironment} {imm1 imm2 : String → Uint256}
    (hclean1 : calldataloadWord before1.selector before1.calldata 4 < 2 ^ 160)
    (hclean2 : calldataloadWord before2.selector before2.calldata 4 < 2 ^ 160)
    (hp1 : lookupValue bindings1 "player" < 2 ^ 160)
    (hp2 : lookupValue bindings2 "player" < 2 ^ 160)
    (ha1 : lookupValue bindings1 "amount" < 2 ^ 256)
    (ha2 : lookupValue bindings2 "amount" < 2 ^ 256)
    (hexec1 : executeBody oracle seasonPotFields before1 bindings1 fnLeafFor.body
      seasonPotModel.errors (byteCalls := bc1) (immutables := imm1) = .ok res1)
    (hexec2 : executeBody oracle seasonPotFields before2 bindings2 fnLeafFor.body
      seasonPotModel.errors (byteCalls := bc2) (immutables := imm2) = .ok res2)
    (hnoCol : hbf.hashFn (leafPreimageBytes (lookupValue bindings1 "player") (lookupValue bindings1 "amount")) =
        hbf.hashFn (leafPreimageBytes (lookupValue bindings2 "player") (lookupValue bindings2 "amount")) →
        leafPreimageBytes (lookupValue bindings1 "player") (lookupValue bindings1 "amount") =
        leafPreimageBytes (lookupValue bindings2 "player") (lookupValue bindings2 "amount"))
    (heq : res1.data = res2.data) :
    lookupValue bindings1 "player" = lookupValue bindings2 "player" ∧
    lookupValue bindings1 "amount" = lookupValue bindings2 "amount" := by
  rcases seasonPot_leafFor_injective_or_collision oracle hbf before1 before2 bindings1 bindings2
      res1 res2 hclean1 hclean2 hp1 hp2 ha1 ha2 hexec1 hexec2 heq with h | ⟨hne, hcol⟩
  · exact h
  · exact False.elim (hne (hnoCol hcol))

/-- **Merkle Domain Separation vs. 64-byte Internal Nodes (`executeBody`):**
    No `leafFor(player, amount)` output can EVER collide with the Keccak-256 hash
    of ANY 64-byte internal Merkle node (`len 53 ≠ 64`), unless Keccak itself collides. -/
theorem seasonPot_leafFor_domain_separated_from_internal64 (oracle : DenoteOracle)
    (hbf : ByteFaithfulKeccak oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hclean : calldataloadWord before.selector before.calldata 4 < 2 ^ 160)
    (hexec : executeBody oracle seasonPotFields before bindings fnLeafFor.body
      seasonPotModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (node64 : List UInt8) (hlen : node64.length = 64)
    (hnoCol : hbf.hashFn (leafPreimageBytes (lookupValue bindings "player") (lookupValue bindings "amount")) =
        hbf.hashFn node64 →
        leafPreimageBytes (lookupValue bindings "player") (lookupValue bindings "amount") = node64) :
    result.data ≠ wordBytes (hbf.hashFn node64) := by
  obtain ⟨_, hok⟩ := seasonPot_leafFor_byteFaithful_exact oracle hbf before bindings hclean
    (byteCalls := byteCalls) (immutables := immutables)
  rw [hok] at hexec; cases hexec
  intro heq
  have hhash := wordBytes_injective (hbf.hash_lt _) (hbf.hash_lt _) heq
  exact leafPreimageBytes_ne_internalNode64 _ _ node64 hlen (hnoCol hhash)

/-- **Merkle Domain Separation vs. 65-byte Solana/SeasonPot Internal Nodes (`executeBody`):**
    No `leafFor(player, amount)` output (`0x00 || player || amount`, 53 bytes) can EVER
    collide with the Keccak-256 hash of ANY SeasonPot/Solana internal Merkle node
    (`0x01 || lo || hi`, 65 bytes), unless Keccak itself collides. -/
theorem seasonPot_leafFor_domain_separated_from_internal65 (oracle : DenoteOracle)
    (hbf : ByteFaithfulKeccak oracle)
    (before : Verity.ContractState) (bindings : Env) (result : FrameResult)
    {byteCalls : ByteCallEnvironment} {immutables : String → Uint256}
    (hclean : calldataloadWord before.selector before.calldata 4 < 2 ^ 160)
    (hexec : executeBody oracle seasonPotFields before bindings fnLeafFor.body
      seasonPotModel.errors (byteCalls := byteCalls) (immutables := immutables) = .ok result)
    (lo hi : Nat)
    (hnoCol : hbf.hashFn (leafPreimageBytes (lookupValue bindings "player") (lookupValue bindings "amount")) =
        hbf.hashFn (internalNodePreimageBytes lo hi) →
        leafPreimageBytes (lookupValue bindings "player") (lookupValue bindings "amount") =
        internalNodePreimageBytes lo hi) :
    result.data ≠ wordBytes (hbf.hashFn (internalNodePreimageBytes lo hi)) := by
  obtain ⟨_, hok⟩ := seasonPot_leafFor_byteFaithful_exact oracle hbf before bindings hclean
    (byteCalls := byteCalls) (immutables := immutables)
  rw [hok] at hexec; cases hexec
  intro heq
  have hhash := wordBytes_injective (hbf.hash_lt _) (hbf.hash_lt _) heq
  exact leafPreimageBytes_ne_internalNode65 _ _ lo hi (hnoCol hhash)

end SeasonPotSoundness
