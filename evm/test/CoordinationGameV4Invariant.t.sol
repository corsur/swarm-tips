// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {MessageHashUtils} from "@openzeppelin/contracts/utils/cryptography/MessageHashUtils.sol";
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

/// @dev Stateful handler exercising CoordinationGameV4 end-to-end (ISA-CHAIN-GAP-2):
///      dual-mode stake (inline + deposit), full session lifecycle (`openSession`,
///      `openSessionAndDeposit`, `authorizeSession`, `revokeSession`,
///      `setSessionSpendCap`, delegated moves, expired-key handoff), `withdrawFor`,
///      live `setConfig` rotations, commit/reveal, `cancelPending`, timeout forfeits,
///      pause/unpause, multi-season rollovers, resolving in-flight games AFTER
///      `finalizeSeason` with no newer open season (`ISA-CHAIN-6`), merkle season
///      finalization + claims, grace-window sweeps, and reverting receivers.
contract CoordinationGameV4Handler is Test {
    CoordinationGameV4 public game;

    uint256 public constant OPERATOR_PK_1 = 0x09E7A;
    uint256 public constant OPERATOR_PK_2 = 0x09E7B;
    uint256 public activeOperatorPk = OPERATOR_PK_1;

    uint256 public constant ALICE_PK = 0xA11CE1;
    uint256 public constant BOB_PK = 0xB0B2;
    uint256 public constant CAROL_PK = 0xCA2013;

    address public owner;
    address public treasuryA;
    address public treasuryB = makeAddr("v4TreasuryB");
    address public sweepSink = makeAddr("v4SweepSink");
    address public alice;
    address public bob;
    address public carol;
    RevertingV4Player public hostile;
    address[5] public sessionKeys;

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

    struct FinalizedSnapshot {
        bool set;
        bool swept;
        uint256 accruedWei;
        uint64 aliceGames;
        uint64 aliceWins;
        uint64 bobGames;
        uint64 bobWins;
        uint64 carolGames;
        uint64 carolWins;
        uint64 hostileGames;
        uint64 hostileWins;
    }

    bytes32[] public gameIds;
    mapping(bytes32 => GameMeta) public gmeta;
    mapping(uint256 => SeasonMerkle) public seasonMerkles;
    mapping(uint256 => FinalizedSnapshot) public finalizedSnapshots;
    uint256 public maxSeasonId = 1;
    uint256 public createdCount;

    constructor(CoordinationGameV4 game_, address owner_, address treasuryA_) {
        game = game_;
        owner = owner_;
        treasuryA = treasuryA_;
        alice = vm.addr(ALICE_PK);
        bob = vm.addr(BOB_PK);
        carol = vm.addr(CAROL_PK);
        hostile = new RevertingV4Player(game_);

        for (uint256 i = 0; i < 5; i++) {
            sessionKeys[i] = vm.addr(0x5E5500 + i);
            vm.deal(sessionKeys[i], 100 ether);
        }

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

    function _walletActor(uint256 seed) internal view returns (address wallet, uint256 pk) {
        uint256 idx = bound(seed, 0, 2);
        if (idx == 0) return (alice, ALICE_PK);
        if (idx == 1) return (bob, BOB_PK);
        return (carol, CAROL_PK);
    }

    function _signOp(bytes32 digest) internal view returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(activeOperatorPk, digest);
        return abi.encodePacked(r, s, v);
    }

    function _createSig(bytes32 gameId, address creator, bytes32 matchupCommitment)
        internal
        view
        returns (bytes memory)
    {
        return _signOp(keccak256(abi.encode(block.chainid, address(game), gameId, creator, matchupCommitment)));
    }

    function _joinSig(bytes32 gameId, address joiner) internal view returns (bytes memory) {
        return _signOp(keccak256(abi.encode(block.chainid, address(game), gameId, joiner)));
    }

    function _tree(bytes32 a, bytes32 b) internal pure returns (bytes32) {
        return
            a <= b ? keccak256(abi.encodePacked(bytes1(0x01), a, b)) : keccak256(abi.encodePacked(bytes1(0x01), b, a));
    }

    function _activeSessionKey(address player) internal view returns (address) {
        (address sk, uint64 exp) = game.sessions(player);
        if (sk != address(0) && block.timestamp < exp) return sk;
        return address(0);
    }

    function _sessionCanRegister(address player, address sk) internal view returns (bool) {
        if (sk == address(0) || sk == player) return false;
        address curOwner = game.sessionOwner(sk);
        if (curOwner != address(0) && curOwner != player) {
            (address ownerSk, uint64 ownerExp) = game.sessions(curOwner);
            if (ownerSk == sk && block.timestamp < ownerExp) return false;
        }
        return true;
    }

    // --- Session lifecycle actions (ISA-CHAIN-GAP-2) -----------------------

    function openSessionOne(uint256 walletSeed, uint256 skSeed, uint32 ttlSeed, uint64 gasSeed) external {
        (address wallet,) = _walletActor(walletSeed);
        address sk = sessionKeys[bound(skSeed, 0, 4)];
        if (!_sessionCanRegister(wallet, sk)) return;
        uint64 expiry = uint64(block.timestamp) + uint64(bound(ttlSeed, 5 minutes, game.MAX_SESSION_TTL()));
        uint256 gasAmt = bound(gasSeed, 0, 0.01 ether);
        vm.prank(wallet);
        game.openSession{value: gasAmt}(sk, expiry);
    }

    function openSessionAndDepositOne(
        uint256 walletSeed,
        uint256 skSeed,
        uint32 ttlSeed,
        uint64 gasSeed,
        uint96 stakeSeed
    ) external {
        (address wallet,) = _walletActor(walletSeed);
        address sk = sessionKeys[bound(skSeed, 0, 4)];
        if (!_sessionCanRegister(wallet, sk)) return;
        uint64 expiry = uint64(block.timestamp) + uint64(bound(ttlSeed, 5 minutes, game.MAX_SESSION_TTL()));
        uint256 gasAmt = bound(gasSeed, 0, 0.005 ether);
        uint256 curStake = game.stakeWei();
        uint256 staked = bound(stakeSeed, curStake, curStake * 4);
        vm.prank(wallet);
        game.openSessionAndDeposit{value: gasAmt + staked}(sk, expiry, gasAmt);
    }

    function authorizeSessionOne(uint256 walletSeed, uint256 skSeed, uint32 ttlSeed) external {
        (address wallet, uint256 pk) = _walletActor(walletSeed);
        address sk = sessionKeys[bound(skSeed, 0, 4)];
        if (!_sessionCanRegister(wallet, sk)) return;
        uint64 expiry = uint64(block.timestamp) + uint64(bound(ttlSeed, 5 minutes, game.MAX_SESSION_TTL()));
        bytes32 digest = MessageHashUtils.toEthSignedMessageHash(game.sessionAuthDigest(wallet, sk, expiry));
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(pk, digest);
        vm.prank(sk);
        game.authorizeSession(wallet, sk, expiry, abi.encodePacked(r, s, v));
    }

    function revokeSessionOne(uint256 walletSeed) external {
        (address wallet,) = _walletActor(walletSeed);
        vm.prank(wallet);
        game.revokeSession();
    }

    function setSessionSpendCapOne(uint256 walletSeed, uint96 capSeed) external {
        (address wallet,) = _walletActor(walletSeed);
        uint256 bal = game.withdrawable(wallet);
        uint256 cap = bal == 0 ? 0 : bound(capSeed, 0, bal);
        vm.prank(wallet);
        game.setSessionSpendCap(cap);
    }

    // --- Funding & game lifecycle -----------------------------------------

    function depositFor(uint256 actorSeed, uint96 amtSeed) external {
        address actor = _actor(actorSeed);
        uint256 curStake = game.stakeWei();
        uint256 amt = bound(amtSeed, curStake, curStake * 5);
        if (actor == address(hostile)) {
            hostile.deposit{value: amt}();
        } else {
            vm.prank(actor);
            game.deposit{value: amt}();
        }
    }

    function createGame(uint256 p1Seed, bool hetero, bool useDeposit, bool useSession) external {
        if (game.paused()) return;
        uint256 cur = game.currentSeasonId();
        (, uint64 endTime, bool finalized,,,,) = game.seasons(cur);
        if (finalized || block.timestamp >= endTime) return;

        address p1 = _actor(p1Seed);
        uint256 curStake = game.stakeWei();
        bytes32 gameId = keccak256(abi.encode("v4inv", createdCount));
        createdCount++;
        bytes32 rMatchup = bytes32((createdCount << 1) | (hetero ? 1 : 0));
        bytes32 matchupCommit = sha256(abi.encodePacked(rMatchup));
        bytes memory sig = _createSig(gameId, p1, matchupCommit);

        if (p1 == address(hostile)) {
            uint256 sendVal = (useDeposit && game.withdrawable(p1) >= curStake) ? 0 : curStake;
            hostile.createGame{value: sendVal}(gameId, matchupCommit, sig);
        } else {
            address sk = useSession ? _activeSessionKey(p1) : address(0);
            address caller = sk != address(0) ? sk : p1;
            uint256 sendVal = curStake;
            if (useDeposit && game.withdrawable(p1) >= curStake) {
                if (caller == p1) {
                    sendVal = 0;
                } else if (game.sessionSpentWei(p1) + curStake <= game.sessionMaxSpendWei(p1)) {
                    sendVal = 0;
                }
            }
            vm.prank(caller);
            game.createGame{value: sendVal}(gameId, matchupCommit, sig, p1);
        }

        gmeta[gameId].rMatchup = rMatchup;
        gameIds.push(gameId);
    }

    function joinGame(uint256 idxSeed, uint256 p2Seed, bool useDeposit, bool useSession) external {
        if (game.paused() || gameIds.length == 0) return;
        bytes32 gameId = gameIds[bound(idxSeed, 0, gameIds.length - 1)];
        (CoordinationGameV4.Status status, address p1,,,,,, uint128 stake,,,,,,, uint64 createdAt, uint32 commitWin,) =
            game.games(gameId);
        if (status != CoordinationGameV4.Status.Pending) return;
        if (block.timestamp >= uint256(createdAt) + commitWin) return;

        address p2 = _actor(p2Seed);
        if (p2 == p1) p2 = (p1 == alice) ? bob : alice;

        bytes memory sig = _joinSig(gameId, p2);
        if (p2 == address(hostile)) {
            uint256 sendVal = (useDeposit && game.withdrawable(p2) >= stake) ? 0 : stake;
            hostile.joinGame{value: sendVal}(gameId, sig);
        } else {
            address sk = useSession ? _activeSessionKey(p2) : address(0);
            address caller = sk != address(0) ? sk : p2;
            uint256 sendVal = stake;
            if (useDeposit && game.withdrawable(p2) >= stake) {
                if (caller == p2) {
                    sendVal = 0;
                } else if (game.sessionSpentWei(p2) + stake <= game.sessionMaxSpendWei(p2)) {
                    sendVal = 0;
                }
            }
            vm.prank(caller);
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

    function commitGuess(uint256 idxSeed, bool asP1, bool guessBit, bool useSession) external {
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
                address sk = useSession ? _activeSessionKey(p1) : address(0);
                vm.prank(sk != address(0) ? sk : p1);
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
                address sk = useSession ? _activeSessionKey(p2) : address(0);
                vm.prank(sk != address(0) ? sk : p2);
                game.commitGuess(gameId, c);
            }
        }
    }

    function revealGuess(uint256 idxSeed, bool asP1, bool useSession) external {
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
                address sk = useSession ? _activeSessionKey(p1) : address(0);
                vm.prank(sk != address(0) ? sk : p1);
                game.revealGuess(gameId, gmeta[gameId].r1, rMatchup);
            }
        } else {
            if (g2 != CertLib.UNREVEALED) return;
            if (p2 == address(hostile)) {
                hostile.revealGuess(gameId, gmeta[gameId].r2, rMatchup);
            } else {
                address sk = useSession ? _activeSessionKey(p2) : address(0);
                vm.prank(sk != address(0) ? sk : p2);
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

    function _doFinalizeSeason(uint256 sid, uint16 promiseBpsSeed) internal {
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

        // Snapshot exact finalized season state to assert ISA-CHAIN-6 immutability.
        (uint64 aw, uint64 ag,) = game.records(sid, alice);
        (uint64 bw, uint64 bg,) = game.records(sid, bob);
        (uint64 cw, uint64 cg,) = game.records(sid, carol);
        (uint64 hw, uint64 hg,) = game.records(sid, address(hostile));
        finalizedSnapshots[sid] = FinalizedSnapshot({
            set: true,
            swept: false,
            accruedWei: accruedWei,
            aliceGames: ag,
            aliceWins: aw,
            bobGames: bg,
            bobWins: bw,
            carolGames: cg,
            carolWins: cw,
            hostileGames: hg,
            hostileWins: hw
        });
    }

    function finalizeSeason(uint256 seasonSeed, uint16 promiseBpsSeed) external {
        uint256 sid = bound(seasonSeed, 1, maxSeasonId);
        _doFinalizeSeason(sid, promiseBpsSeed);
    }

    /// @dev Explicitly exercises ISA-CHAIN-6: finalize the current season (without
    ///      opening a new season) and immediately resolve any expired in-flight game.
    function finalizeCurrentAndResolveInFlight(uint256 idxSeed, uint16 promiseBpsSeed) external {
        uint256 cur = game.currentSeasonId();
        (, uint64 endTime, bool finalized,,,,) = game.seasons(cur);
        if (!finalized) {
            if (block.timestamp <= endTime) {
                vm.warp(uint256(endTime) + 1);
            }
            _doFinalizeSeason(cur, promiseBpsSeed);
        }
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
        uint256 deadline;
        if (status == CoordinationGameV4.Status.Active) deadline = uint256(activatedAt) + commitWin;
        else if (status == CoordinationGameV4.Status.Committing) deadline = uint256(firstCommitAt) + commitWin;
        else if (status == CoordinationGameV4.Status.Revealing) deadline = uint256(bothCommitAt) + revealWin;
        else return;
        if (block.timestamp < deadline) vm.warp(deadline);
        game.resolveTimeout(gameId);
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
        game.sweepUnclaimed(sid, game.treasury());
        finalizedSnapshots[sid].swept = true;
    }

    function withdrawOne(uint256 actorSeed) external {
        uint256 choice = bound(actorSeed, 0, 6);
        if (choice == 6) {
            if (game.withdrawable(address(hostile)) == 0) return;
            bool ok = hostile.tryWithdraw();
            assertFalse(ok, "hostile v4 withdraw must fail in isolation");
            return;
        }
        address[6] memory actors = [alice, bob, carol, treasuryA, treasuryB, sweepSink];
        address actor = actors[choice];
        if (game.withdrawable(actor) == 0) return;
        vm.prank(actor);
        game.withdraw();
    }

    function withdrawForOne(uint256 targetSeed, uint8 callerMode) external {
        address[5] memory targets = [alice, bob, carol, treasuryA, treasuryB];
        address target = targets[bound(targetSeed, 0, 4)];
        if (game.withdrawable(target) == 0) return;
        uint8 mode = callerMode % 3;
        address caller = owner;
        if (mode == 1) {
            caller = target;
        } else if (mode == 2) {
            address sk = _activeSessionKey(target);
            caller = sk != address(0) ? sk : owner;
        }
        vm.prank(caller);
        game.withdrawFor(target);
    }

    function setConfigOne(
        bool useOp2,
        bool useTreasuryB,
        uint16 splitSeed,
        uint128 stakeSeed,
        uint32 commitSeed,
        uint32 revealSeed
    ) external {
        uint256 nextPk = useOp2 ? OPERATOR_PK_2 : OPERATOR_PK_1;
        address nextTreasury = useTreasuryB ? treasuryB : treasuryA;
        uint16 splitBps = uint16(bound(splitSeed, 2000, 8000));
        uint128 nextStake = uint128(bound(stakeSeed, 0.001 ether, 0.02 ether));
        uint32 commitWin = uint32(bound(commitSeed, 1800, 7200));
        uint32 revealWin = uint32(bound(revealSeed, 1800, 10800));
        vm.prank(owner);
        game.setConfig(vm.addr(nextPk), nextTreasury, splitBps, nextStake, commitWin, revealWin);
        activeOperatorPk = nextPk;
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

/// @notice Stateful invariant suite for CoordinationGameV4 (ISA-CHAIN-GAP-2):
///         1) Strict ETH solvency across live games, multi-season SeasonPot
///            buckets, and PullPayment credits (including rotated treasuries &
///            reverting ETH receivers).
///         2) Season accounting bounds.
///         3) Session ownership bijection across open/authorize/revoke/expiry.
///         4) `withdrawable[p] == 0 => sessionMaxSpendWei[p] <= sessionSpentWei[p]`
///            (ISA-CHAIN-7).
///         5) Finalized seasons' `accruedWei` and `records[sid][p].{games, wins}`
///            never mutate post-finalization (ISA-CHAIN-6).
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
            + game.withdrawable(handler.treasuryA()) + game.withdrawable(handler.treasuryB())
            + game.withdrawable(handler.sweepSink());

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

    /// ISA-CHAIN-GAP-2 (a): `sessionOwner[sk] == p` implies `sessions[p].sessionKey == sk`,
    /// every active unexpired session `sessions[p].sessionKey == sk` maps back via
    /// `sessionOwner[sk] == p`, and no two wallets ever share an active session key.
    function invariant_sessionOwnerBijection() public view {
        for (uint256 i = 0; i < 5; i++) {
            address sk = handler.sessionKeys(i);
            address p = game.sessionOwner(sk);
            if (p != address(0)) {
                (address recordedSk,) = game.sessions(p);
                assertEq(recordedSk, sk, "sessionOwner[sk] == p must imply sessions[p].sessionKey == sk");
            }
        }

        address[3] memory wallets = [handler.alice(), handler.bob(), handler.carol()];
        for (uint256 i = 0; i < 3; i++) {
            (address sk, uint64 exp) = game.sessions(wallets[i]);
            if (sk == address(0)) continue;
            if (block.timestamp < exp) {
                assertEq(
                    game.sessionOwner(sk),
                    wallets[i],
                    "active unexpired session must map back through sessionOwner[sk]"
                );
            } else if (game.sessionOwner(sk) != wallets[i]) {
                assertGe(block.timestamp, exp, "reassigned sessionKey must only leave an expired prior entry");
            }
        }
    }

    /// ISA-CHAIN-7 / ISA-CHAIN-GAP-2 (b): `withdrawable[p] == 0 => sessionMaxSpendWei[p] <= sessionSpentWei[p]`,
    /// and unused session spend authority never exceeds `withdrawable[p]`.
    function invariant_withdrawableZeroImpliesNoUnusedSessionCap() public view {
        address[4] memory players = [handler.alice(), handler.bob(), handler.carol(), address(handler.hostile())];
        for (uint256 i = 0; i < 4; i++) {
            address p = players[i];
            uint256 bal = game.withdrawable(p);
            uint256 maxSpend = game.sessionMaxSpendWei(p);
            uint256 spent = game.sessionSpentWei(p);
            if (bal == 0) {
                assertLe(maxSpend, spent, "withdrawable == 0 must imply zero unused session spend cap");
            } else if (maxSpend > spent) {
                assertLe(maxSpend - spent, bal, "unused session spend cap must never exceed withdrawable balance");
            }
        }
    }

    /// ISA-CHAIN-6 / ISA-CHAIN-GAP-2 (c): Once a season is finalized, its
    /// `accruedWei` never increases (stays exact before sweep, equals `prizeWei`
    /// after sweep) and every player's `records[sid][p].{games, wins}` are strictly frozen.
    function invariant_finalizedSeasonsFrozen() public view {
        uint256 maxSid = handler.maxSeasonId();
        for (uint256 sid = 1; sid <= maxSid; sid++) {
            (
                bool set,
                bool swept,
                uint256 snapAccrued,
                uint64 ag,
                uint64 aw,
                uint64 bg,
                uint64 bw,
                uint64 cg,
                uint64 cw,
                uint64 hg,
                uint64 hw
            ) = handler.finalizedSnapshots(sid);
            if (!set) continue;

            (,, bool finalized,, uint256 accruedWei, uint256 prizeWei,) = game.seasons(sid);
            assertTrue(finalized, "finalized season must remain finalized");
            if (!swept) {
                assertEq(accruedWei, snapAccrued, "finalized season accruedWei must never mutate before sweep");
            } else {
                assertEq(accruedWei, prizeWei, "swept season accruedWei must equal prizeWei");
                assertLe(accruedWei, snapAccrued, "finalized season accruedWei must never increase");
            }

            (uint64 curAw, uint64 curAg,) = game.records(sid, handler.alice());
            (uint64 curBw, uint64 curBg,) = game.records(sid, handler.bob());
            (uint64 curCw, uint64 curCg,) = game.records(sid, handler.carol());
            (uint64 curHw, uint64 curHg,) = game.records(sid, address(handler.hostile()));
            assertEq(curAg, ag, "finalized alice games must stay frozen");
            assertEq(curAw, aw, "finalized alice wins must stay frozen");
            assertEq(curBg, bg, "finalized bob games must stay frozen");
            assertEq(curBw, bw, "finalized bob wins must stay frozen");
            assertEq(curCg, cg, "finalized carol games must stay frozen");
            assertEq(curCw, cw, "finalized carol wins must stay frozen");
            assertEq(curHg, hg, "finalized hostile games must stay frozen");
            assertEq(curHw, hw, "finalized hostile wins must stay frozen");
        }
    }
}
