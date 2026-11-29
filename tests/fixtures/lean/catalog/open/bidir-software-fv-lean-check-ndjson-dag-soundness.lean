-- swarm:polarity=bidirectional
-- @lean-policy: 4
import Mathlib.Data.List.Basic
import Mathlib.Data.List.Nodup
import Mathlib.Data.List.Count

/-!
# Bidirectional Software Formal Verification (Rung 3): `lean-check` Stage B `ExportAccumulator` Arbitrary-DAG Soundness

Formal verification model of Swarm's patched Stage B `lean4export` v3 NDJSON verifier
in `coordination-app/crates/lean-check/src/kernel.rs` (`ExportAccumulator`,
`inspect_lean4export_reader`, `inspect_lean4export_reader_with_polarity`) and
`coordination-app/crates/lean-check/src/types.rs` (`GUARD_THEOREM`,
`TARGET_STATEMENT_PROP`, `ALWAYS_FORBIDDEN_AXIOMS`).

Over an arbitrary finite stream `rs : List LcRecord` of `lean4export` v3 NDJSON records
(name declarations `"in"`, universe-level indices `"il"`, kernel expression DAG nodes
`"ie"`, standard declarations `axiom`/`def`/`thm`/`opaque`/`quot`, and `inductive`
declaration blocks — where any multi-key NDJSON line decomposes into its sequential
`process_ndjson_line` record steps):
1. `lcRunStream` folds `lcStepRecord` starting from `LcAcc.init` (pre-seeded with
   implicit root name `0 ↦ ""` and implicit universe level `0 = Level.zero`), rejecting
   any duplicate `"in"`, `"il"`, `"ie"`, or resolved declaration name, any non-safe
   declaration, any ill-typed/polymorphic/duplicate guard theorem or target proposition,
   or any inductive hijacking of reserved verification symbols.
2. `lcInspectStream` additionally rejects empty allowlists, any exported axiom in
   `lcAlwaysForbiddenAxioms` (`sorryAx`, `Lean.ofReduceBool`, `Lean.trustCompiler`) or
   outside `allowlist`, and any stream missing `swarm_verify_guard`, missing
   `SwarmVerifyTarget.statementProp`, or containing zero declarations.

Because this campaign carries `-- swarm:polarity=bidirectional`, a solver earns the
full bounty either by proving `theorem proof : statementProp` (proving end-to-end
soundness of Stage B across all finite NDJSON streams and expression DAGs) or by
proving `theorem disproof : ¬ statementProp` (exhibiting a sound-verifier bypass).

For policy-4 registry promotion, solver proofs must start with
`-- SPDX-License-Identifier: Apache-2.0` and avoid `@[...]` attributes,
`instance`/`class`, and `open`/`local`/`scoped`.
-/

/-- Canonical guard theorem constant checked in Stage B (`GUARD_THEOREM` in `types.rs`). -/
def lcGuardTheorem : String := "swarm_verify_guard"

/-- Canonical target proposition constant checked in Stage B (`TARGET_STATEMENT_PROP` in `types.rs`). -/
def lcTargetStatementProp : String := "SwarmVerifyTarget.statementProp"

/-- Always-forbidden unsound/compiler-trust axioms (`ALWAYS_FORBIDDEN_AXIOMS` in `types.rs`). -/
def lcAlwaysForbiddenAxioms : List String :=
  ["sorryAx", "Lean.ofReduceBool", "Lean.trustCompiler"]

/-- Standard non-inductive declaration kinds in `lean4export` v3 NDJSON. -/
inductive LcDeclKind where
  | kAxiom
  | kDef
  | kThm
  | kOpaque
  | kQuot

/-- Boolean equality on `LcDeclKind` (no `deriving`/`instance` for policy-4 composability). -/
def lcDeclKindEq : LcDeclKind → LcDeclKind → Bool
  | LcDeclKind.kAxiom, LcDeclKind.kAxiom => true
  | LcDeclKind.kDef, LcDeclKind.kDef => true
  | LcDeclKind.kThm, LcDeclKind.kThm => true
  | LcDeclKind.kOpaque, LcDeclKind.kOpaque => true
  | LcDeclKind.kQuot, LcDeclKind.kQuot => true
  | _, _ => false

/-- Kernel expression payload carried by an `"ie"` record in `lean4export` v3 NDJSON. -/
inductive LcExprPayload where
  | constExpr (nameIdx : ℕ) (us : List ℕ)
  | appExpr (fnIdx argIdx : ℕ)
  | otherExpr

/-- Individual `lean4export` v3 NDJSON record processed by `ExportAccumulator::process_ndjson_line`. -/
inductive LcRecord where
  | nameStr (idx pre : ℕ) (part : String)
  | nameNum (idx pre : ℕ) (numStr : String)
  | level (il : ℕ)
  | expr (ie : ℕ) (payload : LcExprPayload)
  | decl (kind : LcDeclKind) (nameIdx : ℕ) (levelParams : List ℕ)
      (typeIdx : Option ℕ) (isSafe : Bool)
  | inductiveRec (blockSafe : Bool) (items : List (ℕ × Bool))

/-- Mutable state of `ExportAccumulator` in `crates/lean-check/src/kernel.rs`. -/
structure LcAcc where
  names : ℕ → Option String
  seenLevelIds : List ℕ
  seenExprIds : List ℕ
  seenDeclNames : List String
  targetPropExprIds : List ℕ
  notConstExprIds : List ℕ
  negatedTargetExprIds : List ℕ
  axioms : List String
  declarationCount : ℕ
  hasGuardTheorem : Bool
  guardIsDisproof : Bool
  hasTargetProp : Bool

/-- Final summary struct `ExportInspection` produced by Stage B. -/
structure LcInspection where
  axioms : List String
  declarationCount : ℕ
  hasGuardTheorem : Bool
  hasTargetProp : Bool
  guardIsDisproof : Bool

/-- Initial `ExportAccumulator::new()` state, pre-seeded with `in=0 ↦ ""` and `il=0`. -/
def lcAccInit : LcAcc :=
  { names := fun idx => if idx = 0 then some "" else none
    seenLevelIds := [0]
    seenExprIds := []
    seenDeclNames := []
    targetPropExprIds := []
    notConstExprIds := []
    negatedTargetExprIds := []
    axioms := []
    declarationCount := 0
    hasGuardTheorem := false
    guardIsDisproof := false
    hasTargetProp := false }

/-- Convert final `LcAcc` to `LcInspection`. -/
def lcToInspection (acc : LcAcc) : LcInspection :=
  { axioms := acc.axioms
    declarationCount := acc.declarationCount
    hasGuardTheorem := acc.hasGuardTheorem
    hasTargetProp := acc.hasTargetProp
    guardIsDisproof := acc.guardIsDisproof }

/-- Append a dot-separated Lean name segment onto a parent name string. -/
def lcJoinName (parent part : String) : String :=
  if parent == "" then part else parent ++ "." ++ part

/-- Process one item inside an `"inductive"` record's `types`/`ctors`/`recs` arrays. -/
def lcStepInductiveItem (acc : LcAcc) (item : ℕ × Bool) : Option LcAcc :=
  match acc.names item.1 with
  | none => none
  | some name =>
    if name == lcGuardTheorem || name == lcTargetStatementProp then none
    else if !item.2 then none
    else if name ∈ acc.seenDeclNames then none
    else
      some { acc with
        seenDeclNames := name :: acc.seenDeclNames
        declarationCount := acc.declarationCount + 1 }

/-- Fold all items in an `"inductive"` record. -/
def lcStepInductiveItems : LcAcc → List (ℕ × Bool) → Option LcAcc
  | acc, [] => some acc
  | acc, item :: rest =>
    match lcStepInductiveItem acc item with
    | none => none
    | some acc' => lcStepInductiveItems acc' rest

/-- Single-record transition mirroring `ExportAccumulator::process_ndjson_line`. -/
def lcStepRecord (acc : LcAcc) (rec : LcRecord) : Option LcAcc :=
  match rec with
  | LcRecord.nameStr idx pre part =>
    if (acc.names idx).isSome then none
    else
      match acc.names pre with
      | none => none
      | some parent =>
        let full := lcJoinName parent part
        some { acc with names := fun k => if k = idx then some full else acc.names k }
  | LcRecord.nameNum idx pre numStr =>
    if (acc.names idx).isSome then none
    else if numStr == "" then none
    else
      match acc.names pre with
      | none => none
      | some parent =>
        let full := lcJoinName parent numStr
        some { acc with names := fun k => if k = idx then some full else acc.names k }
  | LcRecord.level il =>
    if il ∈ acc.seenLevelIds then none
    else some { acc with seenLevelIds := il :: acc.seenLevelIds }
  | LcRecord.expr ie payload =>
    if ie ∈ acc.seenExprIds then none
    else
      let acc1 := { acc with seenExprIds := ie :: acc.seenExprIds }
      match payload with
      | LcExprPayload.constExpr nameIdx us =>
        match acc1.names nameIdx with
        | none => none
        | some name =>
          if us.isEmpty then
            if name == lcTargetStatementProp then
              some { acc1 with targetPropExprIds := ie :: acc1.targetPropExprIds }
            else if name == "Not" then
              some { acc1 with notConstExprIds := ie :: acc1.notConstExprIds }
            else
              some acc1
          else
            some acc1
      | LcExprPayload.appExpr fnIdx argIdx =>
        if fnIdx ∈ acc1.notConstExprIds && argIdx ∈ acc1.targetPropExprIds then
          some { acc1 with negatedTargetExprIds := ie :: acc1.negatedTargetExprIds }
        else
          some acc1
      | LcExprPayload.otherExpr =>
        some acc1
  | LcRecord.decl kind nameIdx levelParams typeIdx isSafe =>
    match acc.names nameIdx with
    | none => none
    | some name =>
      if !isSafe then none
      else if name == lcGuardTheorem then
        if !lcDeclKindEq kind LcDeclKind.kThm then none
        else if acc.hasGuardTheorem then none
        else if !levelParams.isEmpty then none
        else
          match typeIdx with
          | none => none
          | some tid =>
            if tid ∈ acc.targetPropExprIds then
              if name ∈ acc.seenDeclNames then none
              else
                some { acc with
                  hasGuardTheorem := true
                  guardIsDisproof := false
                  seenDeclNames := name :: acc.seenDeclNames
                  declarationCount := acc.declarationCount + 1 }
            else if tid ∈ acc.negatedTargetExprIds then
              if name ∈ acc.seenDeclNames then none
              else
                some { acc with
                  hasGuardTheorem := true
                  guardIsDisproof := true
                  seenDeclNames := name :: acc.seenDeclNames
                  declarationCount := acc.declarationCount + 1 }
            else
              none
      else if name == lcTargetStatementProp then
        if !lcDeclKindEq kind LcDeclKind.kDef then none
        else if acc.hasTargetProp then none
        else if !levelParams.isEmpty then none
        else if name ∈ acc.seenDeclNames then none
        else
          some { acc with
            hasTargetProp := true
            seenDeclNames := name :: acc.seenDeclNames
            declarationCount := acc.declarationCount + 1 }
      else if name ∈ acc.seenDeclNames then
        none
      else
        let axioms' :=
          if lcDeclKindEq kind LcDeclKind.kAxiom then acc.axioms ++ [name] else acc.axioms
        some { acc with
          seenDeclNames := name :: acc.seenDeclNames
          declarationCount := acc.declarationCount + 1
          axioms := axioms' }
  | LcRecord.inductiveRec blockSafe items =>
    if !blockSafe then none
    else lcStepInductiveItems acc items

/-- Execute `ExportAccumulator` across an arbitrary list of NDJSON records. -/
def lcRunStreamFrom (acc : LcAcc) : List LcRecord → Option LcAcc
  | [] => some acc
  | r :: rs =>
    match lcStepRecord acc r with
    | none => none
    | some acc' => lcRunStreamFrom acc' rs

/-- Run `ExportAccumulator` from initial state `lcAccInit`. -/
def lcRunStream (rs : List LcRecord) : Option LcAcc :=
  lcRunStreamFrom lcAccInit rs

/-- Post-stream Stage B policy checks (`inspect_lean4export_reader`). -/
def lcFinalizeInspection (allowlist : List String) (acc : LcAcc) : Option LcInspection :=
  if allowlist.isEmpty then none
  else if acc.axioms.any (fun ax => ax ∈ lcAlwaysForbiddenAxioms || !(ax ∈ allowlist)) then none
  else if !acc.hasGuardTheorem then none
  else if !acc.hasTargetProp then none
  else if acc.declarationCount == 0 then none
  else some (lcToInspection acc)

/-- Full Stage B NDJSON stream inspector (`inspect_lean4export_reader`). -/
def lcInspectStream (allowlist : List String) (rs : List LcRecord) : Option LcInspection :=
  match lcRunStream rs with
  | none => none
  | some acc => lcFinalizeInspection allowlist acc

/-- All `"in"` indices declared across `rs`. -/
def lcStreamNameIds : List LcRecord → List ℕ
  | [] => []
  | LcRecord.nameStr idx _ _ :: rs => idx :: lcStreamNameIds rs
  | LcRecord.nameNum idx _ _ :: rs => idx :: lcStreamNameIds rs
  | _ :: rs => lcStreamNameIds rs

/-- All `"il"` universe-level indices declared across `rs`. -/
def lcStreamLevelIds : List LcRecord → List ℕ
  | [] => []
  | LcRecord.level il :: rs => il :: lcStreamLevelIds rs
  | _ :: rs => lcStreamLevelIds rs

/-- All `"ie"` expression indices declared across `rs`. -/
def lcStreamExprIds : List LcRecord → List ℕ
  | [] => []
  | LcRecord.expr ie _ :: rs => ie :: lcStreamExprIds rs
  | _ :: rs => lcStreamExprIds rs

/-- All resolved declaration names (across standard and inductive declarations) in `rs`
    evaluated under a name table `finalNames`. -/
def lcStreamDeclNames (finalNames : ℕ → Option String) : List LcRecord → List (Option String)
  | [] => []
  | LcRecord.decl _ nameIdx _ _ _ :: rs =>
    finalNames nameIdx :: lcStreamDeclNames finalNames rs
  | LcRecord.inductiveRec _ items :: rs =>
    items.map (fun p => finalNames p.1) ++ lcStreamDeclNames finalNames rs
  | _ :: rs => lcStreamDeclNames finalNames rs

/-- Declarative safety predicate on an individual NDJSON record. -/
def lcRecordSafe : LcRecord → Bool
  | LcRecord.decl _ _ _ _ isSafe => isSafe
  | LcRecord.inductiveRec blockSafe items => blockSafe && items.all (fun p => p.2)
  | _ => true

/-- Declarative resolved kernel expression AST for the Stage B DAG. -/
inductive LcResolvedExpr where
  | const (name : String) (us : List ℕ)
  | app (fn arg : LcResolvedExpr)
  | other

/-- Declarative resolution of an `"ie"` index directly against the raw NDJSON record list `rs`
    and final name table `finalNames` (independent of `ExportAccumulator`'s tracking sets). -/
inductive LcResolvesInStream (rs : List LcRecord) (finalNames : ℕ → Option String) :
    ℕ → LcResolvedExpr → Prop where
  | const (ie nameIdx : ℕ) (us : List ℕ) (name : String)
      (hmem : LcRecord.expr ie (LcExprPayload.constExpr nameIdx us) ∈ rs)
      (hname : finalNames nameIdx = some name) :
      LcResolvesInStream rs finalNames ie (LcResolvedExpr.const name us)
  | app (ie fnIdx argIdx : ℕ) (fnE argE : LcResolvedExpr)
      (hmem : LcRecord.expr ie (LcExprPayload.appExpr fnIdx argIdx) ∈ rs)
      (hfn : LcResolvesInStream rs finalNames fnIdx fnE)
      (harg : LcResolvesInStream rs finalNames argIdx argE) :
      LcResolvesInStream rs finalNames ie (LcResolvedExpr.app fnE argE)
  | other (ie : ℕ)
      (hmem : LcRecord.expr ie LcExprPayload.otherExpr ∈ rs) :
      LcResolvesInStream rs finalNames ie LcResolvedExpr.other

/-- Exact expected kernel type of `swarm_verify_guard` given `guard_is_disproof`. -/
def lcExpectedGuardExpr (isDisproof : Bool) : LcResolvedExpr :=
  if isDisproof then
    LcResolvedExpr.app
      (LcResolvedExpr.const "Not" [])
      (LcResolvedExpr.const lcTargetStatementProp [])
  else
    LcResolvedExpr.const lcTargetStatementProp []

/-- Clause (a): Global non-shadowing of `"in"`, `"il"`, `"ie"` indices and resolved
    declaration names across `rs`, plus universal declaration safety. -/
def LcNonShadowingSpec : Prop :=
  ∀ (allowlist : List String) (rs : List LcRecord) (acc : LcAcc) (insp : LcInspection),
    lcRunStream rs = some acc →
    lcInspectStream allowlist rs = some insp →
    (0 :: lcStreamNameIds rs).Nodup ∧
    (0 :: lcStreamLevelIds rs).Nodup ∧
    (lcStreamExprIds rs).Nodup ∧
    (∀ o ∈ lcStreamDeclNames acc.names rs, o.isSome) ∧
    (lcStreamDeclNames acc.names rs).Nodup ∧
    (∀ r ∈ rs, lcRecordSafe r = true)

/-- Clause (b): Exact bidirectional soundness of exported axioms against `allowlist` and
    `lcAlwaysForbiddenAxioms`. -/
def LcAxiomAllowlistSpec : Prop :=
  ∀ (allowlist : List String) (rs : List LcRecord) (acc : LcAcc) (insp : LcInspection),
    lcRunStream rs = some acc →
    lcInspectStream allowlist rs = some insp →
    (∀ (nameIdx : ℕ) (lps : List ℕ) (tIdx : Option ℕ) (safe : Bool),
      LcRecord.decl LcDeclKind.kAxiom nameIdx lps tIdx safe ∈ rs →
      ∃ name : String,
        acc.names nameIdx = some name ∧
        name ∈ insp.axioms ∧
        name ∈ allowlist ∧
        name ∉ lcAlwaysForbiddenAxioms) ∧
    (∀ name ∈ insp.axioms,
      name ∈ allowlist ∧
      name ∉ lcAlwaysForbiddenAxioms ∧
      ∃ (nameIdx : ℕ) (lps : List ℕ) (tIdx : Option ℕ),
        LcRecord.decl LcDeclKind.kAxiom nameIdx lps tIdx true ∈ rs ∧
        acc.names nameIdx = some name)

/-- Clauses (c) & (d): Unique safe guard theorem `swarm_verify_guard` (`thm`, `levelParams = []`),
    unique safe target proposition `SwarmVerifyTarget.statementProp` (`def`, `levelParams = []`),
    and unambiguous final-DAG kernel type resolution matching `insp.guardIsDisproof`. -/
def LcGuardAndDagResolutionSpec : Prop :=
  ∀ (allowlist : List String) (rs : List LcRecord) (acc : LcAcc) (insp : LcInspection),
    lcRunStream rs = some acc →
    lcInspectStream allowlist rs = some insp →
    (∃ (guardNameIdx guardTypeIdx : ℕ),
      LcRecord.decl LcDeclKind.kThm guardNameIdx [] (some guardTypeIdx) true ∈ rs ∧
      acc.names guardNameIdx = some lcGuardTheorem ∧
      (lcStreamDeclNames acc.names rs).count (some lcGuardTheorem) = 1 ∧
      (∀ (k : LcDeclKind) (ni : ℕ) (lps : List ℕ) (ti : Option ℕ) (safe : Bool),
        LcRecord.decl k ni lps ti safe ∈ rs → acc.names ni = some lcGuardTheorem →
        k = LcDeclKind.kThm ∧ ni = guardNameIdx ∧ lps = [] ∧ ti = some guardTypeIdx ∧ safe = true) ∧
      (∀ (bs : Bool) (items : List (ℕ × Bool)) (p : ℕ × Bool),
        LcRecord.inductiveRec bs items ∈ rs → p ∈ items → acc.names p.1 ≠ some lcGuardTheorem) ∧
      (∀ (e : LcResolvedExpr),
        LcResolvesInStream rs acc.names guardTypeIdx e ↔
          e = lcExpectedGuardExpr insp.guardIsDisproof)) ∧
    (∃ (targetNameIdx : ℕ) (targetTypeIdx : Option ℕ),
      LcRecord.decl LcDeclKind.kDef targetNameIdx [] targetTypeIdx true ∈ rs ∧
      acc.names targetNameIdx = some lcTargetStatementProp ∧
      (lcStreamDeclNames acc.names rs).count (some lcTargetStatementProp) = 1 ∧
      (∀ (k : LcDeclKind) (ni : ℕ) (lps : List ℕ) (ti : Option ℕ) (safe : Bool),
        LcRecord.decl k ni lps ti safe ∈ rs → acc.names ni = some lcTargetStatementProp →
        k = LcDeclKind.kDef ∧ ni = targetNameIdx ∧ lps = [] ∧ ti = targetTypeIdx ∧ safe = true) ∧
      (∀ (bs : Bool) (items : List (ℕ × Bool)) (p : ℕ × Bool),
        LcRecord.inductiveRec bs items ∈ rs → p ∈ items → acc.names p.1 ≠ some lcTargetStatementProp))

/-- Universal bidirectional Stage B soundness specification for `lean-check`'s
    patched `ExportAccumulator` across all arbitrary finite NDJSON record streams. -/
def statementProp : Prop :=
  LcNonShadowingSpec ∧ LcAxiomAllowlistSpec ∧ LcGuardAndDagResolutionSpec
