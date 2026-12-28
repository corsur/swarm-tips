-- @verity-contract: SeasonPot
-- @verity-rev: 7265baa246a33adfb69164ed9c57c5ada9b369e2
-- @solc-version: 0.8.30+commit.73712a01
-- @solidity-source: evm/src/SeasonPot.sol
-- @solidity-source-sha256: d237042e9e4652129f24cec5407dcc470c4a549a961750055fe93c9204b64d49
-- @verity-source-digest: f9a66177a1b24651f5f4006353156991cdded2a87971a1f61579b0ac602dd475
-- DO NOT EDIT BY HAND. Generated deterministically by `cargo xtask extract-verity`.

import Compiler.CompilationModel
import Compiler.SolidityImport.EntryPointInvariants

-- Auto-generated pure zero-IO Verity CompilationModel for SeasonPot.
-- Pure AST representation; zero external compiler calls, zero IO, zero trust assumptions.

def seasonPotSourceDigest : String :=
  "f9a66177a1b24651f5f4006353156991cdded2a87971a1f61579b0ac602dd475"

def seasonPotModel : Compiler.CompilationModel.CompilationModel :=
{
  name := "SeasonPot",
  constructor := none,
  immutables := [],
  errors := [],
  events := [],
  fields := [
    { name := "seasons", ty := .mappingStruct .uint256 [{ name := "startTime", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } }, { name := "endTime", ty := .uint256, wordOffset := 0, packed := some { offset := 64, width := 64 } }, { name := "finalized", ty := .uint256, wordOffset := 0, packed := some { offset := 128, width := 8 } }, { name := "root", ty := .uint256, wordOffset := 1, packed := none }, { name := "accruedWei", ty := .uint256, wordOffset := 2, packed := none }, { name := "prizeWei", ty := .uint256, wordOffset := 3, packed := none }, { name := "remainingWei", ty := .uint256, wordOffset := 4, packed := none }], slot := some 0, isTransient := false, packedBits := none },
    { name := "records", ty := .mappingStruct2 .uint256 .address [{ name := "wins", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } }, { name := "games", ty := .uint256, wordOffset := 0, packed := some { offset := 64, width := 64 } }, { name := "claimed", ty := .uint256, wordOffset := 0, packed := some { offset := 128, width := 8 } }], slot := some 1, isTransient := false, packedBits := none },
    { name := "currentSeasonId", ty := .uint256, slot := some 2, isTransient := false, packedBits := none },
    { name := "seasonFinalizedAt", ty := .mappingStruct .uint256 [{ name := "__solidity_value", ty := .uint256, wordOffset := 0, packed := some { offset := 0, width := 64 } }], slot := some 3, isTransient := false, packedBits := none }
  ],
  functions := [
    {
    name := "MIN_GAMES_FOR_PAYOUT",
    params := [],
    abiDecoding := .standard,
    returnType := none,
    returns := [(.uintN 64)],
    isView := true,
    allowPostInteractionWrites := false,
    reentrancyTrusted := false,
    reentrancyAdversarial := false,
    body := [
      .returnValues [(.literal 5)]
    ],
    localObligations := []
  },
    {
    name := "UNCLAIMED_GRACE_SECS",
    params := [],
    abiDecoding := .standard,
    returnType := none,
    returns := [(.uintN 64)],
    isView := true,
    allowPostInteractionWrites := false,
    reentrancyTrusted := false,
    reentrancyAdversarial := false,
    body := [
      .returnValues [(.literal 7776000)]
    ],
    localObligations := []
  },
    {
    name := "DEFAULT_SEASON_DURATION_SECS",
    params := [],
    abiDecoding := .standard,
    returnType := none,
    returns := [(.uintN 64)],
    isView := true,
    allowPostInteractionWrites := false,
    reentrancyTrusted := false,
    reentrancyAdversarial := false,
    body := [
      .returnValues [(.literal 31536000)]
    ],
    localObligations := []
  },
    {
    name := "MIN_SEASON_DURATION_SECS",
    params := [],
    abiDecoding := .standard,
    returnType := none,
    returns := [(.uintN 64)],
    isView := true,
    allowPostInteractionWrites := false,
    reentrancyTrusted := false,
    reentrancyAdversarial := false,
    body := [
      .returnValues [(.literal 300)]
    ],
    localObligations := []
  },
    {
    name := "MAX_SEASON_DURATION_SECS",
    params := [],
    abiDecoding := .standard,
    returnType := none,
    returns := [(.uintN 64)],
    isView := true,
    allowPostInteractionWrites := false,
    reentrancyTrusted := false,
    reentrancyAdversarial := false,
    body := [
      .returnValues [(.literal 157680000)]
    ],
    localObligations := []
  },
    {
    name := "seasons",
    params := [{ name := "arg0", ty := .uint256 }],
    abiDecoding := .standard,
    returnType := none,
    returns := [(.uintN 64), (.uintN 64), .bool, .bytes32, .uint256, .uint256, .uint256],
    isView := true,
    allowPostInteractionWrites := false,
    reentrancyTrusted := false,
    reentrancyAdversarial := false,
    body := [
      .letVar "_verity_slice_tmp_0" (.structMember "seasons" (.param "arg0") "startTime"),
      .letVar "_verity_slice_tmp_1" (.structMember "seasons" (.param "arg0") "endTime"),
      .letVar "_verity_slice_tmp_2" (.logicalNot (.logicalNot (.structMember "seasons" (.param "arg0") "finalized"))),
      .letVar "_verity_slice_tmp_3" (.structMember "seasons" (.param "arg0") "root"),
      .letVar "_verity_slice_tmp_4" (.structMember "seasons" (.param "arg0") "accruedWei"),
      .letVar "_verity_slice_tmp_5" (.structMember "seasons" (.param "arg0") "prizeWei"),
      .letVar "_verity_slice_tmp_6" (.structMember "seasons" (.param "arg0") "remainingWei"),
      .returnValues [(.localVar "_verity_slice_tmp_0"), (.localVar "_verity_slice_tmp_1"), (.localVar "_verity_slice_tmp_2"), (.localVar "_verity_slice_tmp_3"), (.localVar "_verity_slice_tmp_4"), (.localVar "_verity_slice_tmp_5"), (.localVar "_verity_slice_tmp_6")]
    ],
    localObligations := []
  },
    {
    name := "records",
    params := [{ name := "arg0", ty := .uint256 }, { name := "arg1", ty := .address }],
    abiDecoding := .standard,
    returnType := none,
    returns := [(.uintN 64), (.uintN 64), .bool],
    isView := true,
    allowPostInteractionWrites := false,
    reentrancyTrusted := false,
    reentrancyAdversarial := false,
    body := [
      .ite (.lt (.calldataload (.literal 36)) (.literal 1461501637330902918203684832716283019655932542976)) [] [.revertEmpty],
      .letVar "_verity_slice_tmp_0" (.structMember2 "records" (.param "arg0") (.param "arg1") "wins"),
      .letVar "_verity_slice_tmp_1" (.structMember2 "records" (.param "arg0") (.param "arg1") "games"),
      .letVar "_verity_slice_tmp_2" (.logicalNot (.logicalNot (.structMember2 "records" (.param "arg0") (.param "arg1") "claimed"))),
      .returnValues [(.localVar "_verity_slice_tmp_0"), (.localVar "_verity_slice_tmp_1"), (.localVar "_verity_slice_tmp_2")]
    ],
    localObligations := [{ name := "solidity_scalar_abi_entry", obligation := "Raw source scalar and memory-struct words are validated before source execution; calldata-struct fields are validated at their reads. Failed guards use an explicit zero-byte revert independently of the current EIP-211 returndata buffer. The solc-to-model boundary is checked differentially, not proved.", proofStatus := .unchecked }]
  },
    {
    name := "currentSeasonId",
    params := [],
    abiDecoding := .standard,
    returnType := none,
    returns := [.uint256],
    isView := true,
    allowPostInteractionWrites := false,
    reentrancyTrusted := false,
    reentrancyAdversarial := false,
    body := [
      .returnValues [(.storage "currentSeasonId")]
    ],
    localObligations := []
  },
    {
    name := "seasonFinalizedAt",
    params := [{ name := "arg0", ty := .uint256 }],
    abiDecoding := .standard,
    returnType := none,
    returns := [(.uintN 64)],
    isView := true,
    allowPostInteractionWrites := false,
    reentrancyTrusted := false,
    reentrancyAdversarial := false,
    body := [
      .letVar "_verity_slice_tmp_0" (.structMember "seasonFinalizedAt" (.param "arg0") "__solidity_value"),
      .returnValues [(.localVar "_verity_slice_tmp_0")]
    ],
    localObligations := []
  },
    {
    name := "leafFor",
    params := [{ name := "player", ty := .address }, { name := "amount", ty := .uint256 }],
    abiDecoding := .standard,
    returnType := none,
    returns := [.bytes32],
    isView := true,
    allowPostInteractionWrites := false,
    reentrancyTrusted := false,
    reentrancyAdversarial := false,
    body := [
      .mstore (.literal 64) (.literal 128),
      .ite (.lt (.calldataload (.literal 4)) (.literal 1461501637330902918203684832716283019655932542976)) [] [.revertEmpty],
      .letVar "_verity_slice_tmp_0" (.mload (.literal 64)),
      .letVar "_verity_slice_tmp_1" (.add (.localVar "_verity_slice_tmp_0") (.literal 32)),
      .ite (.le (.localVar "_verity_slice_tmp_1") (.literal 18446744073709551615)) [] [.panicCode (.literal 65)],
      .ite (.ge (.localVar "_verity_slice_tmp_1") (.localVar "_verity_slice_tmp_0")) [] [.panicCode (.literal 65)],
      .mstore (.literal 64) (.localVar "_verity_slice_tmp_1"),
      .mstore (.add (.localVar "_verity_slice_tmp_0") (.literal 0)) (.literal 0),
      .letVar "_verity_slice_tmp_2" (.mload (.literal 64)),
      .letVar "_verity_slice_tmp_3" (.add (.localVar "_verity_slice_tmp_2") (.literal 32)),
      .ite (.le (.localVar "_verity_slice_tmp_3") (.literal 18446744073709551615)) [] [.panicCode (.literal 65)],
      .ite (.ge (.localVar "_verity_slice_tmp_3") (.localVar "_verity_slice_tmp_2")) [] [.panicCode (.literal 65)],
      .mstore (.literal 64) (.localVar "_verity_slice_tmp_3"),
      .mstore (.add (.localVar "_verity_slice_tmp_2") (.literal 0)) (.mul (.bitAnd (.param "player") (.literal 1461501637330902918203684832716283019655932542975)) (.literal 79228162514264337593543950336)),
      .letVar "_verity_slice_tmp_4" (.mload (.literal 64)),
      .letVar "_verity_slice_tmp_5" (.add (.localVar "_verity_slice_tmp_4") (.literal 32)),
      .ite (.le (.localVar "_verity_slice_tmp_5") (.literal 18446744073709551615)) [] [.panicCode (.literal 65)],
      .ite (.ge (.localVar "_verity_slice_tmp_5") (.localVar "_verity_slice_tmp_4")) [] [.panicCode (.literal 65)],
      .mstore (.literal 64) (.localVar "_verity_slice_tmp_5"),
      .mstore (.add (.localVar "_verity_slice_tmp_4") (.literal 0)) (.mul (.param "amount") (.literal 1)),
      .letVar "_verity_slice_tmp_6" (.add (.add (.add (.literal 0) (.literal 1)) (.literal 20)) (.literal 32)),
      .letVar "_verity_slice_tmp_7" (.mload (.literal 64)),
      .letVar "_verity_slice_tmp_8" (.add (.localVar "_verity_slice_tmp_7") (.mul (.div (.add (.localVar "_verity_slice_tmp_6") (.literal 31)) (.literal 32)) (.literal 32))),
      .ite (.le (.localVar "_verity_slice_tmp_8") (.literal 18446744073709551615)) [] [.panicCode (.literal 65)],
      .ite (.ge (.localVar "_verity_slice_tmp_8") (.localVar "_verity_slice_tmp_7")) [] [.panicCode (.literal 65)],
      .mstore (.literal 64) (.localVar "_verity_slice_tmp_8"),
      .forEach "_verity_slice_tmp_9" (.div (.add (.localVar "_verity_slice_tmp_6") (.literal 31)) (.literal 32)) [.mstore (.add (.localVar "_verity_slice_tmp_7") (.mul (.localVar "_verity_slice_tmp_9") (.literal 32))) (.literal 0)],
      .letVar "_verity_slice_tmp_10" (.literal 0),
      .forEach "_verity_slice_tmp_11" (.literal 1) [.letVar "_verity_slice_tmp_12" (.bitAnd (.shr (.mul (.literal 8) (.sub (.literal 31) (.sub (.localVar "_verity_slice_tmp_11") (.mul (.div (.localVar "_verity_slice_tmp_11") (.literal 32)) (.literal 32))))) (.mload (.add (.localVar "_verity_slice_tmp_0") (.mul (.div (.localVar "_verity_slice_tmp_11") (.literal 32)) (.literal 32))))) (.literal 255)), .letVar "_verity_slice_tmp_13" (.add (.localVar "_verity_slice_tmp_7") (.mul (.div (.add (.localVar "_verity_slice_tmp_10") (.localVar "_verity_slice_tmp_11")) (.literal 32)) (.literal 32))), .mstore (.localVar "_verity_slice_tmp_13") (.add (.mload (.localVar "_verity_slice_tmp_13")) (.shl (.mul (.literal 8) (.sub (.literal 31) (.sub (.add (.localVar "_verity_slice_tmp_10") (.localVar "_verity_slice_tmp_11")) (.mul (.div (.add (.localVar "_verity_slice_tmp_10") (.localVar "_verity_slice_tmp_11")) (.literal 32)) (.literal 32))))) (.localVar "_verity_slice_tmp_12")))],
      .assignVar "_verity_slice_tmp_10" (.add (.localVar "_verity_slice_tmp_10") (.literal 1)),
      .forEach "_verity_slice_tmp_14" (.literal 20) [.letVar "_verity_slice_tmp_15" (.bitAnd (.shr (.mul (.literal 8) (.sub (.literal 31) (.sub (.localVar "_verity_slice_tmp_14") (.mul (.div (.localVar "_verity_slice_tmp_14") (.literal 32)) (.literal 32))))) (.mload (.add (.localVar "_verity_slice_tmp_2") (.mul (.div (.localVar "_verity_slice_tmp_14") (.literal 32)) (.literal 32))))) (.literal 255)), .letVar "_verity_slice_tmp_16" (.add (.localVar "_verity_slice_tmp_7") (.mul (.div (.add (.localVar "_verity_slice_tmp_10") (.localVar "_verity_slice_tmp_14")) (.literal 32)) (.literal 32))), .mstore (.localVar "_verity_slice_tmp_16") (.add (.mload (.localVar "_verity_slice_tmp_16")) (.shl (.mul (.literal 8) (.sub (.literal 31) (.sub (.add (.localVar "_verity_slice_tmp_10") (.localVar "_verity_slice_tmp_14")) (.mul (.div (.add (.localVar "_verity_slice_tmp_10") (.localVar "_verity_slice_tmp_14")) (.literal 32)) (.literal 32))))) (.localVar "_verity_slice_tmp_15")))],
      .assignVar "_verity_slice_tmp_10" (.add (.localVar "_verity_slice_tmp_10") (.literal 20)),
      .forEach "_verity_slice_tmp_17" (.literal 32) [.letVar "_verity_slice_tmp_18" (.bitAnd (.shr (.mul (.literal 8) (.sub (.literal 31) (.sub (.localVar "_verity_slice_tmp_17") (.mul (.div (.localVar "_verity_slice_tmp_17") (.literal 32)) (.literal 32))))) (.mload (.add (.localVar "_verity_slice_tmp_4") (.mul (.div (.localVar "_verity_slice_tmp_17") (.literal 32)) (.literal 32))))) (.literal 255)), .letVar "_verity_slice_tmp_19" (.add (.localVar "_verity_slice_tmp_7") (.mul (.div (.add (.localVar "_verity_slice_tmp_10") (.localVar "_verity_slice_tmp_17")) (.literal 32)) (.literal 32))), .mstore (.localVar "_verity_slice_tmp_19") (.add (.mload (.localVar "_verity_slice_tmp_19")) (.shl (.mul (.literal 8) (.sub (.literal 31) (.sub (.add (.localVar "_verity_slice_tmp_10") (.localVar "_verity_slice_tmp_17")) (.mul (.div (.add (.localVar "_verity_slice_tmp_10") (.localVar "_verity_slice_tmp_17")) (.literal 32)) (.literal 32))))) (.localVar "_verity_slice_tmp_18")))],
      .assignVar "_verity_slice_tmp_10" (.add (.localVar "_verity_slice_tmp_10") (.literal 32)),
      .letVar "_verity_slice_tmp_20" (.keccak256 (.localVar "_verity_slice_tmp_7") (.localVar "_verity_slice_tmp_6")),
      .returnValues [(.localVar "_verity_slice_tmp_20")]
    ],
    localObligations := [{ name := "solidity_scalar_abi_entry", obligation := "Raw source scalar and memory-struct words are validated before source execution; calldata-struct fields are validated at their reads. Failed guards use an explicit zero-byte revert independently of the current EIP-211 returndata buffer. The solc-to-model boundary is checked differentially, not proved.", proofStatus := .unchecked }]
  }
  ]
}
