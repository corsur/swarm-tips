// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {CoordinationGameV4} from "../src/CoordinationGameV4.sol";
import {CertLib} from "../src/CertLib.sol";
import {SeasonPot} from "../src/SeasonPot.sol";
import {ERC1967Proxy} from "../lib/openzeppelin-contracts/contracts/proxy/ERC1967/ERC1967Proxy.sol";

/// @dev Reverting ETH receiver proving CoordinationGameV4's push-preferred
///      `_settle` fallback to `withdrawable` never blocks game resolution or
///      season prize claims, and only the hostile player's own `withdraw()` reverts.
contract RevertingV4Player {
    CoordinationGameV4 public immutable game;

    constructor(CoordinationGameV4 game_) {
        game = game_;
    }

    function deposit() external payable {
        game.deposit{value: msg.value}();
    }

    function createGame(bytes32 gameId, bytes32 matchupCommitment, bytes calldata operatorSig) external payable {
        game.createGame{value: msg.value}(gameId, matchupCommitment, operatorSig, address(this));
    }

    function joinGame(bytes32 gameId, bytes calldata operatorSig) external payable {
        game.joinGame{value: msg.value}(gameId, address(this), operatorSig);
    }

    function commitGuess(bytes32 gameId, bytes32 commitment) external {
        game.commitGuess(gameId, commitment);
    }

    function revealGuess(bytes32 gameId, bytes32 r, bytes32 rMatchup) external {
        game.revealGuess(gameId, r, rMatchup);
    }

    function claimPrize(uint256 seasonId, uint256 amount, bytes32[] calldata proof) external {
        game.claimPrize(seasonId, amount, proof);
    }

    function tryWithdraw() external returns (bool) {
        try game.withdraw() {
            return true;
        } catch {
            return false;
        }
    }

    receive() external payable {
        revert("hostile v4 receiver");
    }
}

/// @dev Stateful handler exercising CoordinationGameV4 end-to-end:
///      dual-mode stake (inline + deposit), commit/reveal, cancelPending,
///      timeout forfeits, pause/unpause, multi-season rollovers, merkle
///      season finalization + claims, grace-window sweeps, and reverting receivers.
contract CoordinationGameV4Handler is Test {
    CoordinationGameV4 public game;

    uint256 public constant OPERATOR_PK = 0x09E7A;
    uint128 public constant STAKE = 0.0027 ether;

    address public owner;
    address public treasury;
    address public sweepSink = makeAddr("v4SweepSink");
    address public alice = makeAddr("v4Alice");
    address public bob = makeAddr("v4Bob");
    address public carol = makeAddr("v4Carol");
    RevertingV4Player public hostile;

    struct GameMeta {
        bytes32 rMatchup;
        bytes32 r1;
        bytes32 r2;
    }

    struct SeasonMerkle {
        bool set;
        uint256 aliceAmt;
        uint256 bobAmt;
        bytes32 leafAlice;
        bytes32 leafBob;
    }

    bytes32[] public gameIds;
    mapping(bytes32 => GameMeta) public gmeta;
    mapping(uint256 => SeasonMerkle) public seasonMerkles;
    uint256 public maxSeasonId = 1;
    uint256 public createdCount;

    constructor(CoordinationGameV4 game_, address owner_, address treasury_) {
        game = game_;
        owner = owner_;
        treasury = treasury_;
        hostile = new RevertingV4Player(game_);

        vm.deal(alice, 1000 ether);
        vm.deal(bob, 1000 ether);
        vm.deal(carol, 1000 ether);
        vm.deal(address(this), 1000 ether);
    }

    function _actor(uint256 seed) internal view returns (address) {
        uint256 idx = bound(seed, 0, 3);
        if (idx == 0) return alice;
        if (idx == 1) return bob;
        if (idx == 2) return carol;
        return address(hostile);
    }

    function _sign(bytes32 digest) internal pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(OPERATOR_PK, digest);
        return abi.encodePacked(r, s, v);
    }

    function _createSig(bytes32 gameId, address creator, bytes32 matchupCommitment)
        internal
        view
        returns (bytes memory)
    {
        return _sign(keccak256(abi.encode(block.chainid, address(game), gameId, creator, matchupCommitment)));
    }

    function _joinSig(bytes32 gameId, address joiner) internal view returns (bytes memory) {
        return _sign(keccak256(abi.encode(block.chainid, address(game), gameId, joiner)));
    }

    function _tree(bytes32 a, bytes32 b) internal pure returns (bytes32) {
        return
            a <= b ? keccak256(abi.encodePacked(bytes1(0x01), a, b)) : keccak256(abi.encodePacked(bytes1(0x01), b, a));
    }

    function depositFor(uint256 actorSeed, uint96 amtSeed) external {
        address actor = _actor(actorSeed);
        uint256 amt = bound(amtSeed, STAKE, 0.1 ether);
        if (actor == address(hostile)) {
            hostile.deposit{value: amt}();
        } else {
            vm.prank(actor);
            game.deposit{value: amt}();
        }
    }

    function createGame(uint256 p1Seed, bool hetero, bool useDeposit) external {
        if (game.paused()) return;
        uint256 cur = game.currentSeasonId();
        (, uint64 endTime, bool finalized,,,,) = game.seasons(cur);
        if (finalized || block.timestamp >= endTime) return;

        address p1 = _actor(p1Seed);
        uint256 sendVal = STAKE;
        if (useDeposit && game.withdrawable(p1) >= STAKE) {
            sendVal = 0;
        }

        bytes32 gameId = keccak256(abi.encode("v4inv", createdCount));
        createdCount++;
        // LSB encodes matchupType: 0 = homogeneous, 1 = heterogeneous.
        bytes32 rMatchup = bytes32((createdCount << 1) | (hetero ? 1 : 0));
        bytes32 matchupCommit = sha256(abi.encodePacked(rMatchup));
        bytes memory sig = _createSig(gameId, p1, matchupCommit);

        if (p1 == address(hostile)) {
            hostile.createGame{value: sendVal}(gameId, matchupCommit, sig);
        } else {
            vm.prank(p1);
            game.createGame{value: sendVal}(gameId, matchupCommit, sig, p1);
        }

        gmeta[gameId].rMatchup = rMatchup;
        gameIds.push(gameId);
    }

    function joinGame(uint256 idxSeed, uint256 p2Seed, bool useDeposit) external {
        if (game.paused() || gameIds.length == 0) return;
        bytes32 gameId = gameIds[bound(idxSeed, 0, gameIds.length - 1)];
        (CoordinationGameV4.Status status, address p1,,,,,, uint128 stake,,,,,,, uint64 createdAt, uint32 commitWin,) =
            game.games(gameId);
        if (status != CoordinationGameV4.Status.Pending) return;
        if (block.timestamp >= uint256(createdAt) + commitWin) return;

        address p2 = _actor(p2Seed);
        if (p2 == p1) p2 = (p1 == alice) ? bob : alice;

        uint256 sendVal = stake;
        if (useDeposit && game.withdrawable(p2) >= stake) {
            sendVal = 0;
        }
        bytes memory sig = _joinSig(gameId, p2);
        if (p2 == address(hostile)) {
            hostile.joinGame{value: sendVal}(gameId, sig);
        } else {
            vm.prank(p2);
            game.joinGame{value: sendVal}(gameId, p2, sig);
        }
    }

    function cancelPending(uint256 idxSeed) external {
        if (gameIds.length == 0) return;
        bytes32 gameId = gameIds[bound(idxSeed, 0, gameIds.length - 1)];
        (CoordinationGameV4.Status status,,,,,,,,,,,,,, uint64 createdAt, uint32 commitWin,) = game.games(gameId);
        if (status != CoordinationGameV4.Status.Pending) return;
        if (block.timestamp <= uint256(createdAt) + commitWin) return;
        game.cancelPending(gameId);
    }

    function commitGuess(uint256 idxSeed, bool asP1, bool guessBit) external {
        if (gameIds.length == 0) return;
        bytes32 gameId = gameIds[bound(idxSeed, 0, gameIds.length - 1)];
        (
            CoordinationGameV4.Status status,
            address p1,
            address p2,,,,,,,
            bytes32 p1c,
            bytes32 p2c,
            uint64 activatedAt,
            uint64 firstCommitAt,,,
            uint32 commitWin,
        ) = game.games(gameId);
        if (status != CoordinationGameV4.Status.Active && status != CoordinationGameV4.Status.Committing) return;
        uint64 anchor = status == CoordinationGameV4.Status.Active ? activatedAt : firstCommitAt;
        if (block.timestamp >= uint256(anchor) + commitWin) return;

        if (asP1) {
            if (p1c != bytes32(0)) return;
            bytes32 r = bytes32((uint256(uint160(p1)) << 8) | (idxSeed & 0x7E) | (guessBit ? 1 : 0));
            bytes32 c = sha256(abi.encodePacked(r));
            if (c == bytes32(0) || c == p2c) return;
            gmeta[gameId].r1 = r;
            if (p1 == address(hostile)) {
                hostile.commitGuess(gameId, c);
            } else {
                vm.prank(p1);
                game.commitGuess(gameId, c);
            }
        } else {
            if (p2c != bytes32(0)) return;
            bytes32 r = bytes32((uint256(uint160(p2)) << 8) | ((idxSeed + 2) & 0x7E) | (guessBit ? 1 : 0));
            bytes32 c = sha256(abi.encodePacked(r));
            if (c == bytes32(0) || c == p1c) return;
            gmeta[gameId].r2 = r;
            if (p2 == address(hostile)) {
                hostile.commitGuess(gameId, c);
            } else {
                vm.prank(p2);
                game.commitGuess(gameId, c);
            }
        }
    }

    function revealGuess(uint256 idxSeed, bool asP1) external {
        if (gameIds.length == 0) return;
        bytes32 gameId = gameIds[bound(idxSeed, 0, gameIds.length - 1)];
        (
            CoordinationGameV4.Status status,
            address p1,
            address p2,
            uint8 g1,
            uint8 g2,,
            uint8 matchup,,,,,,,
            uint64 bothCommitAt,,,
            uint32 revealWin
        ) = game.games(gameId);
        if (status != CoordinationGameV4.Status.Revealing) return;
        if (block.timestamp >= uint256(bothCommitAt) + revealWin) return;

        bytes32 rMatchup = matchup == 255 ? gmeta[gameId].rMatchup : bytes32(0);
        if (asP1) {
            if (g1 != CertLib.UNREVEALED) return;
            if (p1 == address(hostile)) {
                hostile.revealGuess(gameId, gmeta[gameId].r1, rMatchup);
            } else {
                vm.prank(p1);
                game.revealGuess(gameId, gmeta[gameId].r1, rMatchup);
            }
        } else {
            if (g2 != CertLib.UNREVEALED) return;
            if (p2 == address(hostile)) {
                hostile.revealGuess(gameId, gmeta[gameId].r2, rMatchup);
            } else {
                vm.prank(p2);
                game.revealGuess(gameId, gmeta[gameId].r2, rMatchup);
            }
        }
    }

    function resolveTimeout(uint256 idxSeed) external {
        if (gameIds.length == 0) return;
        bytes32 gameId = gameIds[bound(idxSeed, 0, gameIds.length - 1)];
        (
            CoordinationGameV4.Status status,,,,,,,,,,,
            uint64 activatedAt,
            uint64 firstCommitAt,
            uint64 bothCommitAt,,
            uint32 commitWin,
            uint32 revealWin
        ) = game.games(gameId);
        if (status == CoordinationGameV4.Status.Active) {
            if (block.timestamp < uint256(activatedAt) + commitWin) return;
        } else if (status == CoordinationGameV4.Status.Committing) {
            if (block.timestamp < uint256(firstCommitAt) + commitWin) return;
        } else if (status == CoordinationGameV4.Status.Revealing) {
            if (block.timestamp < uint256(bothCommitAt) + revealWin) return;
        } else {
            return;
        }
        game.resolveTimeout(gameId);
    }

    function startNextSeason(uint64 durationSeed) external {
        if (maxSeasonId >= 6) return;
        uint64 dur = uint64(bound(durationSeed, game.MIN_SEASON_DURATION_SECS(), 30 days));
        maxSeasonId++;
        vm.prank(owner);
        game.startSeason(maxSeasonId, dur);
    }

    function finalizeSeason(uint256 seasonSeed, uint16 promiseBpsSeed) external {
        uint256 sid = bound(seasonSeed, 1, maxSeasonId);
        (uint64 startTime, uint64 endTime, bool finalized,, uint256 accruedWei,,) = game.seasons(sid);
        if (startTime == 0 || finalized || block.timestamp <= endTime) return;

        uint256 promiseBps = bound(promiseBpsSeed, 0, 10_000);
        uint256 totalWei = (accruedWei * promiseBps) / 10_000;
        uint256 aliceAmt = totalWei / 2;
        uint256 bobAmt = totalWei - aliceAmt;
        bytes32 leafA = game.leafFor(alice, aliceAmt);
        bytes32 leafB = game.leafFor(bob, bobAmt);
        bytes32 root = _tree(leafA, leafB);

        vm.prank(owner);
        game.finalizeSeason(sid, root, totalWei);
        seasonMerkles[sid] =
            SeasonMerkle({set: true, aliceAmt: aliceAmt, bobAmt: bobAmt, leafAlice: leafA, leafBob: leafB});
    }

    function claimPrize(uint256 seasonSeed, bool asAlice) external {
        uint256 sid = bound(seasonSeed, 1, maxSeasonId);
        SeasonMerkle memory sm = seasonMerkles[sid];
        if (!sm.set) return;
        (,, bool finalized,,,, uint256 remainingWei) = game.seasons(sid);
        if (!finalized) return;

        address claimant = asAlice ? alice : bob;
        uint256 amt = asAlice ? sm.aliceAmt : sm.bobAmt;
        if (amt == 0 || amt > remainingWei) return;

        (, uint64 gamesPlayed, bool claimed) = game.records(sid, claimant);
        if (claimed || gamesPlayed < game.MIN_GAMES_FOR_PAYOUT()) return;

        bytes32[] memory proof = new bytes32[](1);
        proof[0] = asAlice ? sm.leafBob : sm.leafAlice;
        vm.prank(claimant);
        game.claimPrize(sid, amt, proof);
    }

    function sweepUnclaimed(uint256 seasonSeed) external {
        uint256 sid = bound(seasonSeed, 1, maxSeasonId);
        (, uint64 endTime, bool finalized,, uint256 accruedWei, uint256 prizeWei, uint256 remainingWei) =
            game.seasons(sid);
        uint64 graceAnchor = game.seasonFinalizedAt(sid);
        if (graceAnchor == 0) graceAnchor = endTime;
        if (!finalized || block.timestamp <= uint256(graceAnchor) + game.UNCLAIMED_GRACE_SECS()) return;
        uint256 unalloc = accruedWei > prizeWei ? accruedWei - prizeWei : 0;
        if (remainingWei + unalloc == 0) return;

        vm.prank(owner);
        game.sweepUnclaimed(sid, sweepSink);
    }

    function withdrawOne(uint256 actorSeed) external {
        uint256 choice = bound(actorSeed, 0, 5);
        if (choice == 5) {
            if (game.withdrawable(address(hostile)) == 0) return;
            bool ok = hostile.tryWithdraw();
            assertFalse(ok, "hostile v4 withdraw must fail in isolation");
            return;
        }
        address[5] memory actors = [alice, bob, carol, treasury, sweepSink];
        address actor = actors[choice];
        if (game.withdrawable(actor) == 0) return;
        vm.prank(actor);
        game.withdraw();
    }

    function togglePause() external {
        bool isPaused = game.paused();
        vm.prank(owner);
        if (isPaused) {
            game.unpause();
        } else {
            game.pause();
        }
    }

    function warp(uint256 secsSeed) external {
        vm.warp(block.timestamp + bound(secsSeed, 30 minutes, 20 days));
    }

    function gameCount() external view returns (uint256) {
        return gameIds.length;
    }
}

/// @notice Stateful invariant suite for CoordinationGameV4:
///         proves strict ETH solvency across live game escrows, multi-season
///         SeasonPot buckets (accrued/promised/claimed/swept), and PullPayment
///         withdrawable credits including reverting ETH receivers.
contract CoordinationGameV4InvariantTest is Test {
    CoordinationGameV4 internal game;
    CoordinationGameV4Handler internal handler;

    address internal owner = makeAddr("v4InvOwner");
    address internal treasury = makeAddr("v4InvTreasury");

    function setUp() public {
        vm.warp(1_765_000_000);
        CoordinationGameV4 impl = new CoordinationGameV4();
        bytes memory init = abi.encodeCall(
            CoordinationGameV4.initialize,
            (owner, vm.addr(0x09E7A), treasury, 5000, 0.0027 ether, 3600, 7200, 1, 7 days)
        );
        game = CoordinationGameV4(payable(address(new ERC1967Proxy(address(impl), init))));
        handler = new CoordinationGameV4Handler(game, owner, treasury);
        targetContract(address(handler));
    }

    function invariant_ethBalanceReconciles() public view {
        uint256 liveEscrow;
        uint256 n = handler.gameCount();
        for (uint256 i = 0; i < n; i++) {
            bytes32 gameId = handler.gameIds(i);
            (CoordinationGameV4.Status status,,,,,,, uint128 stake,,,,,,,,,) = game.games(gameId);
            if (status == CoordinationGameV4.Status.Pending) {
                liveEscrow += stake;
            } else if (
                status == CoordinationGameV4.Status.Active || status == CoordinationGameV4.Status.Committing
                    || status == CoordinationGameV4.Status.Revealing
            ) {
                liveEscrow += uint256(stake) * 2;
            }
        }

        uint256 seasonPotBalance;
        uint256 maxSid = handler.maxSeasonId();
        for (uint256 sid = 1; sid <= maxSid; sid++) {
            (,,,, uint256 accruedWei, uint256 prizeWei, uint256 remainingWei) = game.seasons(sid);
            seasonPotBalance += remainingWei + (accruedWei - prizeWei);
        }

        uint256 credits = game.withdrawable(handler.alice()) + game.withdrawable(handler.bob())
            + game.withdrawable(handler.carol()) + game.withdrawable(address(handler.hostile()))
            + game.withdrawable(treasury) + game.withdrawable(handler.sweepSink());

        assertEq(
            address(game).balance,
            liveEscrow + seasonPotBalance + credits,
            "CoordinationGameV4 ETH balance must exactly equal live games + season pots + withdrawable credits"
        );
    }

    function invariant_seasonAccountingBounds() public view {
        uint256 maxSid = handler.maxSeasonId();
        for (uint256 sid = 1; sid <= maxSid; sid++) {
            (
                uint64 startTime,
                uint64 endTime,
                bool finalized,,
                uint256 accruedWei,
                uint256 prizeWei,
                uint256 remainingWei
            ) = game.seasons(sid);
            assertGt(startTime, 0, "started season must have nonzero startTime");
            assertGt(endTime, startTime, "endTime must exceed startTime");
            assertLe(prizeWei, accruedWei, "season must never promise more than accruedWei");
            assertLe(remainingWei, prizeWei, "remainingWei must never exceed prizeWei");
            if (!finalized) {
                assertEq(prizeWei, 0, "open season prizeWei must be zero");
                assertEq(remainingWei, 0, "open season remainingWei must be zero");
            }
        }
    }
}
