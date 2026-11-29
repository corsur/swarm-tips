-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.List.Basic
import Mathlib.Data.List.Nodup
import Mathlib.Data.List.Count

private def lcGuardTheoremW : String := "swarm_verify_guard"
private def lcTargetStatementPropW : String := "SwarmVerifyTarget.statementProp"
private def lcAlwaysForbiddenAxiomsW : List String :=
  ["sorryAx", "Lean.ofReduceBool", "Lean.trustCompiler"]

private inductive LcDeclKindW where
  | kAxiom | kDef | kThm | kOpaque | kQuot

private def lcDeclKindEqW : LcDeclKindW → LcDeclKindW → Bool
  | .kAxiom, .kAxiom => true
  | .kDef, .kDef => true
  | .kThm, .kThm => true
  | .kOpaque, .kOpaque => true
  | .kQuot, .kQuot => true
  | _, _ => false

private inductive LcExprPayloadW where
  | constExpr (nameIdx : ℕ) (us : List ℕ)
  | appExpr (fnIdx argIdx : ℕ)
  | otherExpr

private inductive LcRecordW where
  | nameStr (idx pre : ℕ) (part : String)
  | nameNum (idx pre : ℕ) (numStr : String)
  | level (il : ℕ)
  | expr (ie : ℕ) (payload : LcExprPayloadW)
  | decl (kind : LcDeclKindW) (nameIdx : ℕ) (levelParams : List ℕ)
      (typeIdx : Option ℕ) (isSafe : Bool)
  | inductiveRec (blockSafe : Bool) (items : List (ℕ × Bool))

private structure LcAccW where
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

private structure LcInspectionW where
  axioms : List String
  declarationCount : ℕ
  hasGuardTheorem : Bool
  hasTargetProp : Bool
  guardIsDisproof : Bool

private def lcAccInitW : LcAccW :=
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

private def lcJoinNameW (parent part : String) : String :=
  if parent == "" then part else parent ++ "." ++ part

private def lcStepInductiveItemW (acc : LcAccW) (item : ℕ × Bool) : Option LcAccW :=
  match acc.names item.1 with
  | none => none
  | some name =>
    if name == lcGuardTheoremW || name == lcTargetStatementPropW then none
    else if !item.2 then none
    else if name ∈ acc.seenDeclNames then none
    else
      some { acc with
        seenDeclNames := name :: acc.seenDeclNames
        declarationCount := acc.declarationCount + 1 }

private def lcStepInductiveItemsW : LcAccW → List (ℕ × Bool) → Option LcAccW
  | acc, [] => some acc
  | acc, item :: rest =>
    match lcStepInductiveItemW acc item with
    | none => none
    | some acc' => lcStepInductiveItemsW acc' rest

private def lcStepRecordW (acc : LcAccW) (rec : LcRecordW) : Option LcAccW :=
  match rec with
  | .nameStr idx pre part =>
    if (acc.names idx).isSome then none
    else
      match acc.names pre with
      | none => none
      | some parent =>
        let full := lcJoinNameW parent part
        some { acc with names := fun k => if k = idx then some full else acc.names k }
  | .nameNum idx pre numStr =>
    if (acc.names idx).isSome then none
    else if numStr == "" then none
    else
      match acc.names pre with
      | none => none
      | some parent =>
        let full := lcJoinNameW parent numStr
        some { acc with names := fun k => if k = idx then some full else acc.names k }
  | .level il =>
    if il ∈ acc.seenLevelIds then none
    else some { acc with seenLevelIds := il :: acc.seenLevelIds }
  | .expr ie payload =>
    if ie ∈ acc.seenExprIds then none
    else
      let acc1 := { acc with seenExprIds := ie :: acc.seenExprIds }
      match payload with
      | .constExpr nameIdx us =>
        match acc1.names nameIdx with
        | none => none
        | some name =>
          if us.isEmpty then
            if name == lcTargetStatementPropW then
              some { acc1 with targetPropExprIds := ie :: acc1.targetPropExprIds }
            else if name == "Not" then
              some { acc1 with notConstExprIds := ie :: acc1.notConstExprIds }
            else some acc1
          else some acc1
      | .appExpr fnIdx argIdx =>
        if fnIdx ∈ acc1.notConstExprIds && argIdx ∈ acc1.targetPropExprIds then
          some { acc1 with negatedTargetExprIds := ie :: acc1.negatedTargetExprIds }
        else some acc1
      | .otherExpr => some acc1
  | .decl kind nameIdx levelParams typeIdx isSafe =>
    match acc.names nameIdx with
    | none => none
    | some name =>
      if !isSafe then none
      else if name == lcGuardTheoremW then
        if !lcDeclKindEqW kind .kThm then none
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
            else none
      else if name == lcTargetStatementPropW then
        if !lcDeclKindEqW kind .kDef then none
        else if acc.hasTargetProp then none
        else if !levelParams.isEmpty then none
        else if name ∈ acc.seenDeclNames then none
        else
          some { acc with
            hasTargetProp := true
            seenDeclNames := name :: acc.seenDeclNames
            declarationCount := acc.declarationCount + 1 }
      else if name ∈ acc.seenDeclNames then none
      else
        let axioms' := if lcDeclKindEqW kind .kAxiom then acc.axioms ++ [name] else acc.axioms
        some { acc with
          seenDeclNames := name :: acc.seenDeclNames
          declarationCount := acc.declarationCount + 1
          axioms := axioms' }
  | .inductiveRec blockSafe items =>
    if !blockSafe then none
    else lcStepInductiveItemsW acc items

private def lcRunStreamFromW (acc : LcAccW) : List LcRecordW → Option LcAccW
  | [] => some acc
  | r :: rs =>
    match lcStepRecordW acc r with
    | none => none
    | some acc' => lcRunStreamFromW acc' rs

private def lcRunStreamW (rs : List LcRecordW) : Option LcAccW :=
  lcRunStreamFromW lcAccInitW rs

private def lcInspectStreamW (allowlist : List String) (rs : List LcRecordW) :
    Option LcInspectionW :=
  match lcRunStreamW rs with
  | none => none
  | some acc =>
    if allowlist.isEmpty then none
    else if acc.axioms.any (fun ax => ax ∈ lcAlwaysForbiddenAxiomsW || !(ax ∈ allowlist)) then none
    else if !acc.hasGuardTheorem then none
    else if !acc.hasTargetProp then none
    else if acc.declarationCount == 0 then none
    else
      some { axioms := acc.axioms
             declarationCount := acc.declarationCount
             hasGuardTheorem := acc.hasGuardTheorem
             hasTargetProp := acc.hasTargetProp
             guardIsDisproof := acc.guardIsDisproof }

private inductive LcResolvedExprW where
  | const (name : String) (us : List ℕ)
  | app (fn arg : LcResolvedExprW)
  | other

private inductive LcResolvesInStreamW (rs : List LcRecordW) (finalNames : ℕ → Option String) :
    ℕ → LcResolvedExprW → Prop where
  | const (ie nameIdx : ℕ) (us : List ℕ) (name : String)
      (hmem : LcRecordW.expr ie (LcExprPayloadW.constExpr nameIdx us) ∈ rs)
      (hname : finalNames nameIdx = some name) :
      LcResolvesInStreamW rs finalNames ie (LcResolvedExprW.const name us)
  | app (ie fnIdx argIdx : ℕ) (fnE argE : LcResolvedExprW)
      (hmem : LcRecordW.expr ie (LcExprPayloadW.appExpr fnIdx argIdx) ∈ rs)
      (hfn : LcResolvesInStreamW rs finalNames fnIdx fnE)
      (harg : LcResolvesInStreamW rs finalNames argIdx argE) :
      LcResolvesInStreamW rs finalNames ie (LcResolvedExprW.app fnE argE)
  | other (ie : ℕ)
      (hmem : LcRecordW.expr ie LcExprPayloadW.otherExpr ∈ rs) :
      LcResolvesInStreamW rs finalNames ie LcResolvedExprW.other

private def witnessAllow : List String := ["propext", "Classical.choice", "Quot.sound"]

private def posStream : List LcRecordW :=
  [ .nameStr 1 0 "SwarmVerifyTarget",
    .nameStr 2 1 "statementProp",
    .nameStr 3 0 "swarm_verify_guard",
    .nameStr 4 0 "propext",
    .level 1,
    .expr 10 (.constExpr 2 []),
    .decl .kAxiom 4 [] none true,
    .decl .kDef 2 [] none true,
    .decl .kThm 3 [] (some 10) true ]

private def dispStream : List LcRecordW :=
  [ .nameStr 1 0 "SwarmVerifyTarget",
    .nameStr 2 1 "statementProp",
    .nameStr 3 0 "Not",
    .nameStr 4 0 "swarm_verify_guard",
    .expr 10 (.constExpr 2 []),
    .expr 11 (.constExpr 3 []),
    .expr 12 (.appExpr 11 10),
    .decl .kDef 2 [] none true,
    .decl .kThm 4 [] (some 12) true ]

private def attackShadowExprStream : List LcRecordW :=
  posStream ++ [.expr 10 .otherExpr]

private def attackShadowLevelStream : List LcRecordW :=
  .level 0 :: posStream

private def attackForbiddenAxiomStream : List LcRecordW :=
  posStream ++ [.nameStr 9 0 "sorryAx", .decl .kAxiom 9 [] none true]

private def attackDupDeclStream : List LcRecordW :=
  posStream ++ [.nameStr 9 0 "propext", .decl .kDef 9 [] none true]

/-- Machine-checked non-vacuity witness for `bidir-software-fv-lean-check-ndjson-dag-soundness.lean`:
    proves both positive (`guardIsDisproof = false`) and disproof (`guardIsDisproof = true`)
    streams are accepted by `lcInspectStream`, resolve unambiguously in `LcResolvesInStream`,
    and that shadowed `"ie"`/`"il"`, forbidden-axiom smuggling, and duplicate declarations are
    all rejected (`= none`). -/
theorem nonvacuous_lean_check_ndjson_dag_soundness :
    (∃ acc insp,
      lcRunStreamW posStream = some acc ∧
      lcInspectStreamW witnessAllow posStream = some insp ∧
      insp.guardIsDisproof = false ∧
      insp.axioms = ["propext"] ∧
      LcResolvesInStreamW posStream acc.names 10
        (LcResolvedExprW.const lcTargetStatementPropW [])) ∧
    (∃ acc insp,
      lcRunStreamW dispStream = some acc ∧
      lcInspectStreamW witnessAllow dispStream = some insp ∧
      insp.guardIsDisproof = true ∧
      LcResolvesInStreamW dispStream acc.names 12
        (LcResolvedExprW.app
          (LcResolvedExprW.const "Not" [])
          (LcResolvedExprW.const lcTargetStatementPropW []))) ∧
    lcInspectStreamW witnessAllow attackShadowExprStream = none ∧
    lcInspectStreamW witnessAllow attackShadowLevelStream = none ∧
    lcInspectStreamW ("sorryAx" :: witnessAllow) attackForbiddenAxiomStream = none ∧
    lcInspectStreamW witnessAllow attackDupDeclStream = none := by
  refine ⟨?_, ?_, rfl, rfl, rfl, rfl⟩
  · cases hrun : lcRunStreamW posStream with
    | none => simp [posStream, lcRunStreamW, lcRunStreamFromW, lcStepRecordW, lcAccInitW,
                    lcJoinNameW, lcTargetStatementPropW, lcGuardTheoremW, lcDeclKindEqW] at hrun
    | some acc =>
      refine ⟨acc,
        { axioms := ["propext"], declarationCount := 3, hasGuardTheorem := true,
          hasTargetProp := true, guardIsDisproof := false },
        rfl, rfl, rfl, rfl, ?_⟩
      apply LcResolvesInStreamW.const 10 2 [] lcTargetStatementPropW
      · simp [posStream]
      · have h2 : acc.names 2 = some lcTargetStatementPropW := by
          simp [posStream, lcRunStreamW, lcRunStreamFromW, lcStepRecordW, lcAccInitW,
                lcJoinNameW, lcTargetStatementPropW, lcGuardTheoremW, lcDeclKindEqW] at hrun
          subst hrun
          rfl
        exact h2
  · cases hrun : lcRunStreamW dispStream with
    | none => simp [dispStream, lcRunStreamW, lcRunStreamFromW, lcStepRecordW, lcAccInitW,
                    lcJoinNameW, lcTargetStatementPropW, lcGuardTheoremW, lcDeclKindEqW] at hrun
    | some acc =>
      refine ⟨acc,
        { axioms := [], declarationCount := 2, hasGuardTheorem := true,
          hasTargetProp := true, guardIsDisproof := true },
        rfl, rfl, rfl, ?_⟩
      have hacc : acc.names 2 = some lcTargetStatementPropW ∧ acc.names 3 = some "Not" := by
        simp [dispStream, lcRunStreamW, lcRunStreamFromW, lcStepRecordW, lcAccInitW,
              lcJoinNameW, lcTargetStatementPropW, lcGuardTheoremW, lcDeclKindEqW] at hrun
        subst hrun
        exact ⟨rfl, rfl⟩
      apply LcResolvesInStreamW.app 12 11 10
      · simp [dispStream]
      · exact LcResolvesInStreamW.const 11 3 [] "Not" (by simp [dispStream]) hacc.2
      · exact LcResolvesInStreamW.const 10 2 [] lcTargetStatementPropW (by simp [dispStream]) hacc.1
