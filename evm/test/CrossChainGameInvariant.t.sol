// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {CrossChainGame} from "../src/CrossChainGame.sol";
import {CertLib} from "../src/CertLib.sol";
import {ERC1967Proxy} from "../lib/openzeppelin-contracts/contracts/proxy/ERC1967/ERC1967Proxy.sol";

/// @dev Hostile player contract that reverts on ETH receive to prove
///      CrossChainGame's push-preferred `_settle` fallback to `withdrawable`
///      never blocks settlement, refunds, or tranche release.
contract RevertingCrossChainPlayer {
    CrossChainGame public immutable game;

    constructor(CrossChainGame game_) {
        game = game_;
    }

    function createMatch(
        bytes32 matchId,
        address sessionKey,
        address counterSessionKey,
        bool playerIsP1,
        uint64 fundDeadline,
        uint64 matchDeadline,
        bytes calldata operatorSig
    ) external payable {
        game.createMatch{value: msg.value}(
            matchId, sessionKey, counterSessionKey, playerIsP1, fundDeadline, matchDeadline, operatorSig
        );
    }

    function tryWithdraw() external returns (bool) {
        try game.withdraw() {
            return true;
        } catch {
            return false;
        }
    }

    receive() external payable {
        revert("hostile cross-chain receiver");
    }
}

/// @dev Handler driving randomized lifecycles including `pause`/`unpause`,
///      counter-equivocation & local-equivocation slashing, refund paths,
///      owner pool/prize sweeps, both player seats, and a reverting ETH receiver.
contract Handler is Test {
    CrossChainGame public game;

    uint256 public operatorPk = 0xA11CE;
    uint256 public localPk = 0xB0B;
    uint256 public counterPk = 0xCA7;
    address public player = makeAddr("invPlayer");
    address public treasury;
    address public owner;
    RevertingCrossChainPlayer public hostilePlayer;

    uint128 public constant STAKE = 0.0025 ether;
    uint128 public constant MAX_TRANCHE = 0.005 ether;
    uint32 public constant CLAIM_WINDOW = 3600;
    bytes32 public constant R_MATCHUP = bytes32(uint256(0xE1));

    struct MatchMeta {
        address playerAddr;
        bool playerIsP1;
        uint64 quoteTimestamp;
        uint64 matchDeadline;
        uint128 tranche;
    }

    bytes32[] public openMatches;
    mapping(bytes32 => MatchMeta) public meta;
    uint256 public createdCount;

    constructor(CrossChainGame game_, address owner_, address treasury_) {
        game = game_;
        owner = owner_;
        treasury = treasury_;
        hostilePlayer = new RevertingCrossChainPlayer(game_);
        vm.deal(player, 1000 ether);
        vm.deal(address(this), 1000 ether);
    }

    function _legB(address playerAddr, uint128 tranche) internal view returns (CertLib.Leg memory) {
        return CertLib.Leg({
            chainTag: keccak256("eip155:84532"),
            contractId: bytes32(uint256(uint160(address(game)))),
            player: bytes32(uint256(uint160(playerAddr))),
            sessionKey: vm.addr(localPk),
            stake: STAKE,
            tranche: tranche
        });
    }

    function _cert(bytes32 id) internal view returns (CertLib.MatchLiveCert memory) {
        MatchMeta memory mm = meta[id];
        return CertLib.MatchLiveCert({
            matchId: id,
            tournamentId: 1,
            matchupCommitment: sha256(abi.encodePacked(R_MATCHUP)),
            legA: CertLib.Leg({
                chainTag: keccak256("solana:devnet"),
                contractId: bytes32(uint256(1)),
                player: bytes32(uint256(2)),
                sessionKey: vm.addr(counterPk),
                stake: 0.05 ether,
                tranche: mm.tranche
            }),
            legB: _legB(mm.playerAddr, mm.tranche),
            quoteTimestamp: mm.quoteTimestamp,
            quoteMaxAgeSecs: 600,
            matchDeadline: mm.matchDeadline,
            claimWindowSecs: CLAIM_WINDOW,
            // Seat invariant: contract enforces (aIsP1 == 1) != playerIsP1.
            aIsP1: mm.playerIsP1 ? 0 : 1
        });
    }

    function _sign(uint256 pk, bytes32 d) internal pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(pk, d);
        return abi.encodePacked(r, s, v);
    }

    function _checkpoint(bytes32 liveDigest, uint8 stepCount, bytes32 transcriptSalt)
        internal
        pure
        returns (CertLib.Checkpoint memory)
    {
        uint8 p1Guess = stepCount >= 3 ? 1 : 255;
        uint8 p2Guess = stepCount == 4 ? 0 : 255;
        return CertLib.Checkpoint({
            matchLiveDigest: liveDigest,
            stepCount: stepCount,
            p1Commit: keccak256("p1c"),
            p2Commit: keccak256("p2c"),
            p1Guess: p1Guess,
            p2Guess: p2Guess,
            firstCommitter: 1,
            matchupType: 1,
            transcriptHash: keccak256(abi.encode("t", stepCount, transcriptSalt)),
            rMatchup: R_MATCHUP
        });
    }

    function _createFunded(bool useHostile, bool playerIsP1) internal returns (bytes32 id) {
        id = keccak256(abi.encode("inv", createdCount));
        createdCount++;
        address playerAddr = useHostile ? address(hostilePlayer) : player;
        uint64 fundDeadline = uint64(block.timestamp + 1 days);
        uint64 matchDeadline = uint64(block.timestamp + 2 days);
        bytes32 createDigest = keccak256(
            abi.encode(
                block.chainid,
                address(game),
                id,
                playerAddr,
                vm.addr(localPk),
                vm.addr(counterPk),
                playerIsP1,
                fundDeadline,
                matchDeadline
            )
        );
        bytes memory sig = _sign(operatorPk, createDigest);
        if (useHostile) {
            hostilePlayer.createMatch{value: STAKE}(
                id, vm.addr(localPk), vm.addr(counterPk), playerIsP1, fundDeadline, matchDeadline, sig
            );
        } else {
            vm.prank(player);
            game.createMatch{value: STAKE}(
                id, vm.addr(localPk), vm.addr(counterPk), playerIsP1, fundDeadline, matchDeadline, sig
            );
        }
        meta[id] = MatchMeta({
            playerAddr: playerAddr,
            playerIsP1: playerIsP1,
            quoteTimestamp: uint64(block.timestamp),
            matchDeadline: matchDeadline,
            tranche: 0
        });
        openMatches.push(id);
    }

    function createOnly(bool useHostile, bool playerIsP1) external {
        if (game.paused()) return;
        _createFunded(useHostile, playerIsP1);
    }

    function createAndLock(uint128 trancheSeed, bool useHostile, bool playerIsP1) external {
        if (game.paused()) return;
        uint128 tranche = uint128(bound(trancheSeed, 0, MAX_TRANCHE));
        if (game.poolFree() < tranche) return;
        bool newWindow = block.timestamp >= uint256(game.trancheWindowStart()) + 1 days;
        uint256 windowLocked = newWindow ? 0 : game.trancheLockedInWindow();
        if (windowLocked + tranche > game.dailyTrancheCapWei()) return;

        bytes32 id = _createFunded(useHostile, playerIsP1);
        meta[id].tranche = tranche;
        CertLib.MatchLiveCert memory cert = _cert(id);
        game.lockTranche(cert, _sign(operatorPk, CertLib.matchLiveDigest(cert)));
    }

    function settleOne(uint256 idx, uint8 rawKind) external {
        if (openMatches.length == 0) return;
        idx = bound(idx, 0, openMatches.length - 1);
        bytes32 id = openMatches[idx];
        (
            CrossChainGame.Status status,,,,
            bool isP1,
            bool localEq,,,,,
            uint64 matchDeadline,,,,,,
        ) = game.matches(id);
        if (status != CrossChainGame.Status.Locked && status != CrossChainGame.Status.Claiming) return;

        uint8 kind = rawKind % 9;
        bool p1Wins = kind == CertLib.HETERO_P1_WINS || kind == CertLib.TIMEOUT_P1_WINS;
        bool p2Wins = kind == CertLib.HETERO_P2_WINS || kind == CertLib.TIMEOUT_P2_WINS;
        bool isWinAll = (p1Wins && isP1) || (p2Wins && !isP1);
        bool isLoseAll = (p1Wins && !isP1) || (p2Wins && isP1);
        bool anyLocalEq = localEq || game.localEquivocated(id);
        if (status == CrossChainGame.Status.Claiming && anyLocalEq && !isLoseAll) return;
        if (isWinAll && block.timestamp > uint256(matchDeadline) + 6 * uint256(CLAIM_WINDOW)) return;

        CertLib.MatchLiveCert memory cert = _cert(id);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        CertLib.OutcomeCert memory oc = CertLib.OutcomeCert({
            matchId: id,
            matchLiveDigest: liveDigest,
            outcomeKind: kind,
            stepCount: CertLib.TERMINAL_STEP_COUNT,
            p1Guess: 1,
            p2Guess: 0,
            firstCommitter: 1,
            matchupType: 1,
            transcriptHash: bytes32(0)
        });
        bytes[3] memory liveSigs =
            [_sign(counterPk, liveDigest), _sign(localPk, liveDigest), _sign(operatorPk, liveDigest)];
        bytes32 ocDigest = CertLib.outcomeDigest(oc);
        bytes[3] memory ocSigs = [_sign(counterPk, ocDigest), _sign(localPk, ocDigest), _sign(operatorPk, ocDigest)];
        game.settle(cert, oc, liveSigs, ocSigs);
    }

    function openClaimOne(uint256 idx, uint8 stepSeed) external {
        if (openMatches.length == 0) return;
        idx = bound(idx, 0, openMatches.length - 1);
        bytes32 id = openMatches[idx];
        (
            CrossChainGame.Status status,,,,
            bool isP1,
            bool localEq,,,,,
            uint64 matchDeadline,,,,,,
            uint64 timeoutOpensAt
        ) = game.matches(id);
        if (status != CrossChainGame.Status.Locked || localEq || game.localEquivocated(id)) {
            return;
        }
        if (block.timestamp > timeoutOpensAt) return;

        CertLib.MatchLiveCert memory cert = _cert(id);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        uint8 step = stepSeed % 5; // 0..=4
        uint256 stepEnd = uint256(matchDeadline) + (uint256(step) + 1) * uint256(CLAIM_WINDOW);
        CertLib.Checkpoint memory cp;
        if (block.timestamp > stepEnd) {
            // HIGH-01: late-mirror openClaim for step 1 closes strictly at D + 3*W.
            if (block.timestamp > uint256(matchDeadline) + 3 * uint256(CLAIM_WINDOW)) return;
            // Late mirror window: only local LoseAll is valid.
            uint8 loserFirstCommitter = isP1 ? 2 : 1;
            cp = CertLib.Checkpoint({
                matchLiveDigest: liveDigest,
                stepCount: 1,
                p1Commit: loserFirstCommitter == 1 ? keccak256("p1") : bytes32(0),
                p2Commit: loserFirstCommitter == 2 ? keccak256("p2") : bytes32(0),
                p1Guess: 255,
                p2Guess: 255,
                firstCommitter: loserFirstCommitter,
                matchupType: 255,
                transcriptHash: bytes32(uint256(1)),
                rMatchup: bytes32(0)
            });
        } else {
            cp = _checkpoint(liveDigest, step, bytes32(uint256(1)));
        }
        bytes32 cpDigest = CertLib.checkpointDigest(cp);
        bytes[3] memory liveSigs =
            [_sign(counterPk, liveDigest), _sign(localPk, liveDigest), _sign(operatorPk, liveDigest)];
        bytes[2] memory cpSigs = [_sign(counterPk, cpDigest), _sign(localPk, cpDigest)];
        game.openClaim(cert, cp, liveSigs, cpSigs);
    }

    function supersedeClaimOne(uint256 idx, uint8 stepSeed) external {
        if (openMatches.length == 0) return;
        idx = bound(idx, 0, openMatches.length - 1);
        bytes32 id = openMatches[idx];
        (CrossChainGame.Status status,,,, bool isP1, bool localEq,,,,, uint64 matchDeadline,,,, uint8 bestStep,,) =
            game.matches(id);
        uint256 disputeEnd = uint256(matchDeadline) + 6 * uint256(CLAIM_WINDOW);
        if (
            status != CrossChainGame.Status.Claiming || localEq || game.localEquivocated(id)
                || block.timestamp > disputeEnd || bestStep >= CertLib.TERMINAL_STEP_COUNT
        ) return;

        uint8 nextStep = uint8(bound(stepSeed, bestStep + 1, CertLib.TERMINAL_STEP_COUNT));
        CertLib.MatchLiveCert memory cert = _cert(id);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        CertLib.Checkpoint memory cp = _checkpoint(liveDigest, nextStep, bytes32(uint256(1)));
        // _checkpoint always sets P1 as winner for steps 1,3,4 (LoseAll only when !isP1) and BothForfeit for step 2.
        uint256 stepEnd = uint256(matchDeadline) + (uint256(nextStep) + 1) * uint256(CLAIM_WINDOW);
        bool isLoseAll = !isP1 && (nextStep == 1 || nextStep == 3 || nextStep == 4);
        if (!isLoseAll && block.timestamp > stepEnd) return;
        bytes32 cpDigest = CertLib.checkpointDigest(cp);
        bytes[2] memory cpSigs = [_sign(counterPk, cpDigest), _sign(localPk, cpDigest)];
        game.supersedeClaim(cert, cp, cpSigs);
    }

    /// @dev Counterparty double-signs at the same stepCount -> counter-equivocation slashing.
    function submitCounterEquivocationOne(uint256 idx, uint8 stepSeed) external {
        if (openMatches.length == 0) return;
        idx = bound(idx, 0, openMatches.length - 1);
        bytes32 id = openMatches[idx];
        (CrossChainGame.Status status,,,,,, bool counterEq,,,, uint64 matchDeadline,,,,,,) = game.matches(id);
        uint256 disputeEnd = uint256(matchDeadline) + 6 * uint256(CLAIM_WINDOW);
        if (status != CrossChainGame.Status.Locked && status != CrossChainGame.Status.Claiming) return;
        if (counterEq || block.timestamp > disputeEnd) return;

        uint8 step = stepSeed % 5;
        CertLib.MatchLiveCert memory cert = _cert(id);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        CertLib.Checkpoint memory cpA = _checkpoint(liveDigest, step, bytes32(uint256(10)));
        CertLib.Checkpoint memory cpB = _checkpoint(liveDigest, step, bytes32(uint256(20)));
        game.submitEquivocationProof(
            cert,
            cpA,
            cpB,
            _sign(counterPk, CertLib.checkpointDigest(cpA)),
            _sign(counterPk, CertLib.checkpointDigest(cpB))
        );
    }

    /// @dev Local player double-signs at the same stepCount -> immediate local forfeiture path.
    function proveLocalEquivocationOne(uint256 idx, uint8 stepSeed) external {
        if (openMatches.length == 0) return;
        idx = bound(idx, 0, openMatches.length - 1);
        bytes32 id = openMatches[idx];
        (CrossChainGame.Status status,,,,, bool localEq,,,,,,,, bytes32 liveDigest,,,) = game.matches(id);
        if (status != CrossChainGame.Status.Locked && status != CrossChainGame.Status.Claiming) return;
        if (localEq || game.localEquivocated(id) || liveDigest == bytes32(0)) return;

        uint8 step = stepSeed % 5;
        CertLib.Checkpoint memory cpA = _checkpoint(liveDigest, step, bytes32(uint256(30)));
        CertLib.Checkpoint memory cpB = _checkpoint(liveDigest, step, bytes32(uint256(40)));
        game.proveLocalEquivocation(
            id, cpA, cpB, _sign(localPk, CertLib.checkpointDigest(cpA)), _sign(localPk, CertLib.checkpointDigest(cpB))
        );
    }

    function settleClaimOne(uint256 idx) external {
        if (openMatches.length == 0) return;
        idx = bound(idx, 0, openMatches.length - 1);
        bytes32 id = openMatches[idx];
        (CrossChainGame.Status status,,,,, bool localEq, bool counterEq,,,,,, uint64 windowEnd,,,,) = game.matches(id);
        if (status != CrossChainGame.Status.Claiming) return;
        bool immediateLocalForfeit = (localEq || game.localEquivocated(id)) && !counterEq;
        if (!immediateLocalForfeit && block.timestamp <= windowEnd) return;
        game.settleClaim(id);
    }

    function refundNoCertOne(uint256 idx) external {
        if (openMatches.length == 0) return;
        idx = bound(idx, 0, openMatches.length - 1);
        bytes32 id = openMatches[idx];
        (CrossChainGame.Status status,,,,,,,,, uint64 fundDeadline,,,,,,,) = game.matches(id);
        if (status != CrossChainGame.Status.Funded) return;
        if (block.timestamp <= uint256(fundDeadline) + 2 * uint256(game.skewMarginSecs())) return;
        game.refundNoCert(id);
    }

    function refundTimeoutOne(uint256 idx) external {
        if (openMatches.length == 0) return;
        idx = bound(idx, 0, openMatches.length - 1);
        bytes32 id = openMatches[idx];
        (CrossChainGame.Status status,,,,, bool localEq,,,,,,,,,,, uint64 timeoutOpensAt) = game.matches(id);
        if (status != CrossChainGame.Status.Locked && status != CrossChainGame.Status.Claiming) return;
        if (localEq || game.localEquivocated(id) || block.timestamp <= timeoutOpensAt) return;
        game.refundTimeout(id);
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

    function poolWithdrawOne(uint96 amtSeed) external {
        uint256 free = game.poolFree();
        if (free == 0) return;
        uint256 amt = bound(amtSeed, 1, free);
        vm.prank(owner);
        game.poolWithdraw(amt);
    }

    function withdrawPrizePoolOne(uint96 amtSeed) external {
        uint256 prize = game.prizePoolWei();
        if (prize == 0) return;
        uint256 amt = bound(amtSeed, 1, prize);
        vm.prank(owner);
        game.withdrawPrizePool(treasury, amt);
    }

    function withdrawOne(uint256 targetSeed) external {
        uint256 choice = bound(targetSeed, 0, 2);
        if (choice == 2) {
            if (game.withdrawable(address(hostilePlayer)) == 0) return;
            bool ok = hostilePlayer.tryWithdraw();
            assertFalse(ok, "hostile receiver withdraw must revert in isolation");
            return;
        }
        address target = choice == 1 ? treasury : player;
        if (game.withdrawable(target) == 0) return;
        vm.prank(target);
        game.withdraw();
    }

    function warp(uint256 deltaSeed) external {
        uint256 delta = bound(deltaSeed, 1 minutes, 3 days);
        vm.warp(block.timestamp + delta);
    }

    function fundPool(uint96 amount) external {
        uint256 amt = bound(amount, 0, 5 ether);
        vm.prank(player);
        game.poolDeposit{value: amt}();
    }
}

/// @notice Invariant: the contract's ETH balance always equals the sum of
///         its tracked buckets (poolFree + poolLocked + prizePool + live
///         stake escrows + withdrawable credits including reverting receivers),
///         and `poolLocked` always equals the exact sum of live locked tranches.
contract CrossChainGameInvariantTest is Test {
    CrossChainGame internal game;
    Handler internal handler;

    address internal owner = makeAddr("invOwner");
    address internal treasury = makeAddr("invTreasury");

    function setUp() public {
        vm.warp(1_765_000_000);
        CrossChainGame impl = new CrossChainGame();
        bytes memory init = abi.encodeCall(
            CrossChainGame.initialize,
            (
                keccak256("eip155:84532"),
                owner,
                vm.addr(0xA11CE),
                treasury,
                5000,
                0.0025 ether,
                0.005 ether,
                100 ether,
                3600,
                900
            )
        );
        game = CrossChainGame(payable(address(new ERC1967Proxy(address(impl), init))));
        vm.deal(owner, 100 ether);
        vm.prank(owner);
        game.poolDeposit{value: 50 ether}();

        handler = new Handler(game, owner, treasury);
        targetContract(address(handler));
    }

    /// poolFree + poolLocked + prizePool + (stake per live match) + credits must
    /// equal the contract's actual ETH balance, always.
    function invariant_trackedBalancesReconcile() public view {
        uint256 liveStakes;
        uint256 n = handler.createdCount();
        for (uint256 i = 0; i < n; i++) {
            bytes32 id = keccak256(abi.encode("inv", i));
            (CrossChainGame.Status status,,,,,,, uint128 stakeWei,,,,,,,,,) = game.matches(id);
            if (
                status == CrossChainGame.Status.Funded || status == CrossChainGame.Status.Locked
                    || status == CrossChainGame.Status.Claiming
            ) {
                liveStakes += stakeWei;
            }
        }
        uint256 credited = game.withdrawable(handler.player()) + game.withdrawable(address(handler.hostilePlayer()))
            + game.withdrawable(treasury);
        uint256 tracked = game.poolFree() + game.poolLocked() + game.prizePoolWei() + liveStakes + credited;
        assertEq(address(game).balance, tracked, "contract balance must reconcile with accounting");
    }

    /// poolLocked must equal the exact sum of trancheWei across all Locked/Claiming matches.
    function invariant_poolLockedMatchesLiveTranches() public view {
        uint256 liveTranches;
        uint256 n = handler.createdCount();
        for (uint256 i = 0; i < n; i++) {
            bytes32 id = keccak256(abi.encode("inv", i));
            (CrossChainGame.Status status,,,,,,,, uint128 trancheWei,,,,,,,,) = game.matches(id);
            if (status == CrossChainGame.Status.Locked || status == CrossChainGame.Status.Claiming) {
                liveTranches += trancheWei;
            }
        }
        assertEq(game.poolLocked(), liveTranches, "poolLocked must match sum of live tranches");
    }

    /// Any match that entered Claiming via the late cross-leg mirror window can
    /// NEVER hold a WinAll `bestOutcomeKind` (zero operator float draw possible).
    function invariant_lateMirrorNeverHoldsWinAll() public view {
        uint256 n = handler.createdCount();
        for (uint256 i = 0; i < n; i++) {
            bytes32 id = keccak256(abi.encode("inv", i));
            if (!game.lateMirrorClaim(id)) continue;
            (,,,, bool isP1,,,,,,,,,,, uint8 outcomeKind,) = game.matches(id);
            bool p1Wins = outcomeKind == CertLib.HETERO_P1_WINS || outcomeKind == CertLib.TIMEOUT_P1_WINS;
            bool p2Wins = outcomeKind == CertLib.HETERO_P2_WINS || outcomeKind == CertLib.TIMEOUT_P2_WINS;
            bool localWins = (p1Wins && isP1) || (p2Wins && !isP1);
            assertFalse(localWins, "lateMirrorClaim must never hold a WinAll outcome");
        }
    }
}
