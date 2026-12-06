import Lean
import Compiler.SolidityImport.Import
import Compiler.SolidityImport.Coverage

open Lean Meta Elab Command
open Compiler.CompilationModel
open Compiler.CompilationModel.SolidityImport

private def escapeLeanStr (s : String) : String :=
  reprStr s

private def renderOptNat : Option Nat → String
  | none => "none"
  | some n => s!"some {n}"

private def renderList (xs : List String) : String :=
  "[" ++ String.intercalate ", " xs ++ "]"

private def renderListLines (indent : String) (xs : List String) : String :=
  if xs.isEmpty then "[]"
  else
    "[\n" ++ String.intercalate ",\n" (xs.map fun x => indent ++ x) ++ "\n" ++ (indent.dropEnd 2).toString ++ "]"

private partial def renderExpr : Compiler.CompilationModel.Expr → Except String String
  | .calldatasize => pure ".calldatasize"
  | .shl a b => return s!"(.shl {← renderExpr a} {← renderExpr b})"
  | .shr a b => return s!"(.shr {← renderExpr a} {← renderExpr b})"
  | .keccak256 a b => return s!"(.keccak256 {← renderExpr a} {← renderExpr b})"
  | .mload a => return s!"(.mload {← renderExpr a})"
  | .tload a => return s!"(.tload {← renderExpr a})"
  | .slt a b => return s!"(.slt {← renderExpr a} {← renderExpr b})"
  | .sgt a b => return s!"(.sgt {← renderExpr a} {← renderExpr b})"
  | .sdiv a b => return s!"(.sdiv {← renderExpr a} {← renderExpr b})"
  | .smod a b => return s!"(.smod {← renderExpr a} {← renderExpr b})"
  | .sar a b => return s!"(.sar {← renderExpr a} {← renderExpr b})"
  | .byte a b => return s!"(.byte {← renderExpr a} {← renderExpr b})"
  | .signextend a b => return s!"(.signextend {← renderExpr a} {← renderExpr b})"
  | .calldataload a => return s!"(.calldataload {← renderExpr a})"
  | .literal n => pure s!"(.literal {n})"
  | .localVar x => pure s!"(.localVar {escapeLeanStr x})"
  | .storage x => pure s!"(.storage {escapeLeanStr x})"
  | .param x => pure s!"(.param {escapeLeanStr x})"
  | .blockTimestamp => pure ".blockTimestamp"
  | .blockNumber => pure ".blockNumber"
  | .chainid => pure ".chainid"
  | .caller => pure ".caller"
  | .contractAddress => pure ".contractAddress"
  | .selfBalance => pure ".selfBalance"
  | .txOrigin => pure ".txOrigin"
  | .baseFee => pure ".baseFee"
  | .gasPrice => pure ".gasPrice"
  | .msgValue => pure ".msgValue"
  | .structMember f k x => return s!"(.structMember {escapeLeanStr f} {← renderExpr k} {escapeLeanStr x})"
  | .structMember2 f k1 k2 x => return s!"(.structMember2 {escapeLeanStr f} {← renderExpr k1} {← renderExpr k2} {escapeLeanStr x})"
  | .storageArrayElement f i => return s!"(.storageArrayElement {escapeLeanStr f} {← renderExpr i})"
  | .add a b => return s!"(.add {← renderExpr a} {← renderExpr b})"
  | .sub a b => return s!"(.sub {← renderExpr a} {← renderExpr b})"
  | .mul a b => return s!"(.mul {← renderExpr a} {← renderExpr b})"
  | .div a b => return s!"(.div {← renderExpr a} {← renderExpr b})"
  | .mod a b => return s!"(.mod {← renderExpr a} {← renderExpr b})"
  | .bitAnd a b => return s!"(.bitAnd {← renderExpr a} {← renderExpr b})"
  | .bitOr a b => return s!"(.bitOr {← renderExpr a} {← renderExpr b})"
  | .bitXor a b => return s!"(.bitXor {← renderExpr a} {← renderExpr b})"
  | .bitNot a => return s!"(.bitNot {← renderExpr a})"
  | .externalCall name [base, exponent] =>
      return s!"(.externalCall {escapeLeanStr name} [{← renderExpr base}, {← renderExpr exponent}])"
  | .eq a b => return s!"(.eq {← renderExpr a} {← renderExpr b})"
  | .lt a b => return s!"(.lt {← renderExpr a} {← renderExpr b})"
  | .gt a b => return s!"(.gt {← renderExpr a} {← renderExpr b})"
  | .le a b => return s!"(.le {← renderExpr a} {← renderExpr b})"
  | .ge a b => return s!"(.ge {← renderExpr a} {← renderExpr b})"
  | .logicalNot a => return s!"(.logicalNot {← renderExpr a})"
  | .immutable name => pure s!"(.immutable {escapeLeanStr name})"
  | .returndataSize => pure ".returndataSize"
  | .constructorArg idx => pure s!"(.constructorArg {idx})"
  | e => throw s!"unsupported expr in compact printer: {repr e}"

private def renderPanic : Verity.Core.PanicCode → String
  | .arithmeticOverflow => ".arithmeticOverflow"
  | .divisionByZero => ".divisionByZero"

private def renderEcmModule (m : Compiler.ECM.ExternalCallModule) : Except String String :=
  match m.byteTransport with
  | some (.staticUint256 r sel n) =>
      if m == Compiler.ECM.SolidityStaticCall.uint256Module r sel n then
        pure s!"(Compiler.ECM.SolidityStaticCall.uint256Module {escapeLeanStr r} {sel} {n})"
      else throw "ECM metadata mismatch (staticUint256)"
  | some (.staticBool r sel n) =>
      if m == Compiler.ECM.SolidityStaticCall.boolModule r sel n then
        pure s!"(Compiler.ECM.SolidityStaticCall.boolModule {escapeLeanStr r} {sel} {n})"
      else throw "ECM metadata mismatch (staticBool)"
  | some (.staticBytesUint256 r sel) =>
      if m == Compiler.ECM.SolidityStaticCall.bytesUint256Module r sel then
        pure s!"(Compiler.ECM.SolidityStaticCall.bytesUint256Module {escapeLeanStr r} {sel})"
      else throw "ECM metadata mismatch (staticBytesUint256)"
  | some (.staticBytesBool r sel) =>
      if m == Compiler.ECM.SolidityStaticCall.bytesBoolModule r sel then
        pure s!"(Compiler.ECM.SolidityStaticCall.bytesBoolModule {escapeLeanStr r} {sel})"
      else throw "ECM metadata mismatch (staticBytesBool)"
  | some (.create2 r) =>
      if m == Compiler.ECM.SolidityCreate2.module r then
        pure s!"(Compiler.ECM.SolidityCreate2.module {escapeLeanStr r})"
      else throw "ECM metadata mismatch (create2)"
  | some (.create2Dynamic r) =>
      if m == Compiler.ECM.SolidityCreate2Dynamic.module r then
        pure s!"(Compiler.ECM.SolidityCreate2Dynamic.module {escapeLeanStr r})"
      else throw "ECM metadata mismatch (create2Dynamic)"
  | some (.log ev tc) =>
      if m == Compiler.ECM.SolidityLog.module ev tc then
        pure s!"(Compiler.ECM.SolidityLog.module {escapeLeanStr ev} {tc})"
      else throw "ECM metadata mismatch (log)"
  | some (.optionalBoolCall r sel n) =>
      if m == Compiler.ECM.SolidityLowLevelCall.optionalBoolModule r sel n then
        pure s!"(Compiler.ECM.SolidityLowLevelCall.optionalBoolModule {escapeLeanStr r} {sel} {n})"
      else throw "ECM metadata mismatch (optionalBoolCall)"
  | some (.callBytesUint256 r sel) =>
      if m == Compiler.ECM.SolidityLowLevelCall.bytesUint256Module r sel then
        pure s!"(Compiler.ECM.SolidityLowLevelCall.bytesUint256Module {escapeLeanStr r} {sel})"
      else throw "ECM metadata mismatch (callBytesUint256)"
  | some (.callBytesBool r sel) =>
      if m == Compiler.ECM.SolidityLowLevelCall.bytesBoolModule r sel then
        pure s!"(Compiler.ECM.SolidityLowLevelCall.bytesBoolModule {escapeLeanStr r} {sel})"
      else throw "ECM metadata mismatch (callBytesBool)"
  | some (.extCodeSize r) =>
      if m == Compiler.ECM.SolidityExtCodeSize.module r then
        pure s!"(Compiler.ECM.SolidityExtCodeSize.module {escapeLeanStr r})"
      else throw "ECM metadata mismatch (extCodeSize)"
  | some (.extCodeHash r) =>
      if m == Compiler.ECM.SolidityExtCodeHash.module r then
        pure s!"(Compiler.ECM.SolidityExtCodeHash.module {escapeLeanStr r})"
      else throw "ECM metadata mismatch (extCodeHash)"
  | some (.extCodeCopy r) =>
      if m == Compiler.ECM.SolidityExtCodeCopy.module r then
        pure s!"(Compiler.ECM.SolidityExtCodeCopy.module {escapeLeanStr r})"
      else throw "ECM metadata mismatch (extCodeCopy)"
  | some .returnMemory =>
      if m == Compiler.ECM.SolidityReturnMemory.module then
        pure "Compiler.ECM.SolidityReturnMemory.module"
      else throw "ECM metadata mismatch (returnMemory)"
  | some .revertMemory =>
      if m == Compiler.ECM.SolidityRevertMemory.module then
        pure "Compiler.ECM.SolidityRevertMemory.module"
      else throw "ECM metadata mismatch (revertMemory)"
  | some (.yulMemoryCall isStatic r) =>
      if m == Compiler.ECM.YulMemoryCall.module isStatic r then
        pure s!"(Compiler.ECM.YulMemoryCall.module {isStatic} {escapeLeanStr r})"
      else throw "ECM metadata mismatch (yulMemoryCall)"
  | some (.yulMemoryValueCall r) =>
      if m == Compiler.ECM.YulMemoryValueCall.module r then
        pure s!"(Compiler.ECM.YulMemoryValueCall.module {escapeLeanStr r})"
      else throw "ECM metadata mismatch (yulMemoryValueCall)"
  | some (.yulMemoryDelegateCall r) =>
      if m == Compiler.ECM.YulMemoryDelegateCall.module r then
        pure s!"(Compiler.ECM.YulMemoryDelegateCall.module {escapeLeanStr r})"
      else throw "ECM metadata mismatch (yulMemoryDelegateCall)"
  | none => throw "opaque ECM cannot be printed"

private partial def renderStmt : Stmt → Except String String
  | .revertEmpty => pure ".revertEmpty"
  | .ecm mod args => do
      let ms ← renderEcmModule mod
      let as ← args.mapM renderExpr
      pure s!".ecm {ms} {renderList as}"
  | .mstore o v => return s!".mstore {← renderExpr o} {← renderExpr v}"
  | .tstore o v => return s!".tstore {← renderExpr o} {← renderExpr v}"
  | .calldatacopy d s z => return s!".calldatacopy {← renderExpr d} {← renderExpr s} {← renderExpr z}"
  | .returndataCopy d s z => return s!".returndataCopy {← renderExpr d} {← renderExpr s} {← renderExpr z}"
  | .panicCode c => return s!".panicCode {← renderExpr c}"
  | .forEach n c b => do
      let bs ← b.mapM renderStmt
      pure s!".forEach {escapeLeanStr n} {← renderExpr c} {renderList bs}"
  | .forEachWhile n c g b => do
      let bs ← b.mapM renderStmt
      pure s!".forEachWhile {escapeLeanStr n} {← renderExpr c} {← renderExpr g} {renderList bs}"
  | .letVar x v => return s!".letVar {escapeLeanStr x} {← renderExpr v}"
  | .setStorage x v => return s!".setStorage {escapeLeanStr x} {← renderExpr v}"
  | .setStorageArrayElement f i v => return s!".setStorageArrayElement {escapeLeanStr f} {← renderExpr i} {← renderExpr v}"
  | .setStructMember f k x v => return s!".setStructMember {escapeLeanStr f} {← renderExpr k} {escapeLeanStr x} {← renderExpr v}"
  | .setStructMember2 f k1 k2 x v => return s!".setStructMember2 {escapeLeanStr f} {← renderExpr k1} {← renderExpr k2} {escapeLeanStr x} {← renderExpr v}"
  | .assignVar x v => return s!".assignVar {escapeLeanStr x} {← renderExpr v}"
  | .ite c t e => do
      let ts ← t.mapM renderStmt
      let es ← e.mapM renderStmt
      pure s!".ite {← renderExpr c} {renderList ts} {renderList es}"
  | .panic p => pure s!".panic {renderPanic p}"
  | .require c msg => return s!".require {← renderExpr c} {escapeLeanStr msg}"
  | .requireError c name args => do
      let as ← args.mapM renderExpr
      pure s!".requireError {← renderExpr c} {escapeLeanStr name} {renderList as}"
  | .revertReturndata => pure ".revertReturndata"
  | .revertMemory o s => return s!".revertMemory {← renderExpr o} {← renderExpr s}"
  | .stop => pure ".stop"
  | .emit name args => do
      let as ← args.mapM renderExpr
      pure s!".emit {escapeLeanStr name} {renderList as}"
  | .returnValues vs => do
      let rs ← vs.mapM renderExpr
      pure s!".returnValues {renderList rs}"
  | .returnBytes name => pure s!".returnBytes {escapeLeanStr name}"
  | .setImmutable name v => return s!".setImmutable {escapeLeanStr name} {← renderExpr v}"
  | _ => throw "unsupported stmt in compact printer"

private def renderKey : MappingKeyType → String
  | .bytes32 => ".bytes32"
  | .address => ".address"
  | .uint256 => ".uint256"

private def renderPacked : Option PackedBits → String
  | none => "none"
  | some p => s!"some \{ offset := {p.offset}, width := {p.width} }"

private def renderMember (s : StructMember) : Except String String := do
  let ty ← match s.ty with
    | .uint256 => pure ".uint256"
    | .uint16 => pure ".uint16"
    | t => throw s!"unsupported StructMemberType: {repr t}"
  pure s!"\{ name := {escapeLeanStr s.name}, ty := {ty}, wordOffset := {s.wordOffset}, packed := {renderPacked s.packed} }"

private def renderField (f : Field) : Except String String := do
  unless f.aliasSlots.isEmpty do
    throw s!"field {f.name} has aliasSlots"
  let ty ← match f.ty with
    | .uint256 => pure ".uint256"
    | .mappingStruct k ms => do
        let rms ← ms.mapM renderMember
        pure s!".mappingStruct {renderKey k} {renderList rms}"
    | .mappingStruct2 k1 k2 ms => do
        let rms ← ms.mapM renderMember
        pure s!".mappingStruct2 {renderKey k1} {renderKey k2} {renderList rms}"
    | t => throw s!"unsupported FieldType: {repr t}"
  pure s!"\{ name := {escapeLeanStr f.name}, ty := {ty}, slot := {renderOptNat f.slot}, isTransient := {f.isTransient}, packedBits := {renderPacked f.packedBits} }"

private partial def renderParamType : ParamType → Except String String
  | .uint256 => pure ".uint256"
  | .int256 => pure ".int256"
  | .address => pure ".address"
  | .bytes32 => pure ".bytes32"
  | .bytes => pure ".bytes"
  | .string => pure ".string"
  | .bool => pure ".bool"
  | .uintN n => pure s!"(.uintN {n})"
  | .intN n => pure s!"(.intN {n})"
  | .bytesN n => pure s!"(.bytesN {n})"
  | .array elem => return s!"(.array {← renderParamType elem})"
  | .tuple ts => do
      let rts ← ts.mapM renderParamType
      pure s!"(.tuple {renderList rts})"
  | .fixedArray elem n => return s!"(.fixedArray {← renderParamType elem} {n})"
  | t => throw s!"unsupported ParamType: {repr t}"

private def renderParam (p : Param) : Except String String := do
  pure s!"\{ name := {escapeLeanStr p.name}, ty := {← renderParamType p.ty} }"

private def renderProofStatus : Compiler.ProofStatus → String
  | .proved => ".proved"
  | .assumed => ".assumed"
  | .unchecked => ".unchecked"

private def renderObligation (o : LocalObligation) : String :=
  s!"\{ name := {escapeLeanStr o.name}, obligation := {escapeLeanStr o.obligation}, proofStatus := {renderProofStatus o.proofStatus} }"

private def renderFunction (f : FunctionSpec) : Except String String := do
  let abiDec := match f.abiDecoding with
    | .standard => ".standard"
    | .explicitPrelude => ".explicitPrelude"
  let ps ← f.params.mapM renderParam
  let rets ← f.returns.mapM renderParamType
  let body ← f.body.mapM renderStmt
  let obls := f.localObligations.map renderObligation
  let fields : List String := [
    s!"name := {escapeLeanStr f.name}",
    s!"params := {renderList ps}",
    s!"abiDecoding := {abiDec}",
    "returnType := none",
    s!"returns := {renderList rets}",
    s!"isView := {f.isView}",
    s!"allowPostInteractionWrites := {f.allowPostInteractionWrites}",
    s!"reentrancyTrusted := {f.reentrancyTrusted}",
    s!"reentrancyAdversarial := {f.reentrancyAdversarial}",
    s!"body := {renderListLines "      " body}",
    s!"localObligations := {renderList obls}"
  ]
  pure ("{\n    " ++ String.intercalate ",\n    " fields ++ "\n  }")

private def renderModelCompact (model : CompilationModel) (digest : String) (defPrefix : String)
    (imports : List String) : Except String String := do
  let mut lines : Array String := #[]
  for imp in imports do
    lines := lines.push s!"import {imp}"
  lines := lines.push ""
  lines := lines.push s!"-- Auto-generated pure zero-IO Verity CompilationModel for {model.name}."
  lines := lines.push "-- Pure AST representation; zero external compiler calls, zero IO, zero trust assumptions."
  lines := lines.push ""
  lines := lines.push s!"def {defPrefix}SourceDigest : String :=\n  {escapeLeanStr digest}"
  lines := lines.push ""
  let events ← model.events.mapM fun ev => do
    let ps ← ev.params.mapM fun p => do
      let k := match p.kind with | .indexed => ".indexed" | .unindexed => ".unindexed"
      pure s!"\{ name := {escapeLeanStr p.name}, ty := {← renderParamType p.ty}, kind := {k} }"
    pure s!"\{ name := {escapeLeanStr ev.name}, params := {renderList ps} }"
  let errors ← model.errors.mapM fun err => do
    let ps ← err.params.mapM renderParamType
    pure s!"\{ name := {escapeLeanStr err.name}, params := {renderList ps} }"
  let immutables ← model.immutables.mapM fun imm => do
    pure s!"\{ name := {escapeLeanStr imm.name}, ty := {← renderParamType imm.ty}, init := {← renderExpr imm.init} }"
  let ctorStr ← match model.constructor with
    | none => pure "none"
    | some c => do
        let ps ← c.params.mapM renderParam
        let bs ← c.body.mapM renderStmt
        pure s!"some \{ params := {renderList ps}, body := {renderList bs} }"
  let fields ← model.fields.mapM renderField
  let fnRefs ← model.functions.mapM renderFunction
  let modelBody :=
    "{\n" ++
    s!"  name := {escapeLeanStr model.name},\n" ++
    s!"  constructor := {ctorStr},\n" ++
    s!"  immutables := {renderListLines "    " immutables},\n" ++
    s!"  errors := {renderListLines "    " errors},\n" ++
    s!"  events := {renderListLines "    " events},\n" ++
    s!"  fields := {renderListLines "    " fields},\n" ++
    s!"  functions := {renderListLines "    " fnRefs}\n" ++
    "}"
  lines := lines.push s!"def {defPrefix}Model : Compiler.CompilationModel.CompilationModel :=\n{modelBody}"
  pure (String.intercalate "\n" lines.toList ++ "\n")

private structure DumpConfig where
  verityRoot : Option System.FilePath := none
  evmRoot : Option System.FilePath := none
  entry : Option String := none
  contract : Option String := none
  defPrefix : Option String := none
  outPath : Option System.FilePath := none
  solc : String := "0.8.30+commit.73712a01"
  evmVersion : String := "prague"
  viaIR : Bool := true
  optimizerRuns : Option Nat := some 200
  bytecodeHash : String := "ipfs"

private def parseBoolFlag (flag val : String) : Except String Bool :=
  match val with
  | "true" => pure true
  | "false" => pure false
  | other => throw s!"invalid boolean value `{other}` for {flag} (expected `true` or `false`)"

private def parseArgs (args : List String) : Except String DumpConfig := do
  let rec loop (rest : List String) (cfg : DumpConfig) : Except String DumpConfig :=
    match rest with
    | [] => pure cfg
    | "--verity-root" :: v :: tl => loop tl { cfg with verityRoot := some (System.FilePath.mk v) }
    | "--evm-root" :: v :: tl => loop tl { cfg with evmRoot := some (System.FilePath.mk v) }
    | "--entry" :: v :: tl => loop tl { cfg with entry := some v }
    | "--contract" :: v :: tl => loop tl { cfg with contract := some v }
    | "--def-prefix" :: v :: tl => loop tl { cfg with defPrefix := some v }
    | "--out" :: v :: tl => loop tl { cfg with outPath := some (System.FilePath.mk v) }
    | "--solc" :: v :: tl => loop tl { cfg with solc := v }
    | "--evm-version" :: v :: tl => loop tl { cfg with evmVersion := v }
    | "--via-ir" :: v :: tl => do
        let b ← parseBoolFlag "--via-ir" v
        loop tl { cfg with viaIR := b }
    | "--optimizer-runs" :: v :: tl =>
        match v.toNat? with
        | some n => loop tl { cfg with optimizerRuns := some n }
        | none => throw s!"invalid integer value `{v}` for --optimizer-runs"
    | "--bytecode-hash" :: v :: tl => loop tl { cfg with bytecodeHash := v }
    | flag :: [] => throw s!"missing value for flag `{flag}`"
    | other :: _ => throw s!"unexpected argument `{other}`"
  loop args {}

def main (args : List String) : IO Unit := do
  let cfg ← IO.ofExcept <| parseArgs args
  let verityRoot ← match cfg.verityRoot with
    | some p => pure p
    | none => IO.currentDir
  let evmRoot ← match cfg.evmRoot with
    | some p => pure p
    | none => throw <| IO.userError "missing required flag `--evm-root <dir>`"
  let entry ← match cfg.entry with
    | some v => pure v
    | none => throw <| IO.userError "missing required flag `--entry <src/Contract.sol>`"
  let contract ← match cfg.contract with
    | some v => pure v
    | none => throw <| IO.userError "missing required flag `--contract <Name>`"
  let defPrefix ← match cfg.defPrefix with
    | some v => pure v
    | none => throw <| IO.userError "missing required flag `--def-prefix <prefix>`"
  let outPath ← match cfg.outPath with
    | some p => pure p
    | none => throw <| IO.userError "missing required flag `--out <path>`"

  Lean.initSearchPath (← Lean.findSysroot)
  let env ← Lean.importModules #[{ module := `Compiler.SolidityImport.Import }] {} (loadExts := false)
  let profile : Profile := {
    solc := cfg.solc
    evmVersion := cfg.evmVersion
    viaIR := cfg.viaIR
    optimizerRuns := cfg.optimizerRuns
    bytecodeHash := cfg.bytecodeHash
    collectUnsupported := false
    linkedLibrariesMatchSource := false
  }
  let ctx : Core.Context := {
    fileName := (verityRoot / "lakefile.lean").toString
    fileMap := FileMap.ofString ""
    maxRecDepth := 65536
  }
  let st : Core.State := { env }
  let action : MetaM (CompilationModel × ImportReport) :=
    importSlice verityRoot evmRoot entry contract #[] profile
  let res ← (action.run'.run ctx st).toIO'
  let ((model, report), _) ← match res with
    | .ok v => pure v
    | .error e => throw <| IO.userError (← e.toMessageData.toString)

  let covered := modelImportCovered model
  if report.hasUnsupported then
    throw <| IO.userError s!"Verity import failed closed: `hasUnsupported = true` for {contract}"
  if !covered then
    throw <| IO.userError s!"Verity import failed closed: `modelImportCovered = false` for {contract}"
  if report.opaqueMembers.length > 0 then
    throw <| IO.userError s!"Verity import failed closed: {report.opaqueMembers.length} opaque member(s) in {contract}"

  let compact ← IO.ofExcept <| renderModelCompact model report.sourceDigest defPrefix
    ["Compiler.CompilationModel", "Compiler.SolidityImport.EntryPointInvariants"]

  if let some parent := outPath.parent then
    IO.FS.createDirAll parent
  IO.FS.writeFile outPath compact

  IO.println s!"verity.contract={model.name}"
  IO.println s!"verity.sourceDigest={report.sourceDigest}"
  IO.println s!"verity.solcLongVersion={report.solcLongVersion}"
  IO.println s!"verity.solcSha256={report.solcSha256}"
  IO.println s!"verity.fields={model.fields.length}"
  IO.println s!"verity.immutables={model.immutables.length}"
  IO.println s!"verity.errors={model.errors.length}"
  IO.println s!"verity.events={model.events.length}"
  IO.println s!"verity.functions={model.functions.length}"
  IO.println s!"verity.constructor={model.constructor.isSome}"
  IO.println s!"verity.hasUnsupported={report.hasUnsupported}"
  IO.println s!"verity.modelImportCovered={covered}"
  IO.println s!"verity.opaqueMembers={report.opaqueMembers.length}"
  IO.println s!"verity.bytes={compact.utf8ByteSize}"
