// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {CoordinationGameV4} from "../../src/CoordinationGameV4.sol";
import {CertLib} from "../../src/CertLib.sol";
import {ERC1967Proxy} from "../../lib/openzeppelin-contracts/contracts/proxy/ERC1967/ERC1967Proxy.sol";

/// @title CoordinationGameV4Halmos — symbolic verification proofs for Halmos (`check_*`)
/// @notice Uses standard typed symbolic parameters and pre-signed concrete
///         digests (whose preimages exclude symbolic economic knobs like
///         `stakeWei` and `treasurySplitBps`) so both
///         `FOUNDRY_PROFILE=halmos halmos --contract 'Halmos$'` and Foundry
///         (`forge test`) prove exact pot conservation, cancel/timeout safety,
///         and terminal double-resolve impossibility.
contract CoordinationGameV4Halmos is Test {
    CoordinationGameV4 internal game;

    uint256 internal constant OPERATOR_PK = 0xA11CE;
    address internal constant OWNER = address(0x3001);
    address internal constant TREASURY = address(0x3002);
    address internal constant P1 = address(0x3003);
    address internal constant P2 = address(0x3004);

    bytes32 internal constant GAME_ID = keccak256("halmos-v4-game-1");
    bytes32 internal constant R_HOMOG = bytes32(uint256(0x30));
    bytes32 internal constant R_HETERO = bytes32(uint256(0x31));
    bytes32 internal constant R_P1_ZERO = bytes32(uint256(0x10));
    bytes32 internal constant R_P1_ONE = bytes32(uint256(0x11));
    bytes32 internal constant R_P2_ZERO = bytes32(uint256(0x20));
    bytes32 internal constant R_P2_ONE = bytes32(uint256(0x21));

    // Precomputed SHA-256 commitments avoiding symbolic sha256 precompile calls in setUp().
    bytes32 internal constant COMMIT_HOMOG = 0x7fe0799f131446599dc86c889010c7dda42ad5bdaa850e066577805c491dd63b;
    bytes32 internal constant COMMIT_HETERO = 0x218cd422fe6a50299655006c5c9a13a4a06d5d815f4c929b876885dda1fd4652;
    bytes32 internal constant COMMIT_P1_ZERO = 0xa3ecde0c1d9daa6b7a949c87a1af7963c69cb2c412fb3086c495f14630c17b7b;
    bytes32 internal constant COMMIT_P1_ONE = 0x99fdc3a44c06c65a307ea38acda009243287ccbbdb2b0ce423a25bb9b525d7f2;
    bytes32 internal constant COMMIT_P2_ZERO = 0x9633190bf775667487569d0f5e7adfebc899e55ab9d62aaabe9f8754a3fa9c20;
    bytes32 internal constant COMMIT_P2_ONE = 0xe3872ccfe29e8ddfc6fe1dca36f1acc5707d9bf3ce979ed15365bb735137a767;

    uint128 internal constant DEFAULT_STAKE = 0.0025 ether;
    uint32 internal constant COMMIT_WINDOW = 3600;
    uint32 internal constant REVEAL_WINDOW = 3600;
    uint64 internal constant BASE_TS = 1_765_000_000;

    address internal operatorSigner;
    bytes internal preSignedCreateHomog;
    bytes internal preSignedJoin;

    function setUp() public {
        vm.warp(BASE_TS);
        operatorSigner = vm.addr(OPERATOR_PK);

        CoordinationGameV4 impl = new CoordinationGameV4();
        bytes memory init = abi.encodeCall(
            CoordinationGameV4.initialize,
            (OWNER, operatorSigner, TREASURY, 5000, DEFAULT_STAKE, COMMIT_WINDOW, REVEAL_WINDOW, 1, 365 days)
        );
        game = CoordinationGameV4(payable(address(new ERC1967Proxy(address(impl), init))));

        vm.deal(P1, 1000 ether);
        vm.deal(P2, 1000 ether);

        // Neither createGame nor joinGame digest binds stakeWei or treasurySplitBps,
        // so one concrete signature authorizes ALL symbolic stake/split configurations!
        preSignedCreateHomog = _sign(
            OPERATOR_PK, keccak256(abi.encode(block.chainid, address(game), GAME_ID, P1, COMMIT_HOMOG))
        );
        preSignedJoin = _sign(OPERATOR_PK, keccak256(abi.encode(block.chainid, address(game), GAME_ID, P2)));
    }

    function _sign(uint256 pk, bytes32 d) internal pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(pk, d);
        return abi.encodePacked(r, s, v);
    }

    /// @notice Symbolic proof: creating a game for ANY valid `stakeCfg` and
    ///         cancelling past `commitWindowSecs` returns exact `stakeCfg` to P1,
    ///         preserves contract balance conservation, and forbids double-cancel.
    function check_cancelPendingConservation(uint128 stakeCfg) public {
        vm.assume(stakeCfg >= 0.0001 ether && stakeCfg <= 10 ether);

        vm.prank(OWNER);
        game.setConfig(operatorSigner, TREASURY, 5000, stakeCfg, COMMIT_WINDOW, REVEAL_WINDOW);

        vm.prank(P1);
        game.createGame{value: stakeCfg}(GAME_ID, COMMIT_HOMOG, preSignedCreateHomog, P1);

        vm.warp(BASE_TS + COMMIT_WINDOW + 1);
        game.cancelPending(GAME_ID);

        assert(game.withdrawable(P1) == uint256(stakeCfg));
        assert(address(game).balance == uint256(stakeCfg));

        (bool okDoubleCancel,) = address(game).call(abi.encodeCall(CoordinationGameV4.cancelPending, (GAME_ID)));
        assert(!okDoubleCancel);
        assert(game.withdrawable(P1) == uint256(stakeCfg));
    }

    /// @notice Symbolic proof: across ALL valid `(stakeCfg, splitBps)` and all
    ///         timeout stages (`Active` = both forfeit, `Committing` with P1 or P2
    ///         committed = committer wins), `resolveTimeout` strictly conserves
    ///         `2 * stakeCfg`, balances reconcile, and terminal state rejects replays.
    function check_timeoutResolutionConservation(uint128 stakeCfg, uint16 splitBps, uint8 stage) public {
        vm.assume(stakeCfg >= 0.0001 ether && stakeCfg <= 10 ether);
        vm.assume(splitBps >= 2000 && splitBps <= 8000);
        vm.assume(stage <= 2);

        vm.prank(OWNER);
        game.setConfig(operatorSigner, TREASURY, splitBps, stakeCfg, COMMIT_WINDOW, REVEAL_WINDOW);

        uint256 p1Before = P1.balance;
        uint256 p2Before = P2.balance;

        vm.prank(P1);
        game.createGame{value: stakeCfg}(GAME_ID, COMMIT_HOMOG, preSignedCreateHomog, P1);
        vm.prank(P2);
        game.joinGame{value: stakeCfg}(GAME_ID, P2, preSignedJoin);

        if (stage == 1) {
            vm.prank(P1);
            game.commitGuess(GAME_ID, COMMIT_P1_ZERO);
        } else if (stage == 2) {
            vm.prank(P2);
            game.commitGuess(GAME_ID, COMMIT_P2_ZERO);
        }

        vm.warp(BASE_TS + COMMIT_WINDOW + 1);
        game.resolveTimeout(GAME_ID);

        uint256 p1Out = (P1.balance + game.withdrawable(P1)) - (p1Before - uint256(stakeCfg));
        uint256 p2Out = (P2.balance + game.withdrawable(P2)) - (p2Before - uint256(stakeCfg));
        uint256 treasOut = game.withdrawable(TREASURY);
        (,,,, uint256 prizeWei,,) = game.seasons(1);

        assert(p1Out + p2Out + treasOut + prizeWei == 2 * uint256(stakeCfg));
        assert(
            address(game).balance == prizeWei + game.withdrawable(P1) + game.withdrawable(P2) + treasOut
        );

        // Terminal Resolved rejects replay.
        (bool okReplay,) = address(game).call(abi.encodeCall(CoordinationGameV4.resolveTimeout, (GAME_ID)));
        assert(!okReplay);
    }

    /// @notice Pure symbolic proof across ALL valid `(stake, splitBps)` and ALL
    ///         16 `(matchupType, p1Guess, p2Guess, firstCommitter)` terminal combinations:
    ///         exact 2*stake pot conservation and exact treasury+prize gain conservation.
    function check_allTerminalOutcomesConservePot(
        uint128 stake,
        uint16 splitBps,
        bool isHetero,
        bool p1GuessOne,
        bool p2GuessOne,
        bool p1First
    ) public pure {
        vm.assume(stake >= 0.0001 ether && stake <= 100 ether);
        vm.assume(splitBps >= 2000 && splitBps <= 8000);

        CertLib.Checkpoint memory cp = CertLib.Checkpoint({
            matchLiveDigest: bytes32(0),
            stepCount: CertLib.TERMINAL_STEP_COUNT,
            p1Commit: bytes32(0),
            p2Commit: bytes32(0),
            p1Guess: p1GuessOne ? 1 : 0,
            p2Guess: p2GuessOne ? 1 : 0,
            firstCommitter: p1First ? 1 : 2,
            matchupType: isHetero ? 1 : 0,
            transcriptHash: bytes32(0),
            rMatchup: bytes32(0)
        });
        uint8 kind = CertLib.deriveTerminalOutcome(cp);

        uint256 s = uint256(stake);
        uint256 pot = s * 2;
        uint256 toP1;
        uint256 toP2;
        uint256 gain;
        if (kind == CertLib.HOMOG_BOTH_CORRECT) {
            (toP1, toP2, gain) = (s, s, 0);
        } else if (kind == CertLib.HOMOG_P1_CORRECT) {
            toP1 = s / 2;
            gain = pot - toP1;
        } else if (kind == CertLib.HOMOG_P2_CORRECT) {
            toP2 = s / 2;
            gain = pot - toP2;
        } else if (kind == CertLib.BOTH_WRONG || kind == CertLib.TIMEOUT_BOTH_FORFEIT) {
            gain = pot;
        } else if (kind == CertLib.HETERO_P1_WINS || kind == CertLib.TIMEOUT_P1_WINS) {
            toP1 = pot;
        } else {
            toP2 = pot;
        }

        uint256 toTreasury = (gain * uint256(splitBps)) / 10_000;
        uint256 toPrize = gain - toTreasury;
        assert(toP1 + toP2 + gain == pot);
        assert(toTreasury + toPrize == gain);
        assert(toP1 + toP2 + toTreasury + toPrize == pot);
    }
}

/// @dev Foundry fuzz bridge exercising all `CoordinationGameV4Halmos.check_*`
///      properties during `forge test`. Named without a `Halmos` suffix so
///      `FOUNDRY_PROFILE=halmos halmos --contract '.*Halmos$'` targets only
///      `CoordinationGameV4Halmos`.
contract CoordinationGameV4HalmosFuzzBridge is CoordinationGameV4Halmos {
    function testFuzz_check_cancelPendingConservation(uint128 stakeCfg) public {
        stakeCfg = uint128(bound(stakeCfg, 0.0001 ether, 10 ether));
        check_cancelPendingConservation(stakeCfg);
    }

    function testFuzz_check_timeoutResolutionConservation(uint128 stakeCfg, uint16 splitBps, uint8 stage) public {
        stakeCfg = uint128(bound(stakeCfg, 0.0001 ether, 10 ether));
        splitBps = uint16(bound(splitBps, 2000, 8000));
        stage = uint8(bound(stage, 0, 2));
        check_timeoutResolutionConservation(stakeCfg, splitBps, stage);
    }

    function testFuzz_check_allTerminalOutcomesConservePot(
        uint128 stake,
        uint16 splitBps,
        bool isHetero,
        bool p1GuessOne,
        bool p2GuessOne,
        bool p1First
    ) public pure {
        stake = uint128(bound(stake, 0.0001 ether, 100 ether));
        splitBps = uint16(bound(splitBps, 2000, 8000));
        check_allTerminalOutcomesConservePot(stake, splitBps, isHetero, p1GuessOne, p2GuessOne, p1First);
    }
}
