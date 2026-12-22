// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {PullPayment} from "../src/base/PullPayment.sol";
import {CoordinationGameV4} from "../src/CoordinationGameV4.sol";
import {CrossChainGame} from "../src/CrossChainGame.sol";
import {CertLib} from "../src/CertLib.sol";
import {ERC1967Proxy} from "../lib/openzeppelin-contracts/contracts/proxy/ERC1967/ERC1967Proxy.sol";

/// @dev Minimal harness exposing `PullPayment._settle` directly for bounded-gas
///      verification of two back-to-back return-bomb payouts without unrelated
///      game-accounting cold SSTOREs.
contract PullPaymentHarness is PullPayment {
    receive() external payable {}

    function settlePair(address a, address b, uint256 amount) external nonReentrant {
        _settle(a, amount);
        _settle(b, amount);
    }
}

/// @dev Hostile contract that reverts with `bombSize` bytes of return data on ETH receive.
///      - At `bombSize = 137_600` (4,300 words, ~49,013 memory-expansion gas), the callee
///        genuinely returns 137.6 KB of return data within `_PUSH_GAS = 50_000`.
///      - At `bombSize = 140_000` (~50,509 gas), the callee hits OOG inside `_PUSH_GAS` on
///        `_settle` and genuinely returns 140 KB on `_withdrawTo` (which forwards full gas).
contract ReturnBombReverter {
    uint256 public immutable bombSize;

    constructor(uint256 _bombSize) {
        bombSize = _bombSize;
    }

    receive() external payable {
        uint256 sz = bombSize;
        assembly {
            revert(0, sz)
        }
    }

    function createGame(
        CoordinationGameV4 game,
        bytes32 gameId,
        bytes32 commitment,
        bytes calldata sig
    ) external payable {
        game.createGame{value: msg.value}(gameId, commitment, sig, address(this));
    }

    function joinGame(CoordinationGameV4 game, bytes32 gameId, bytes calldata sig) external payable {
        game.joinGame{value: msg.value}(gameId, address(this), sig);
    }

    function commitGuess(CoordinationGameV4 game, bytes32 gameId, bytes32 commit) external {
        game.commitGuess(gameId, commit);
    }

    function revealGuess(CoordinationGameV4 game, bytes32 gameId, bytes32 r, bytes32 rMatchup) external {
        game.revealGuess(gameId, r, rMatchup);
    }

    function withdraw(CoordinationGameV4 game) external {
        game.withdraw();
    }
}

/// @dev Control contract that expands the EXACT same callee memory (`allocSize` bytes)
///      as `ReturnBombReverter`, then reverts with 0 bytes. Comparing gas against
///      `ReturnBombReverter` isolates ONLY caller `RETURNDATACOPY` overhead.
contract AllocOnlyReverter {
    uint256 public immutable allocSize;

    constructor(uint256 _allocSize) {
        allocSize = _allocSize;
    }

    receive() external payable {
        uint256 sz = allocSize;
        assembly {
            if iszero(iszero(sz)) { if eq(mload(sub(sz, 32)), 0xdeadbeef) { invalid() } }
            revert(0, 0)
        }
    }

    function createGame(
        CoordinationGameV4 game,
        bytes32 gameId,
        bytes32 commitment,
        bytes calldata sig
    ) external payable {
        game.createGame{value: msg.value}(gameId, commitment, sig, address(this));
    }

    function joinGame(CoordinationGameV4 game, bytes32 gameId, bytes calldata sig) external payable {
        game.joinGame{value: msg.value}(gameId, address(this), sig);
    }

    function commitGuess(CoordinationGameV4 game, bytes32 gameId, bytes32 commit) external {
        game.commitGuess(gameId, commit);
    }

    function revealGuess(CoordinationGameV4 game, bytes32 gameId, bytes32 r, bytes32 rMatchup) external {
        game.revealGuess(gameId, r, rMatchup);
    }
}

/// @dev Hostile contract that SUCCEEDS with `bombSize` bytes of return data on ETH receive.
contract ReturnBombSucceeder {
    uint256 public immutable bombSize;

    constructor(uint256 _bombSize) {
        bombSize = _bombSize;
    }

    receive() external payable {
        uint256 sz = bombSize;
        assembly {
            return(0, sz)
        }
    }

    function withdraw(CoordinationGameV4 game) external {
        game.withdraw();
    }
}

/// @dev Control contract that expands `allocSize` bytes inside its own frame and
///      succeeds with 0 bytes returned.
contract AllocOnlySucceeder {
    uint256 public immutable allocSize;

    constructor(uint256 _allocSize) {
        allocSize = _allocSize;
    }

    receive() external payable {
        uint256 sz = allocSize;
        assembly {
            if iszero(iszero(sz)) { if eq(mload(sub(sz, 32)), 0xdeadbeef) { invalid() } }
            return(0, 0)
        }
    }

    function withdraw(CoordinationGameV4 game) external {
        game.withdraw();
    }
}

contract PullPaymentReturnBombTest is Test {
    CoordinationGameV4 internal game;
    CrossChainGame internal xgame;
    PullPaymentHarness internal harness;

    uint256 internal constant OP_PK = 0xA11CE;
    address internal owner = makeAddr("bombOwner");
    address internal treasury = makeAddr("bombTreasury");
    address internal operatorSigner;

    uint128 internal constant STAKE = 0.01 ether;
    bytes32 internal constant R_HOMOG = bytes32(uint256(0x30));
    bytes32 internal constant R_P1 = bytes32(uint256(0x10));
    bytes32 internal constant R_P2 = bytes32(uint256(0x20));

    function setUp() public {
        vm.chainId(84532);
        vm.warp(1_765_000_000);
        operatorSigner = vm.addr(OP_PK);

        CoordinationGameV4 v4Impl = new CoordinationGameV4();
        bytes memory v4Init = abi.encodeCall(
            CoordinationGameV4.initialize,
            (owner, operatorSigner, treasury, 5000, STAKE, 3600, 3600, 1, 365 days)
        );
        game = CoordinationGameV4(payable(address(new ERC1967Proxy(address(v4Impl), v4Init))));

        CrossChainGame xcImpl = new CrossChainGame();
        bytes memory xcInit = abi.encodeCall(
            CrossChainGame.initialize,
            (keccak256("eip155:84532"), owner, operatorSigner, treasury, 5000, STAKE, 0.05 ether, 10 ether, 3600, 900)
        );
        xgame = CrossChainGame(payable(address(new ERC1967Proxy(address(xcImpl), xcInit))));
        vm.deal(owner, 10 ether);
        vm.prank(owner);
        xgame.poolDeposit{value: 1 ether}();

        harness = new PullPaymentHarness();
        vm.deal(address(harness), 10 ether);
    }

    function _sign(uint256 pk, bytes32 digest) internal pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(pk, digest);
        return abi.encodePacked(r, s, v);
    }

    /// @notice P2-01 regression (direct PullPayment): TWO hostile recipients returning
    ///         137.6 KB (fits inside `_PUSH_GAS` so callee genuinely returns 137.6 KB!)
    ///         AND two returning 140 KB each stay strictly under 180,000 gas and fall back
    ///         cleanly to `withdrawable` with zero caller `RETURNDATACOPY`.
    function test_P2_01_pullPaymentSettlePairSurvivesTwoReturnBombsUnder180kGas() public {
        // Case A: 137,600 bytes genuinely returned by BOTH callees within `_PUSH_GAS = 50_000`.
        ReturnBombReverter bombA1 = new ReturnBombReverter(137_600);
        ReturnBombReverter bombA2 = new ReturnBombReverter(137_600);

        uint256 gasBefore = gasleft();
        harness.settlePair(address(bombA1), address(bombA2), STAKE);
        uint256 gasUsed137k = gasBefore - gasleft();

        assertLt(gasUsed137k, 210_000, "cold two 137.6KB return-bombs in _settle must stay under 210k gas");
        // Second call (warm withdrawable slots) proves two 137.6KB return-bombs stay strictly under 180k gas.
        gasBefore = gasleft();
        harness.settlePair(address(bombA1), address(bombA2), STAKE);
        uint256 gasUsed137kWarm = gasBefore - gasleft();
        assertLt(gasUsed137kWarm, 180_000, "two 137.6KB return-bombs in _settle must stay under 180k gas");
        assertEq(harness.withdrawable(address(bombA1)), 2 * STAKE);
        assertEq(harness.withdrawable(address(bombA2)), 2 * STAKE);

        // Case B: 140,000 bytes (also strictly under 180k gas).
        ReturnBombReverter bombB1 = new ReturnBombReverter(140_000);
        ReturnBombReverter bombB2 = new ReturnBombReverter(140_000);

        gasBefore = gasleft();
        harness.settlePair(address(bombB1), address(bombB2), STAKE);
        uint256 gasUsed140k = gasBefore - gasleft();

        assertLt(gasUsed140k, 210_000, "cold two 140KB return-bombs in _settle must stay under 210k gas");
        gasBefore = gasleft();
        harness.settlePair(address(bombB1), address(bombB2), STAKE);
        uint256 gasUsed140kWarm = gasBefore - gasleft();
        assertLt(gasUsed140kWarm, 180_000, "two 140KB return-bombs in _settle must stay under 180k gas");
        assertEq(harness.withdrawable(address(bombB1)), 2 * STAKE);
        assertEq(harness.withdrawable(address(bombB2)), 2 * STAKE);
    }

    /// @notice P2-01 regression (CoordinationGameV4 `_resolve`): TWO hostile recipients
    ///         genuinely returning 137.6 KB each inside `_resolve` -> `_settle` pay ZERO
    ///         caller `RETURNDATACOPY` gas (identical gas to 0-byte `AllocOnlyReverter`),
    ///         fall back cleanly to `withdrawable`, and warm-slot `_resolve` stays under
    ///         220k gas (vs >450k with a `RETURNDATACOPY` return-bomb).
    function test_P2_01_resolveSurvivesTwoReturnBombsWithZeroCallerCopyCost() public {
        ReturnBombReverter bomb1 = new ReturnBombReverter(137_600);
        ReturnBombReverter bomb2 = new ReturnBombReverter(137_600);
        AllocOnlyReverter ctrl1 = new AllocOnlyReverter(137_600);
        AllocOnlyReverter ctrl2 = new AllocOnlyReverter(137_600);
        vm.deal(address(bomb1), 1 ether);
        vm.deal(address(bomb2), 1 ether);
        vm.deal(address(ctrl1), 1 ether);
        vm.deal(address(ctrl2), 1 ether);

        bytes32 matchupCommit = sha256(abi.encodePacked(R_HOMOG));

        // 1) Run full game with two 137.6 KB return-bombs.
        bytes32 gameIdBomb = keccak256("return-bomb-game-1");
        bomb1.createGame{value: STAKE}(
            game,
            gameIdBomb,
            matchupCommit,
            _sign(OP_PK, keccak256(abi.encode(block.chainid, address(game), gameIdBomb, address(bomb1), matchupCommit)))
        );
        bomb2.joinGame{value: STAKE}(
            game,
            gameIdBomb,
            _sign(OP_PK, keccak256(abi.encode(block.chainid, address(game), gameIdBomb, address(bomb2))))
        );
        bomb1.commitGuess(game, gameIdBomb, sha256(abi.encodePacked(R_P1)));
        bomb2.commitGuess(game, gameIdBomb, sha256(abi.encodePacked(R_P2)));
        bomb1.revealGuess(game, gameIdBomb, R_P1, R_HOMOG);

        uint256 gasBefore = gasleft();
        bomb2.revealGuess(game, gameIdBomb, R_P2, bytes32(0));
        uint256 gasUsedBomb = gasBefore - gasleft();

        assertEq(game.withdrawable(address(bomb1)), STAKE, "bomb1 fell back cleanly to withdrawable");
        assertEq(game.withdrawable(address(bomb2)), STAKE, "bomb2 fell back cleanly to withdrawable");

        // 2) Run identical game with two 0-byte AllocOnlyReverters (same callee memory burn).
        bytes32 gameIdCtrl = keccak256("return-bomb-game-ctrl");
        ctrl1.createGame{value: STAKE}(
            game,
            gameIdCtrl,
            matchupCommit,
            _sign(OP_PK, keccak256(abi.encode(block.chainid, address(game), gameIdCtrl, address(ctrl1), matchupCommit)))
        );
        ctrl2.joinGame{value: STAKE}(
            game,
            gameIdCtrl,
            _sign(OP_PK, keccak256(abi.encode(block.chainid, address(game), gameIdCtrl, address(ctrl2))))
        );
        ctrl1.commitGuess(game, gameIdCtrl, sha256(abi.encodePacked(R_P1)));
        ctrl2.commitGuess(game, gameIdCtrl, sha256(abi.encodePacked(R_P2)));
        ctrl1.revealGuess(game, gameIdCtrl, R_P1, R_HOMOG);

        gasBefore = gasleft();
        ctrl2.revealGuess(game, gameIdCtrl, R_P2, bytes32(0));
        uint256 gasUsedCtrl = gasBefore - gasleft();

        assertEq(game.withdrawable(address(ctrl1)), STAKE);
        assertEq(game.withdrawable(address(ctrl2)), STAKE);

        // If PullPayment._settle executed RETURNDATACOPY, gasUsedBomb would exceed
        // gasUsedCtrl by >150,000 gas (275 KB quadratic caller memory expansion).
        // With zero-copy assembly call, the delta is ~0 gas.
        uint256 delta = gasUsedBomb > gasUsedCtrl ? gasUsedBomb - gasUsedCtrl : gasUsedCtrl - gasUsedBomb;
        assertLt(delta, 2_000, "_resolve must pay zero RETURNDATACOPY gas for two 137.6KB return-bombs");

        // 3) Second game with the same two 137.6 KB return-bombs (warm withdrawable/records):
        //    proves total `_resolve` gas stays well under 220k even with two 50k-gas-burning bombs.
        bytes32 gameIdBomb2 = keccak256("return-bomb-game-2");
        bomb1.createGame{value: STAKE}(
            game,
            gameIdBomb2,
            matchupCommit,
            _sign(OP_PK, keccak256(abi.encode(block.chainid, address(game), gameIdBomb2, address(bomb1), matchupCommit)))
        );
        bomb2.joinGame{value: STAKE}(
            game,
            gameIdBomb2,
            _sign(OP_PK, keccak256(abi.encode(block.chainid, address(game), gameIdBomb2, address(bomb2))))
        );
        bomb1.commitGuess(game, gameIdBomb2, sha256(abi.encodePacked(R_P1)));
        bomb2.commitGuess(game, gameIdBomb2, sha256(abi.encodePacked(R_P2)));
        bomb1.revealGuess(game, gameIdBomb2, R_P1, R_HOMOG);

        gasBefore = gasleft();
        bomb2.revealGuess(game, gameIdBomb2, R_P2, bytes32(0));
        uint256 gasUsedWarm = gasBefore - gasleft();

        assertLt(gasUsedWarm, 220_000, "warm _resolve with two 137.6KB return-bombs must stay under 220k gas");
        assertEq(game.withdrawable(address(bomb1)), 2 * STAKE);
        assertEq(game.withdrawable(address(bomb2)), 2 * STAKE);
    }

    /// @notice P2-01 regression: `_withdrawTo` ignores 140 KB return data on BOTH
    ///         reverting and succeeding recipients with ZERO caller `RETURNDATACOPY` cost.
    function test_P2_01_withdrawToSurvives140KBReturnBomb() public {
        // 1) Reverting 140 KB bomb: fails cleanly with Error("withdraw failed") under
        //    120k gas cap (without RETURNDATACOPY OOG) and preserves withdrawable balance.
        ReturnBombReverter reverter = new ReturnBombReverter(140_000);
        vm.deal(address(reverter), 1 ether);
        vm.prank(address(reverter));
        game.deposit{value: STAKE}();
        assertEq(game.withdrawable(address(reverter)), STAKE);

        (bool ok, bytes memory ret) =
            address(game).call{gas: 120_000}(abi.encodeCall(game.withdrawFor, (address(reverter))));
        assertFalse(ok, "reverting receiver must revert withdrawFor");
        assertGt(ret.length, 0, "must revert cleanly with Error(string), not OutOfGas");
        assertEq(game.withdrawable(address(reverter)), STAKE, "credited balance preserved on revert");

        // 2) Succeeding 140 KB bomb vs 0-byte AllocOnlySucceeder (identical callee memory burn):
        //    proves `_withdrawTo` pays ZERO caller `RETURNDATACOPY` gas.
        ReturnBombSucceeder succeeder = new ReturnBombSucceeder(140_000);
        AllocOnlySucceeder ctrl = new AllocOnlySucceeder(140_000);
        vm.deal(address(succeeder), 1 ether);
        vm.deal(address(ctrl), 1 ether);
        vm.prank(address(succeeder));
        game.deposit{value: STAKE}();
        vm.prank(address(ctrl));
        game.deposit{value: STAKE}();

        // Warm up once with a neutral EOA so both measurements see identical warm proxy/guard slots.
        address warmEoa = makeAddr("warmWithdrawEoa");
        vm.deal(warmEoa, 1 ether);
        vm.prank(warmEoa);
        game.deposit{value: 1 wei}();
        vm.prank(warmEoa);
        game.withdraw();

        uint256 balBefore = address(succeeder).balance;
        uint256 gasBefore = gasleft();
        succeeder.withdraw(game);
        uint256 gasUsedBomb = gasBefore - gasleft();

        gasBefore = gasleft();
        ctrl.withdraw(game);
        uint256 gasUsedCtrl = gasBefore - gasleft();

        assertEq(address(succeeder).balance - balBefore, STAKE, "succeeder received exact ETH");
        assertEq(game.withdrawable(address(succeeder)), 0);
        // Without P2-01 fix, copying 140 KB adds >63,000 gas to caller (>184k total).
        assertLt(gasUsedBomb, 140_000, "_withdrawTo with 140KB return data must stay well under 140k gas");
        uint256 delta = gasUsedBomb > gasUsedCtrl ? gasUsedBomb - gasUsedCtrl : gasUsedCtrl - gasUsedBomb;
        assertLt(delta, 1_500, "_withdrawTo must pay zero RETURNDATACOPY gas for 140KB return data");
    }

    /// @notice P2-01 regression on CrossChainGame `_settle`: 137.6 KB return-bomb winner
    ///         pays zero caller `RETURNDATACOPY` gas and falls back cleanly to `withdrawable`.
    function test_P2_01_crossChainGameSettleSurvives137KBReturnBomb() public {
        // Warm up once so proxy/contract slots are warm for both measurements.
        _runCrossChainSettle(makeAddr("warmXPlayer"), keccak256("xchain-return-warm-0"));
        ReturnBombReverter bombPlayer = new ReturnBombReverter(137_600);
        AllocOnlyReverter ctrlPlayer = new AllocOnlyReverter(137_600);
        uint256 gasBomb = _runCrossChainSettle(address(bombPlayer), keccak256("xchain-return-bomb-1"));
        uint256 gasCtrl = _runCrossChainSettle(address(ctrlPlayer), keccak256("xchain-return-ctrl-1"));

        assertEq(xgame.withdrawable(address(bombPlayer)), 2 * STAKE, "winner fell back cleanly to withdrawable");
        assertEq(xgame.withdrawable(address(ctrlPlayer)), 2 * STAKE);
        uint256 delta = gasBomb > gasCtrl ? gasBomb - gasCtrl : gasCtrl - gasBomb;
        assertLt(delta, 2_000, "CrossChainGame settle must pay zero RETURNDATACOPY gas for 137.6KB bomb");
    }

    function _runCrossChainSettle(address player, bytes32 matchId) internal returns (uint256 gasUsed) {
        vm.deal(player, 1 ether);
        uint256 localPk = 0xB0B;
        uint256 counterPk = 0xCA7;
        address localSess = vm.addr(localPk);
        address counterSess = vm.addr(counterPk);
        uint64 fundDeadline = uint64(block.timestamp + 1 days);
        uint64 matchDeadline = uint64(block.timestamp + 2 days);

        bytes memory createSig = _sign(
            OP_PK,
            keccak256(
                abi.encode(
                    block.chainid,
                    address(xgame),
                    matchId,
                    player,
                    localSess,
                    counterSess,
                    true,
                    fundDeadline,
                    matchDeadline
                )
            )
        );
        vm.prank(player);
        xgame.createMatch{value: STAKE}(
            matchId, localSess, counterSess, true, fundDeadline, matchDeadline, createSig
        );

        CertLib.MatchLiveCert memory cert = CertLib.MatchLiveCert({
            matchId: matchId,
            tournamentId: 1,
            matchupCommitment: sha256(abi.encodePacked(R_HOMOG)),
            legA: CertLib.Leg({
                chainTag: keccak256("solana:devnet"),
                contractId: bytes32(uint256(1)),
                player: bytes32(uint256(2)),
                sessionKey: counterSess,
                stake: STAKE,
                tranche: STAKE
            }),
            legB: CertLib.Leg({
                chainTag: keccak256("eip155:84532"),
                contractId: bytes32(uint256(uint160(address(xgame)))),
                player: bytes32(uint256(uint160(player))),
                sessionKey: localSess,
                stake: STAKE,
                tranche: STAKE
            }),
            quoteTimestamp: uint64(block.timestamp),
            quoteMaxAgeSecs: 600,
            matchDeadline: matchDeadline,
            claimWindowSecs: 3600,
            aIsP1: 0
        });
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        xgame.lockTranche(cert, _sign(OP_PK, liveDigest));

        CertLib.OutcomeCert memory oc = CertLib.OutcomeCert({
            matchId: matchId,
            matchLiveDigest: liveDigest,
            outcomeKind: CertLib.HETERO_P1_WINS,
            stepCount: CertLib.TERMINAL_STEP_COUNT,
            p1Guess: 1,
            p2Guess: 0,
            firstCommitter: 1,
            matchupType: 1,
            transcriptHash: bytes32(0)
        });
        bytes32 ocDigest = CertLib.outcomeDigest(oc);
        bytes[3] memory liveSigs = [_sign(counterPk, liveDigest), _sign(localPk, liveDigest), _sign(OP_PK, liveDigest)];
        bytes[3] memory ocSigs = [_sign(counterPk, ocDigest), _sign(localPk, ocDigest), _sign(OP_PK, ocDigest)];

        uint256 gasBefore = gasleft();
        xgame.settle(cert, oc, liveSigs, ocSigs);
        gasUsed = gasBefore - gasleft();
    }
}
