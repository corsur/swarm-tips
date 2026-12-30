// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {CrossChainGame} from "../src/CrossChainGame.sol";
import {CertLib} from "../src/CertLib.sol";
import {ERC1967Proxy} from "../lib/openzeppelin-contracts/contracts/proxy/ERC1967/ERC1967Proxy.sol";

/// @dev Hostile player contract that reverts on ETH receive to prove
///      CrossChainGame's push-preferred `_settle` fallback to `withdrawable`
///      never blocks settlement, refunds, shortfall claims, or tranche release.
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

/// @dev Stateful handler driving randomized lifecycles including:
///      - `poolDeposit`, `poolWithdraw` (including active revert assertions while
///        `totalShortfallWei > 0 || totalPendingShortfallWei > 0`),
///      - `createMatch`, permissionless `lockTranche` (including shortfall-seniority
///        revert checks), and operator exclusive mirror-lock clamping,
///      - `openClaim`, `supersedeClaim`, counter-equivocation & local-equivocation,
///      - `settle` across all 9 outcome kinds before and after `D + 7*W` and `D + 8*W`
///        (actively asserting non-`LoseAll` reverts `DeadlinePassed` past `D + 7*W`),
///      - `settleClaim`, `refundNoCert`, `refundTimeout`,
///      - `claimShortfall`, `setConfig` (including live `operatorSigner` rotation
///        and `maxTrancheWei` reduction while matches are `Funded`/`Locked`),
///        `pause`/`unpause`, `withdraw`, `withdrawPrizePool`,
///      - both player seats (`playerIsP1` true/false) and a reverting ETH receiver.
contract Handler is Test {
    CrossChainGame public game;

    uint256 public operatorPk = 0xA11CE;
    uint256 public localPk = 0xB0B;
    uint256 public counterPk = 0xCA7;
    address public player = makeAddr("invPlayer");
    address public treasury;
    address public owner;
    address public ownerA;
    address public ownerB = makeAddr("invOwnerB");
    address public lockOperator;
    address public lockOperatorA;
    address public lockOperatorB = makeAddr("invLockOperatorB");
    RevertingCrossChainPlayer public hostilePlayer;

    uint128 public constant STAKE = 0.0025 ether;
    uint128 public constant MAX_TRANCHE = 0.005 ether;
    bytes32 public constant R_MATCHUP = bytes32(uint256(0xE1));

    struct MatchMeta {
        address playerAddr;
        bool playerIsP1;
        uint8 firstCommitter;
        uint64 quoteTimestamp;
        uint64 fundDeadline;
        uint64 matchDeadline;
        uint32 claimWindowSecs;
        uint32 skewAtCreate;
        uint128 tranche;
        uint256 operatorPkAtCreate;
        uint128 maxTrancheAtCreate;
    }

    bytes32[] public openMatches;
    mapping(bytes32 => MatchMeta) public meta;
    uint256 public createdCount;

    // Ghost violation counters asserted == 0 by invariants.
    uint256 public ghost_lateNonLoseAllSettleSucceeded;
    uint256 public ghost_poolWithdrawBypassedShortfall;
    uint256 public ghost_nonOpLockStarvedShortfall;
    uint256 public ghost_operatorSignerBypassedLockGuard;
    uint256 public ghost_inWindowWinAllStrippedByLateMirror;

    constructor(CrossChainGame game_, address owner_, address treasury_, address lockOperator_) {
        game = game_;
        owner = owner_;
        ownerA = owner_;
        treasury = treasury_;
        lockOperator = lockOperator_;
        lockOperatorA = lockOperator_;
        hostilePlayer = new RevertingCrossChainPlayer(game_);
        vm.deal(player, 1000 ether);
        vm.deal(ownerA, 100 ether);
        vm.deal(ownerB, 100 ether);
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
            claimWindowSecs: mm.claimWindowSecs,
            // Seat invariant: contract enforces (aIsP1 == 1) != playerIsP1.
            aIsP1: mm.playerIsP1 ? 0 : 1
        });
    }

    function _sign(uint256 pk, bytes32 d) internal pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(pk, d);
        return abi.encodePacked(r, s, v);
    }

    function _checkpoint(bytes32 liveDigest, uint8 stepCount, uint8 firstCommitter, bytes32 transcriptSalt)
        internal
        pure
        returns (CertLib.Checkpoint memory)
    {
        uint8 p1Guess = stepCount >= 3 ? (firstCommitter == 1 ? 1 : 0) : 255;
        uint8 p2Guess = stepCount == 4 ? (firstCommitter == 1 ? 0 : 1) : 255;
        return CertLib.Checkpoint({
            matchLiveDigest: liveDigest,
            stepCount: stepCount,
            p1Commit: keccak256("p1c"),
            p2Commit: keccak256("p2c"),
            p1Guess: p1Guess,
            p2Guess: p2Guess,
            firstCommitter: firstCommitter,
            matchupType: 1,
            transcriptHash: keccak256(abi.encode("t", stepCount, transcriptSalt)),
            rMatchup: R_MATCHUP
        });
    }

    function _createFunded(bool useHostile, bool playerIsP1, bool p1First) internal returns (bytes32 id) {
        id = keccak256(abi.encode("inv", createdCount));
        createdCount++;
        MatchMeta storage m = meta[id];
        address playerAddr = useHostile ? address(hostilePlayer) : player;
        uint64 nowTs = uint64(vm.getBlockTimestamp());
        uint64 fundDeadline = nowTs + 1 days;
        uint64 matchDeadline = nowTs + 2 days;
        m.playerAddr = playerAddr;
        m.playerIsP1 = playerIsP1;
        m.firstCommitter = p1First ? 1 : 2;
        m.quoteTimestamp = nowTs;
        m.fundDeadline = fundDeadline;
        m.matchDeadline = matchDeadline;
        m.claimWindowSecs = game.maxClaimWindowSecs();
        m.skewAtCreate = game.skewMarginSecs();
        m.tranche = 0;
        m.operatorPkAtCreate = operatorPk;
        m.maxTrancheAtCreate = game.maxTrancheWei();

        bytes32 createDigest = keccak256(
            abi.encode(
                vm.getChainId(),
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
        openMatches.push(id);
    }

    function createOnly(bool useHostile, bool playerIsP1, bool p1First) external {
        if (game.paused()) return;
        _createFunded(useHostile, playerIsP1, p1First);
    }

    function createAndLock(uint128 trancheSeed, bool useHostile, bool playerIsP1, bool p1First) external {
        if (game.paused()) return;
        uint128 tranche = uint128(bound(trancheSeed, 1, game.maxTrancheWei()));
        bool newWindow = vm.getBlockTimestamp() >= uint256(game.trancheWindowStart()) + 1 days;
        uint256 windowLocked = newWindow ? 0 : game.trancheLockedInWindow();
        if (windowLocked + tranche > game.dailyTrancheCapWei()) return;

        bytes32 id = _createFunded(useHostile, playerIsP1, p1First);
        meta[id].tranche = tranche;
        CertLib.MatchLiveCert memory cert = _cert(id);
        bytes memory opSig = _sign(meta[id].operatorPkAtCreate, CertLib.matchLiveDigest(cert));

        uint256 poolFreeBefore = game.poolFree();
        uint256 owedBefore = game.totalShortfallWei();
        if (poolFreeBefore < uint256(tranche) + owedBefore) {
            // CHAIN-3: non-operator lock MUST revert PoolInsufficient when
            // poolFree < tranche + totalShortfallWei (cannot starve claimShortfall).
            try game.lockTranche(cert, opSig) {
                ghost_nonOpLockStarvedShortfall++;
            } catch (bytes memory err) {
                assertEq(bytes4(err), CrossChainGame.PoolInsufficient.selector, "expected PoolInsufficient");
            }
            return;
        }
        game.lockTranche(cert, opSig);
    }

    /// @dev Non-operator permissionless lock on an existing Funded match (including
    ///      after live `setConfig` changes to exercise CHAIN-4 snapshot isolation
    ///      and CHAIN-3 shortfall seniority).
    function lockExistingNormal(uint256 idx, uint128 trancheSeed) external {
        if (openMatches.length == 0 || game.paused()) return;
        idx = bound(idx, 0, openMatches.length - 1);
        bytes32 id = openMatches[idx];
        (CrossChainGame.Status status,,,,,,,,, uint64 fundDeadline, uint64 matchDeadline,,,,,,) = game.matches(id);
        if (status != CrossChainGame.Status.Funded) return;

        MatchMeta storage mm = meta[id];
        uint32 matchSkew = game.matchSkewMarginSecs(id);
        if (matchSkew == 0) matchSkew = game.skewMarginSecs();
        uint256 nowTs = vm.getBlockTimestamp();
        uint256 quoteValidUntil = uint256(mm.quoteTimestamp) + 600;
        if (
            quoteValidUntil < nowTs || quoteValidUntil > fundDeadline || nowTs > fundDeadline
                || nowTs + uint256(mm.claimWindowSecs) > fundDeadline || nowTs >= matchDeadline
        ) return;

        uint128 tranche = uint128(bound(trancheSeed, 1, mm.maxTrancheAtCreate));
        bool newWindow = nowTs >= uint256(game.trancheWindowStart()) + 1 days;
        uint256 windowLocked = newWindow ? 0 : game.trancheLockedInWindow();
        if (windowLocked + tranche > game.dailyTrancheCapWei()) return;

        mm.tranche = tranche;
        CertLib.MatchLiveCert memory cert = _cert(id);
        bytes memory opSig = _sign(mm.operatorPkAtCreate, CertLib.matchLiveDigest(cert));
        if (game.poolFree() < uint256(tranche) + game.totalShortfallWei()) {
            try game.lockTranche(cert, opSig) {
                ghost_nonOpLockStarvedShortfall++;
            } catch (bytes memory err) {
                assertEq(bytes4(err), CrossChainGame.PoolInsufficient.selector, "expected PoolInsufficient");
            }
            return;
        }
        game.lockTranche(cert, opSig);
    }

    /// @dev Dedicated `lockOperator` exclusive mirror-lock on an existing Funded match,
    ///      directly exercising F-02 separation, clamping against
    ///      `availForLock = max(poolFree - totalShortfallWei, 0)`, `totalPendingShortfallWei`
    ///      accrual, and snapshotted `matchMaxClaimWindowSecs` across `setConfig` changes.
    function operatorMirrorLockOne(uint256 idx, uint128 trancheSeed) external {
        if (openMatches.length == 0) return;
        idx = bound(idx, 0, openMatches.length - 1);
        bytes32 id = openMatches[idx];
        (CrossChainGame.Status status,,,,,,,,, uint64 fundDeadline, uint64 matchDeadline,,,,,,) = game.matches(id);
        if (status != CrossChainGame.Status.Funded) return;

        MatchMeta storage mm = meta[id];
        uint32 matchSkew = game.matchSkewMarginSecs(id);
        if (matchSkew == 0) matchSkew = game.skewMarginSecs();
        uint256 nowTs = vm.getBlockTimestamp();
        if (nowTs > fundDeadline || nowTs >= matchDeadline) return;

        // If we are still before the exclusive mirror window and pause, daily cap,
        // or pool availability requires exclusive mirror-lock exemptions, advance
        // into `(fundDeadline - mm.claimWindowSecs, fundDeadline]`!
        uint128 tranche = uint128(bound(trancheSeed, 1, mm.maxTrancheAtCreate));
        uint256 exclusiveStart = uint256(fundDeadline) - uint256(mm.claimWindowSecs) + 1;
        if (nowTs < exclusiveStart) {
            uint256 avail = game.poolFree() > game.totalShortfallWei() ? game.poolFree() - game.totalShortfallWei() : 0;
            bool newWindow = nowTs >= uint256(game.trancheWindowStart()) + 1 days;
            uint256 windowLocked = newWindow ? 0 : game.trancheLockedInWindow();
            bool needsExclusive = game.paused() || avail < tranche || game.poolFree() < game.totalShortfallWei()
                || windowLocked + tranche > game.dailyTrancheCapWei();
            if (needsExclusive) {
                if (exclusiveStart > fundDeadline || exclusiveStart >= matchDeadline) return;
                vm.warp(exclusiveStart);
            }
        }

        mm.tranche = tranche;
        CertLib.MatchLiveCert memory cert = _cert(id);
        bytes memory opSig = _sign(mm.operatorPkAtCreate, CertLib.matchLiveDigest(cert));

        // F-02: inside exclusive mirror window, compromised `operatorSigner()` MUST
        // NEVER succeed (must revert EnforcedPause, StaleQuote, or DeadlinePassed).
        if (vm.getBlockTimestamp() + uint256(mm.claimWindowSecs) > uint256(fundDeadline)) {
            vm.prank(game.operatorSigner());
            try game.lockTranche(cert, opSig) {
                ghost_operatorSignerBypassedLockGuard++;
                return;
            } catch {}
        }

        address mirrorCaller = lockOperator != address(0) ? lockOperator : owner;
        vm.prank(mirrorCaller);
        game.lockTranche(cert, opSig);
    }

    function settleOne(uint256 idx, uint8 rawKind) external {
        if (openMatches.length == 0) return;
        idx = bound(idx, 0, openMatches.length - 1);
        bytes32 id = openMatches[idx];
        (CrossChainGame.Status status,,,, bool isP1, bool localEq,,,,, uint64 matchDeadline,,,,, uint8 bestOut,) =
            game.matches(id);
        if (status != CrossChainGame.Status.Locked && status != CrossChainGame.Status.Claiming) return;

        uint8 kind = rawKind % 9;
        bool p1Wins = kind == CertLib.HETERO_P1_WINS || kind == CertLib.TIMEOUT_P1_WINS;
        bool p2Wins = kind == CertLib.HETERO_P2_WINS || kind == CertLib.TIMEOUT_P2_WINS;
        bool isLoseAll = (p1Wins && !isP1) || (p2Wins && isP1);
        bool isWinAll = (p1Wins && isP1) || (p2Wins && !isP1);
        bool bestP1Wins = bestOut == CertLib.HETERO_P1_WINS || bestOut == CertLib.TIMEOUT_P1_WINS;
        bool bestP2Wins = bestOut == CertLib.HETERO_P2_WINS || bestOut == CertLib.TIMEOUT_P2_WINS;
        bool bestIsWinAll = (bestP1Wins && isP1) || (bestP2Wins && !isP1);
        bool anyLocalEq = localEq || game.localEquivocated(id);
        if (status == CrossChainGame.Status.Claiming && anyLocalEq && !isLoseAll) return;

        MatchMeta memory mm = meta[id];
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
            [_sign(counterPk, liveDigest), _sign(localPk, liveDigest), _sign(mm.operatorPkAtCreate, liveDigest)];
        bytes32 ocDigest = CertLib.outcomeDigest(oc);
        bytes[3] memory ocSigs =
            [_sign(counterPk, ocDigest), _sign(localPk, ocDigest), _sign(mm.operatorPkAtCreate, ocDigest)];

        uint256 rebuttalClose = uint256(matchDeadline) + 6 * uint256(mm.claimWindowSecs);
        bool isPostRebuttalDowngrade =
            status == CrossChainGame.Status.Claiming && !anyLocalEq && bestIsWinAll && !isWinAll && !isLoseAll;
        if (!isLoseAll && !isPostRebuttalDowngrade && vm.getBlockTimestamp() > rebuttalClose) {
            // CHAIN-1 / F-01 / Conjecture-1 Bug #1 + Attack 1C': ANY non-LoseAll,
            // non-downgrade settle() MUST revert DeadlinePassed past D + 6*W.
            try game.settle(cert, oc, liveSigs, ocSigs) {
                ghost_lateNonLoseAllSettleSucceeded++;
            } catch (bytes memory err) {
                assertEq(
                    bytes4(err), CrossChainGame.DeadlinePassed.selector, "late non-LoseAll must revert DeadlinePassed"
                );
            }
            return;
        }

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
        uint256 nowTs = vm.getBlockTimestamp();
        if (nowTs > timeoutOpensAt) return;

        MatchMeta memory mm = meta[id];
        CertLib.MatchLiveCert memory cert = _cert(id);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        uint8 step = stepSeed % 5; // 0..=4
        uint256 stepEnd = uint256(matchDeadline) + (uint256(step) + 1) * uint256(mm.claimWindowSecs);
        CertLib.Checkpoint memory cp;
        if (nowTs > stepEnd) {
            // HIGH-01: late-mirror openClaim for step 1 closes strictly at D + 3*W.
            if (nowTs > uint256(matchDeadline) + 3 * uint256(mm.claimWindowSecs)) return;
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
            cp = _checkpoint(liveDigest, step, mm.firstCommitter, bytes32(uint256(1)));
        }
        bytes32 cpDigest = CertLib.checkpointDigest(cp);
        bytes[3] memory liveSigs =
            [_sign(counterPk, liveDigest), _sign(localPk, liveDigest), _sign(mm.operatorPkAtCreate, liveDigest)];
        bytes[2] memory cpSigs = [_sign(counterPk, cpDigest), _sign(localPk, cpDigest)];
        game.openClaim(cert, cp, liveSigs, cpSigs);
    }

    function _isWinAll(uint8 kind, bool isP1) internal pure returns (bool) {
        bool p1Wins = kind == CertLib.HETERO_P1_WINS || kind == CertLib.TIMEOUT_P1_WINS;
        bool p2Wins = kind == CertLib.HETERO_P2_WINS || kind == CertLib.TIMEOUT_P2_WINS;
        return (p1Wins && isP1) || (p2Wins && !isP1);
    }

    function _isLoseAll(uint8 kind, bool isP1) internal pure returns (bool) {
        bool p1Wins = kind == CertLib.HETERO_P1_WINS || kind == CertLib.TIMEOUT_P1_WINS;
        bool p2Wins = kind == CertLib.HETERO_P2_WINS || kind == CertLib.TIMEOUT_P2_WINS;
        return (p1Wins && !isP1) || (p2Wins && isP1);
    }

    function supersedeClaimOne(uint256 idx, uint8 stepSeed) external {
        if (openMatches.length == 0) return;
        idx = bound(idx, 0, openMatches.length - 1);
        bytes32 id = openMatches[idx];
        (
            CrossChainGame.Status status,,,,
            bool isP1,
            bool localEq,,,,,
            uint64 matchDeadline,,,,
            uint8 bestStep,
            uint8 bestOutcome,
        ) = game.matches(id);
        MatchMeta memory mm = meta[id];
        uint256 disputeEnd = uint256(matchDeadline) + 7 * uint256(mm.claimWindowSecs);
        uint256 nowTs = vm.getBlockTimestamp();
        if (
            status != CrossChainGame.Status.Claiming || localEq || game.localEquivocated(id) || nowTs > disputeEnd
                || bestStep >= CertLib.TERMINAL_STEP_COUNT
        ) return;

        uint8 nextStep = uint8(bound(stepSeed, bestStep + 1, CertLib.TERMINAL_STEP_COUNT));
        CertLib.MatchLiveCert memory cert = _cert(id);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        CertLib.Checkpoint memory cp = _checkpoint(liveDigest, nextStep, mm.firstCommitter, bytes32(uint256(1)));
        uint8 rawOutcome = CertLib.deriveClaimOutcome(cp);
        bool isLateMirror = game.lateMirrorClaim(id);
        uint256 stepEnd = uint256(matchDeadline) + (uint256(nextStep) + 1) * uint256(mm.claimWindowSecs);
        if (nowTs > stepEnd) {
            bool prevWinAll = _isWinAll(bestOutcome, isP1);
            bool rawWinAll = _isWinAll(rawOutcome, isP1);
            bool rawLoseAll = _isLoseAll(rawOutcome, isP1);
            if (prevWinAll && !rawWinAll) {
                // Branch A (F-01): WinAll -> non-WinAll downgrade allowed up to D + 7*W.
            } else if (rawLoseAll) {
                uint256 stepPlusTwo = uint256(matchDeadline) + (uint256(nextStep) + 2) * uint256(mm.claimWindowSecs);
                uint256 lateRebuttalEnd = uint256(matchDeadline) + 6 * uint256(mm.claimWindowSecs);
                uint256 lateCap = stepPlusTwo < lateRebuttalEnd ? stepPlusTwo : lateRebuttalEnd;
                if (nowTs > lateCap) return;
            } else if (isLateMirror) {
                if (nowTs > uint256(matchDeadline) + 6 * uint256(mm.claimWindowSecs)) return;
            } else {
                return;
            }
        }
        bytes32 cpDigest = CertLib.checkpointDigest(cp);
        bytes[2] memory cpSigs = [_sign(counterPk, cpDigest), _sign(localPk, cpDigest)];
        game.supersedeClaim(cert, cp, cpSigs);

        // ISA-CHAIN-1: An in-window WinAll supersede MUST clear lateMirrorClaim and stay uncapped.
        if (nowTs <= stepEnd && _isWinAll(rawOutcome, isP1)) {
            (,,,,,,,,,,,,,,, uint8 actualOut,) = game.matches(id);
            if (game.lateMirrorClaim(id) || actualOut != rawOutcome) {
                ghost_inWindowWinAllStrippedByLateMirror++;
            }
        }
    }

    /// @dev Counterparty double-signs at the same stepCount -> counter-equivocation slashing.
    function submitCounterEquivocationOne(uint256 idx, uint8 stepSeed) external {
        if (openMatches.length == 0) return;
        idx = bound(idx, 0, openMatches.length - 1);
        bytes32 id = openMatches[idx];
        (CrossChainGame.Status status,,,,, bool localEq, bool counterEq,,,, uint64 matchDeadline,,,,,,) =
            game.matches(id);
        MatchMeta memory mm = meta[id];
        uint256 disputeEnd = uint256(matchDeadline) + 7 * uint256(mm.claimWindowSecs);
        if (status != CrossChainGame.Status.Locked && status != CrossChainGame.Status.Claiming) return;
        if (counterEq || vm.getBlockTimestamp() > disputeEnd) return;

        uint8 step = stepSeed % 5;
        CertLib.MatchLiveCert memory cert = _cert(id);
        bytes32 liveDigest = CertLib.matchLiveDigest(cert);
        CertLib.Checkpoint memory cpA = _checkpoint(liveDigest, step, mm.firstCommitter, bytes32(uint256(10)));
        CertLib.Checkpoint memory cpB = _checkpoint(liveDigest, step, mm.firstCommitter, bytes32(uint256(20)));
        game.submitEquivocationProof(
            cert,
            cpA,
            cpB,
            _sign(counterPk, CertLib.checkpointDigest(cpA)),
            _sign(counterPk, CertLib.checkpointDigest(cpB))
        );
        // ISA-CHAIN-1: Counter-only equivocation must clear lateMirrorClaim and yield uncapped WinAll.
        if (!localEq && !game.localEquivocated(id)) {
            (,,,, bool isP1,,,,,,,,,,, uint8 actualOut,) = game.matches(id);
            if (game.lateMirrorClaim(id) || !_isWinAll(actualOut, isP1)) {
                ghost_inWindowWinAllStrippedByLateMirror++;
            }
        }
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
        CertLib.Checkpoint memory cpA = _checkpoint(liveDigest, step, meta[id].firstCommitter, bytes32(uint256(30)));
        CertLib.Checkpoint memory cpB = _checkpoint(liveDigest, step, meta[id].firstCommitter, bytes32(uint256(40)));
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
        if (!immediateLocalForfeit && vm.getBlockTimestamp() <= windowEnd) return;
        game.settleClaim(id);
    }

    function refundNoCertOne(uint256 idx) external {
        if (openMatches.length == 0) return;
        idx = bound(idx, 0, openMatches.length - 1);
        bytes32 id = openMatches[idx];
        (CrossChainGame.Status status,,,,,,,,, uint64 fundDeadline,,,,,,,) = game.matches(id);
        if (status != CrossChainGame.Status.Funded) return;
        uint32 matchSkew = game.matchSkewMarginSecs(id);
        if (matchSkew == 0) matchSkew = game.skewMarginSecs();
        if (vm.getBlockTimestamp() <= uint256(fundDeadline) + 2 * uint256(matchSkew)) return;
        game.refundNoCert(id);
    }

    function refundTimeoutOne(uint256 idx) external {
        if (openMatches.length == 0) return;
        idx = bound(idx, 0, openMatches.length - 1);
        bytes32 id = openMatches[idx];
        (CrossChainGame.Status status,,,,, bool localEq,,,,,,,,,,, uint64 timeoutOpensAt) = game.matches(id);
        if (status != CrossChainGame.Status.Locked && status != CrossChainGame.Status.Claiming) return;
        if (localEq || game.localEquivocated(id) || vm.getBlockTimestamp() <= timeoutOpensAt) return;
        game.refundTimeout(id);
    }

    function claimShortfallOne(bool useHostile) external {
        address target = useHostile ? address(hostilePlayer) : player;
        if (game.shortfallOwed(target) == 0 || game.poolFree() == 0) return;
        game.claimShortfall(target);
    }

    /// @dev Mutate live `operatorSigner`, `maxTrancheWei`, `treasurySplitBps`,
    ///      `maxClaimWindowSecs`, `skewMarginSecs`, and `dailyTrancheCapWei`
    ///      within valid bounds — INCLUDING while `Funded`/`Locked` matches are
    ///      live — to prove CHAIN-4 + A1/A2/N1 per-match snapshotting isolates
    ///      every in-flight match from live config updates and signer rotations.
    function setConfigOne(
        uint16 splitSeed,
        uint32 skewSeed,
        uint32 windowExtraSeed,
        uint128 maxTrancheSeed,
        uint8 signerSlot
    ) external {
        uint16 splitBps = uint16(bound(splitSeed, 2000, 8000));
        uint32 newSkew = uint32(bound(skewSeed, 60, 1800));
        uint32 newMaxWindow = uint32(bound(windowExtraSeed, 2 * newSkew + 60, 7200));
        uint128 newMaxTranche = uint128(bound(maxTrancheSeed, STAKE, MAX_TRANCHE));
        uint256 nextOpPk = 0xA11CE + uint256(signerSlot % 4);
        vm.prank(owner);
        game.setConfig(vm.addr(nextOpPk), treasury, splitBps, STAKE, newMaxTranche, 100 ether, newMaxWindow, newSkew);
        operatorPk = nextOpPk;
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

    function poolWithdrawOne(uint96 amtSeed, bool withdrawAll) external {
        uint256 free = game.poolFree();
        if (free == 0) return;
        uint256 amt = withdrawAll ? free : bound(amtSeed, 1, free);
        bool hasShortfall = game.totalShortfallWei() > 0 || game.totalPendingShortfallWei() > 0;
        vm.prank(owner);
        if (hasShortfall) {
            // CHAIN-3: poolWithdraw MUST always revert ShortfallOutstanding
            // while either realized or pending shortfall is > 0.
            try game.poolWithdraw(amt) {
                ghost_poolWithdrawBypassedShortfall++;
            } catch (bytes memory err) {
                assertEq(bytes4(err), CrossChainGame.ShortfallOutstanding.selector, "expected ShortfallOutstanding");
            }
            return;
        }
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

    function setLockOperatorOne(uint8 choiceSeed) external {
        uint8 choice = choiceSeed % 3;
        address nextOp = choice == 0 ? lockOperatorA : (choice == 1 ? lockOperatorB : address(0));
        vm.prank(owner);
        game.setLockOperator(nextOp);
        lockOperator = nextOp;
    }

    function rotateOwnershipOne(bool toB) external {
        address nextOwner = toB ? ownerB : ownerA;
        if (nextOwner == owner) return;
        vm.prank(owner);
        game.transferOwnership(nextOwner);
        vm.prank(nextOwner);
        game.acceptOwnership();
        owner = nextOwner;
    }

    function withdrawForOne(uint256 targetSeed) external {
        uint256 choice = bound(targetSeed, 0, 1);
        address target = choice == 1 ? treasury : player;
        if (game.withdrawable(target) == 0) return;
        game.withdrawFor(target);
    }

    function warp(uint256 deltaSeed) external {
        uint256 delta = bound(deltaSeed, 1 minutes, 3 days);
        vm.warp(vm.getBlockTimestamp() + delta);
    }

    function fundPool(uint96 amount) external {
        uint256 amt = bound(amount, 0, 0.015 ether);
        vm.deal(owner, owner.balance + amt);
        vm.prank(owner);
        game.poolDeposit{value: amt}();
    }
}

/// @notice Stateful solvency, shortfall-seniority, and timing invariant suite:
///         1) Contract ETH balance ALWAYS equals exact tracked buckets
///            (`poolFree + poolLocked + prizePoolWei + liveStakes + withdrawable`).
///         2) `poolLocked` ALWAYS equals the exact sum of live locked tranches.
///         3) `totalPendingShortfallWei` ALWAYS equals the exact sum of live
///            `matchShortfallWei[id]`, and terminal matches have `matchShortfallWei == 0`.
///         4) `totalShortfallWei` ALWAYS equals the exact sum of `shortfallOwed`.
///         5) `lateMirrorClaim` matches NEVER hold a `WinAll` outcome.
///         6) Every `Locked`/`Claiming` match preserves `timeoutOpensAt >= claimWindowEnd + 2*matchSkew`.
///         7) Zero late non-`LoseAll` `settle()` past `D + 7*W`, zero `poolWithdraw`
///            bypass while shortfalls exist, zero non-operator shortfall starvation,
///            and zero `operatorSigner()` exclusive mirror-lock bypass.
///         8) Per-match `matchOperatorSigner` and `matchMaxTrancheWei` snapshots
///            remain immutable across live `setConfig` rotations/cuts (A1/A2/N1).
contract CrossChainGameInvariantTest is Test {
    CrossChainGame internal game;
    Handler internal handler;

    address internal owner = makeAddr("invOwner");
    address internal treasury = makeAddr("invTreasury");
    address internal lockOperator = makeAddr("invLockOperator");

    function setUp() public {
        vm.chainId(84532);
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
        // Modest initial float (0.01 ether = 2..4 tranches) so mirror-lock
        // clamping, pending shortfalls, and claimShortfall are exercised heavily.
        vm.deal(owner, 100 ether);
        vm.startPrank(owner);
        game.poolDeposit{value: 0.01 ether}();
        game.setLockOperator(lockOperator);
        vm.stopPrank();

        handler = new Handler(game, owner, treasury, lockOperator);
        targetContract(address(handler));
    }

    /// Exact ETH conservation: poolFree + poolLocked + prizePool + active stakes
    /// + withdrawable credits ALWAYS equals `address(game).balance`.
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
        assertGe(
            address(game).balance,
            game.poolFree() + game.poolLocked() + credited + liveStakes,
            "solvency floor must hold"
        );
    }

    /// `poolLocked` must equal the exact sum of `trancheWei` across all Locked/Claiming matches.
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

    /// `totalPendingShortfallWei` must equal the exact sum of `matchShortfallWei`
    /// across all Locked/Claiming matches, and terminal matches must have 0 pending shortfall.
    function invariant_totalPendingShortfallMatchesLiveClampedMatches() public view {
        uint256 livePendingShortfalls;
        uint256 n = handler.createdCount();
        for (uint256 i = 0; i < n; i++) {
            bytes32 id = keccak256(abi.encode("inv", i));
            (CrossChainGame.Status status,,,,,,,,,,,,,,,,) = game.matches(id);
            uint128 s = game.matchShortfallWei(id);
            if (status == CrossChainGame.Status.Locked || status == CrossChainGame.Status.Claiming) {
                livePendingShortfalls += s;
            } else {
                assertEq(s, 0, "non-live match must have zero matchShortfallWei");
            }
        }
        assertEq(
            game.totalPendingShortfallWei(),
            livePendingShortfalls,
            "totalPendingShortfallWei must match sum of live clamped shortfalls"
        );
    }

    /// `totalShortfallWei` must equal the exact sum of `shortfallOwed` across all players.
    function invariant_totalShortfallMatchesPlayerOwed() public view {
        uint256 owed = game.shortfallOwed(handler.player()) + game.shortfallOwed(address(handler.hostilePlayer()));
        assertEq(game.totalShortfallWei(), owed, "totalShortfallWei must match sum of shortfallOwed");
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

    /// Even under live `setConfig` changes, every Locked/Claiming match must
    /// satisfy `timeoutOpensAt >= claimWindowEnd + 2 * matchSkewMarginSecs[id]`.
    function invariant_claimWindowEndAndTimeoutOrdering() public view {
        uint256 n = handler.createdCount();
        for (uint256 i = 0; i < n; i++) {
            bytes32 id = keccak256(abi.encode("inv", i));
            (CrossChainGame.Status status,,,,,,,,,,,, uint64 claimEnd,,,, uint64 timeoutOpens) = game.matches(id);
            if (status == CrossChainGame.Status.Locked || status == CrossChainGame.Status.Claiming) {
                uint32 matchSkew = game.matchSkewMarginSecs(id);
                assertGe(
                    uint256(timeoutOpens),
                    uint256(claimEnd) + 2 * uint256(matchSkew),
                    "timeoutOpensAt must stay >= claimWindowEnd + 2*matchSkew"
                );
            }
        }
    }

    /// Adversarial timing & shortfall-seniority ghost assertions.
    function invariant_noAdversarialTimingOrShortfallBypass() public view {
        assertEq(
            handler.ghost_lateNonLoseAllSettleSucceeded(), 0, "non-LoseAll settle() must NEVER succeed past D + 7*W"
        );
        assertEq(
            handler.ghost_poolWithdrawBypassedShortfall(),
            0,
            "poolWithdraw must NEVER succeed while shortfalls are outstanding"
        );
        assertEq(
            handler.ghost_nonOpLockStarvedShortfall(),
            0,
            "non-operator lockTranche must NEVER starve waiting claimShortfall claimants"
        );
        assertEq(
            handler.ghost_operatorSignerBypassedLockGuard(),
            0,
            "operatorSigner() must NEVER bypass exclusive mirror-lock separation"
        );
        assertEq(
            handler.ghost_inWindowWinAllStrippedByLateMirror(),
            0,
            "ISA-CHAIN-1: in-window WinAll or counter-equivocation must NEVER be stripped by lateMirrorClaim"
        );
    }

    /// Per-match signer and maxTranche snapshots remain pinned to creation-time
    /// values across arbitrary live `setConfig` rotations and cuts (A1 / A2 / N1).
    function invariant_perMatchSignerAndTrancheSnapshotsImmutable() public view {
        uint256 n = handler.createdCount();
        for (uint256 i = 0; i < n; i++) {
            bytes32 id = keccak256(abi.encode("inv", i));
            (,,,,,,,,, uint256 opPkAtCreate, uint128 maxTrancheAtCreate) = handler.meta(id);
            assertEq(
                game.matchOperatorSigner(id), vm.addr(opPkAtCreate), "matchOperatorSigner snapshot must stay pinned"
            );
            assertEq(game.matchMaxTrancheWei(id), maxTrancheAtCreate, "matchMaxTrancheWei snapshot must stay pinned");
        }
    }
}

/// @dev Coupled 2-leg sequence-fuzz handler modeling Leg A (`playerIsP1 = true`)
///      and Leg B (`playerIsP1 = false`) with independent monotonic clocks
///      satisfying `|tA - tB| <= S < W/2`, varying `firstCommitter ∈ {1, 2}` and
///      all 6 payoff-matrix cells, exercising `openClaim`, `supersedeClaim`,
///      `submitEquivocationProof`, `proveLocalEquivocation`, `settle`,
///      `settleClaim`, `refundTimeout`, `setLockOperator`,
///      `transferOwnership`/`acceptOwnership`, `withdrawFor`, and an adversarial
///      `ISA-CHAIN-1` lower-step late-mirror poisoning + honest rebuttal sequence.
contract CrossChainGameTwoLegHandler is Test {
    CrossChainGame public legA;
    CrossChainGame public legB;

    uint256 public constant OP_PK = 0xA11CE;
    uint256 public constant P1_SESSION_PK = 0xB0B1;
    uint256 public constant P2_SESSION_PK = 0xCA72;

    uint128 public constant STAKE = 0.0025 ether;
    uint128 public constant TRANCHE = 0.0025 ether;
    uint32 public constant W = 3600;
    uint32 public constant S = 900;
    uint256 public constant INITIAL_POOL_PER_LEG = 10 ether;
    uint256 public constant MAX_MATCHES = 12;

    address public ownerA;
    address public ownerAAlt = makeAddr("twoLegOwnerAAlt");
    address public ownerB;
    address public ownerBAlt = makeAddr("twoLegOwnerBAlt");
    address public treasuryA = makeAddr("twoLegTreasuryA");
    address public treasuryB = makeAddr("twoLegTreasuryB");
    address public lockOpA = makeAddr("twoLegLockOpA");
    address public lockOpB = makeAddr("twoLegLockOpB");
    address public playerA = makeAddr("twoLegPlayerA");
    address public playerB = makeAddr("twoLegPlayerB");

    uint64 public tA;
    uint64 public tB;

    struct CoupledMatch {
        bytes32 id;
        uint64 quoteTs;
        uint64 fundDeadline;
        uint64 matchDeadline;
        uint8 firstCommitter; // 1 | 2
        uint8 matchupType; // 0 | 1
        uint8 p1Guess; // 0 | 1
        uint8 p2Guess; // 0 | 1
        bool p1RevealsFirst;
        bytes32 rMatchup;
        uint8 pubMaxStep; // 255 = none
        bool pubP1Eq;
        bool pubP2Eq;
        bool pubOutcomeCert;
        uint8 settledOutcomeA; // 255 = unset / refundedTimeout
        uint8 settledOutcomeB;
        bool terminalA;
        bool terminalB;
        bool refundedTimeoutA;
        bool refundedTimeoutB;
    }

    bytes32[] public matchIds;
    mapping(bytes32 => CoupledMatch) public coupled;

    // Ghost violation counters asserted == 0 by invariants.
    uint256 public ghost_bothLegsWonAll;
    uint256 public ghost_winAllUnbackedByLoseAll;
    uint256 public ghost_honestWinnerStrippedByLateMirror;

    constructor(CrossChainGame legA_, CrossChainGame legB_, address ownerA_, address ownerB_) {
        legA = legA_;
        legB = legB_;
        ownerA = ownerA_;
        ownerB = ownerB_;
        tA = uint64(vm.getBlockTimestamp());
        tB = tA;

        vm.deal(playerA, 100 ether);
        vm.deal(playerB, 100 ether);
        vm.deal(ownerA, 100 ether);
        vm.deal(ownerB, 100 ether);
        vm.deal(ownerAAlt, 100 ether);
        vm.deal(ownerBAlt, 100 ether);
    }

    function _sign(uint256 pk, bytes32 d) internal pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(pk, d);
        return abi.encodePacked(r, s, v);
    }

    function _certFor(CoupledMatch memory cm, bool forA) internal view returns (CertLib.MatchLiveCert memory) {
        address localContract = forA ? address(legA) : address(legB);
        address remoteContract = forA ? address(legB) : address(legA);
        address localPlayer = forA ? playerA : playerB;
        address remotePlayer = forA ? playerB : playerA;
        address localSession = forA ? vm.addr(P1_SESSION_PK) : vm.addr(P2_SESSION_PK);
        address remoteSession = forA ? vm.addr(P2_SESSION_PK) : vm.addr(P1_SESSION_PK);

        return CertLib.MatchLiveCert({
            matchId: cm.id,
            tournamentId: 1,
            matchupCommitment: sha256(abi.encodePacked(cm.rMatchup)),
            legA: CertLib.Leg({
                chainTag: keccak256("eip155:84532"),
                contractId: bytes32(uint256(uint160(remoteContract))),
                player: bytes32(uint256(uint160(remotePlayer))),
                sessionKey: remoteSession,
                stake: STAKE,
                tranche: TRANCHE
            }),
            legB: CertLib.Leg({
                chainTag: keccak256("eip155:84532"),
                contractId: bytes32(uint256(uint160(localContract))),
                player: bytes32(uint256(uint160(localPlayer))),
                sessionKey: localSession,
                stake: STAKE,
                tranche: TRANCHE
            }),
            quoteTimestamp: cm.quoteTs,
            quoteMaxAgeSecs: 600,
            matchDeadline: cm.matchDeadline,
            claimWindowSecs: W,
            // CrossChainGame enforces (aIsP1 == 1) != playerIsP1.
            aIsP1: forA ? 0 : 1
        });
    }

    function _liveSigsFor(bytes32 liveDigest, bool forA) internal pure returns (bytes[3] memory) {
        uint256 localPk = forA ? P1_SESSION_PK : P2_SESSION_PK;
        uint256 remotePk = forA ? P2_SESSION_PK : P1_SESSION_PK;
        return [_sign(remotePk, liveDigest), _sign(localPk, liveDigest), _sign(OP_PK, liveDigest)];
    }

    function _cpSigsFor(bytes32 cpDigest, bool forA) internal pure returns (bytes[2] memory) {
        uint256 localPk = forA ? P1_SESSION_PK : P2_SESSION_PK;
        uint256 remotePk = forA ? P2_SESSION_PK : P1_SESSION_PK;
        return [_sign(remotePk, cpDigest), _sign(localPk, cpDigest)];
    }

    function _checkpointFor(CoupledMatch memory cm, bytes32 liveDigest, uint8 step, bytes32 salt)
        internal
        pure
        returns (CertLib.Checkpoint memory)
    {
        uint8 g1 = CertLib.UNREVEALED;
        uint8 g2 = CertLib.UNREVEALED;
        if (step == 3) {
            if (cm.p1RevealsFirst) g1 = cm.p1Guess;
            else g2 = cm.p2Guess;
        } else if (step == 4) {
            g1 = cm.p1Guess;
            g2 = cm.p2Guess;
        }
        return CertLib.Checkpoint({
            matchLiveDigest: liveDigest,
            stepCount: step,
            p1Commit: step >= 1 ? keccak256(abi.encode("p1c", cm.id)) : bytes32(0),
            p2Commit: step >= 2 ? keccak256(abi.encode("p2c", cm.id)) : bytes32(0),
            p1Guess: g1,
            p2Guess: g2,
            firstCommitter: step >= 1 ? cm.firstCommitter : 255,
            matchupType: step == 4 ? cm.matchupType : 255,
            transcriptHash: keccak256(abi.encode("2leg", cm.id, step, salt)),
            rMatchup: step == 4 ? cm.rMatchup : bytes32(0)
        });
    }

    function _outcomeFor(CoupledMatch memory cm, bytes32 liveDigest)
        internal
        pure
        returns (CertLib.OutcomeCert memory)
    {
        CertLib.Checkpoint memory cp4 = _checkpointFor(cm, liveDigest, 4, bytes32(0));
        uint8 kind = CertLib.deriveTerminalOutcome(cp4);
        return CertLib.OutcomeCert({
            matchId: cm.id,
            matchLiveDigest: liveDigest,
            outcomeKind: kind,
            stepCount: CertLib.TERMINAL_STEP_COUNT,
            p1Guess: cm.p1Guess,
            p2Guess: cm.p2Guess,
            firstCommitter: cm.firstCommitter,
            matchupType: cm.matchupType,
            transcriptHash: keccak256(abi.encode("2leg-oc", cm.id))
        });
    }

    function _isWinAll(uint8 kind, bool isP1) internal pure returns (bool) {
        bool p1Wins = kind == CertLib.HETERO_P1_WINS || kind == CertLib.TIMEOUT_P1_WINS;
        bool p2Wins = kind == CertLib.HETERO_P2_WINS || kind == CertLib.TIMEOUT_P2_WINS;
        return (p1Wins && isP1) || (p2Wins && !isP1);
    }

    function _isLoseAll(uint8 kind, bool isP1) internal pure returns (bool) {
        bool p1Wins = kind == CertLib.HETERO_P1_WINS || kind == CertLib.TIMEOUT_P1_WINS;
        bool p2Wins = kind == CertLib.HETERO_P2_WINS || kind == CertLib.TIMEOUT_P2_WINS;
        return (p1Wins && !isP1) || (p2Wins && isP1);
    }

    function _recordTerminal(CoupledMatch storage cm, bool forA, uint8 outcomeKind, bool isRefundTimeout) internal {
        if (forA) {
            cm.terminalA = true;
            cm.settledOutcomeA = outcomeKind;
            cm.refundedTimeoutA = isRefundTimeout;
        } else {
            cm.terminalB = true;
            cm.settledOutcomeB = outcomeKind;
            cm.refundedTimeoutB = isRefundTimeout;
        }
        if (cm.terminalA && cm.terminalB) {
            bool aWon = !cm.refundedTimeoutA && _isWinAll(cm.settledOutcomeA, true);
            bool bWon = !cm.refundedTimeoutB && _isWinAll(cm.settledOutcomeB, false);
            bool aLost = !cm.refundedTimeoutA && _isLoseAll(cm.settledOutcomeA, true);
            bool bLost = !cm.refundedTimeoutB && _isLoseAll(cm.settledOutcomeB, false);
            if (aWon && bWon) ghost_bothLegsWonAll++;
            if ((aWon && !bLost) || (bWon && !aLost)) ghost_winAllUnbackedByLoseAll++;
        }
    }

    function createCoupledMatch(bool hetero, bool p1First, bool p1GuessOne, bool p2GuessOne, bool p1RevealsFirst)
        external
    {
        if (matchIds.length >= MAX_MATCHES) return;
        uint64 baseNow = tA > tB ? tA : tB;
        // Keep fundDeadline / matchDeadline tight (4500s / 4800s, strictly >= W + 900)
        // so both legs satisfy `now + W <= fundDeadline` under clock skew and short
        // invariant sequences exercise ALL 8 dispute windows + settlement + timeout!
        uint64 fd = baseNow + 4500;
        uint64 md = baseNow + 4800;
        bytes32 id = keccak256(abi.encode("coupled", matchIds.length));
        bytes32 rMatchup = bytes32(((matchIds.length + 1) << 1) | (hetero ? 1 : 0));

        CoupledMatch storage cm = coupled[id];
        cm.id = id;
        cm.quoteTs = baseNow;
        cm.fundDeadline = fd;
        cm.matchDeadline = md;
        cm.firstCommitter = p1First ? 1 : 2;
        cm.matchupType = hetero ? 1 : 0;
        cm.p1Guess = p1GuessOne ? 1 : 0;
        cm.p2Guess = p2GuessOne ? 1 : 0;
        cm.p1RevealsFirst = p1RevealsFirst;
        cm.rMatchup = rMatchup;
        cm.pubMaxStep = 255;
        cm.settledOutcomeA = 255;
        cm.settledOutcomeB = 255;

        // Create + lock Leg A (playerIsP1 = true) at clock tA.
        vm.warp(tA);
        bytes32 createDigestA = keccak256(
            abi.encode(
                vm.getChainId(),
                address(legA),
                id,
                playerA,
                vm.addr(P1_SESSION_PK),
                vm.addr(P2_SESSION_PK),
                true,
                fd,
                md
            )
        );
        vm.prank(playerA);
        legA.createMatch{value: STAKE}(
            id, vm.addr(P1_SESSION_PK), vm.addr(P2_SESSION_PK), true, fd, md, _sign(OP_PK, createDigestA)
        );
        CertLib.MatchLiveCert memory certA = _certFor(cm, true);
        legA.lockTranche(certA, _sign(OP_PK, CertLib.matchLiveDigest(certA)));

        // Create + lock Leg B (playerIsP1 = false) at clock tB.
        vm.warp(tB);
        bytes32 createDigestB = keccak256(
            abi.encode(
                vm.getChainId(),
                address(legB),
                id,
                playerB,
                vm.addr(P2_SESSION_PK),
                vm.addr(P1_SESSION_PK),
                false,
                fd,
                md
            )
        );
        vm.prank(playerB);
        legB.createMatch{value: STAKE}(
            id, vm.addr(P2_SESSION_PK), vm.addr(P1_SESSION_PK), false, fd, md, _sign(OP_PK, createDigestB)
        );
        CertLib.MatchLiveCert memory certB = _certFor(cm, false);
        legB.lockTranche(certB, _sign(OP_PK, CertLib.matchLiveDigest(certB)));

        matchIds.push(id);
    }

    function openClaimOnLeg(uint256 idxSeed, bool onA, uint8 stepSeed) external {
        if (matchIds.length == 0) return;
        CoupledMatch storage cm = coupled[matchIds[bound(idxSeed, 0, matchIds.length - 1)]];
        CrossChainGame target = onA ? legA : legB;
        uint64 nowTs = onA ? tA : tB;
        vm.warp(nowTs);

        (CrossChainGame.Status st,,,,, bool localEq,,,,,,,,,,, uint64 timeoutOpens) = target.matches(cm.id);
        if (st != CrossChainGame.Status.Locked || localEq || target.localEquivocated(cm.id) || nowTs > timeoutOpens) {
            return;
        }

        uint8 step = stepSeed % 5;
        CertLib.MatchLiveCert memory cert = _certFor(cm, onA);
        bytes32 ld = CertLib.matchLiveDigest(cert);
        CertLib.Checkpoint memory cp = _checkpointFor(cm, ld, step, bytes32(0));
        uint8 rawOut = CertLib.deriveClaimOutcome(cp);
        uint256 stepEnd = uint256(cm.matchDeadline) + (uint256(step) + 1) * uint256(W);
        if (nowTs > stepEnd) {
            if (!_isLoseAll(rawOut, onA)) return;
            uint256 sPlus2 = uint256(cm.matchDeadline) + (uint256(step) + 2) * uint256(W);
            uint256 lateCap = sPlus2 < uint256(cm.matchDeadline) + 6 * uint256(W)
                ? sPlus2
                : uint256(cm.matchDeadline) + 6 * uint256(W);
            if (nowTs > lateCap) return;
        }
        target.openClaim(cert, cp, _liveSigsFor(ld, onA), _cpSigsFor(CertLib.checkpointDigest(cp), onA));
        if (cm.pubMaxStep == 255 || step > cm.pubMaxStep) cm.pubMaxStep = step;
    }

    function supersedeClaimOnLeg(uint256 idxSeed, bool onA, uint8 stepSeed) external {
        if (matchIds.length == 0) return;
        CoupledMatch storage cm = coupled[matchIds[bound(idxSeed, 0, matchIds.length - 1)]];
        CrossChainGame target = onA ? legA : legB;
        uint64 nowTs = onA ? tA : tB;
        vm.warp(nowTs);

        (CrossChainGame.Status st,,,,, bool localEq,,,,,,,,, uint8 bestStep, uint8 bestOut,) = target.matches(cm.id);
        if (
            st != CrossChainGame.Status.Claiming || localEq || target.localEquivocated(cm.id)
                || bestStep >= CertLib.TERMINAL_STEP_COUNT || nowTs > uint256(cm.matchDeadline) + 7 * uint256(W)
        ) return;

        uint8 nextStep = uint8(bound(stepSeed, bestStep + 1, CertLib.TERMINAL_STEP_COUNT));
        CertLib.MatchLiveCert memory cert = _certFor(cm, onA);
        bytes32 ld = CertLib.matchLiveDigest(cert);
        CertLib.Checkpoint memory cp = _checkpointFor(cm, ld, nextStep, bytes32(0));
        uint8 rawOut = CertLib.deriveClaimOutcome(cp);
        uint256 stepEnd = uint256(cm.matchDeadline) + (uint256(nextStep) + 1) * uint256(W);
        bool isLate = target.lateMirrorClaim(cm.id);
        if (nowTs > stepEnd) {
            bool prevWin = _isWinAll(bestOut, onA);
            bool rawWin = _isWinAll(rawOut, onA);
            bool rawLose = _isLoseAll(rawOut, onA);
            if (prevWin && !rawWin) {
                // Branch A
            } else if (rawLose) {
                uint256 sPlus2 = uint256(cm.matchDeadline) + (uint256(nextStep) + 2) * uint256(W);
                uint256 lateCap = sPlus2 < uint256(cm.matchDeadline) + 6 * uint256(W)
                    ? sPlus2
                    : uint256(cm.matchDeadline) + 6 * uint256(W);
                if (nowTs > lateCap) return;
            } else if (isLate) {
                if (nowTs > uint256(cm.matchDeadline) + 6 * uint256(W)) return;
            } else {
                return;
            }
        }
        target.supersedeClaim(cert, cp, _cpSigsFor(CertLib.checkpointDigest(cp), onA));
        if (cm.pubMaxStep == 255 || nextStep > cm.pubMaxStep) cm.pubMaxStep = nextStep;
        if (nowTs <= stepEnd && _isWinAll(rawOut, onA)) {
            (,,,,,,,,,,,,,,, uint8 actualOut,) = target.matches(cm.id);
            if (target.lateMirrorClaim(cm.id) || actualOut != rawOut) {
                ghost_honestWinnerStrippedByLateMirror++;
            }
        }
    }

    function submitCounterEquivocationOnLeg(uint256 idxSeed, bool onA, uint8 stepSeed) external {
        if (matchIds.length == 0) return;
        CoupledMatch storage cm = coupled[matchIds[bound(idxSeed, 0, matchIds.length - 1)]];
        CrossChainGame target = onA ? legA : legB;
        uint64 nowTs = onA ? tA : tB;
        vm.warp(nowTs);

        (CrossChainGame.Status st,,,,, bool localEq, bool counterEq,,,,,,,,,,) = target.matches(cm.id);
        if (
            (st != CrossChainGame.Status.Locked && st != CrossChainGame.Status.Claiming) || counterEq
                || nowTs > uint256(cm.matchDeadline) + 7 * uint256(W)
        ) return;

        uint8 step = stepSeed % 5;
        CertLib.MatchLiveCert memory cert = _certFor(cm, onA);
        bytes32 ld = CertLib.matchLiveDigest(cert);
        CertLib.Checkpoint memory cpA = _checkpointFor(cm, ld, step, bytes32(uint256(101)));
        CertLib.Checkpoint memory cpB = _checkpointFor(cm, ld, step, bytes32(uint256(202)));
        uint256 remotePk = onA ? P2_SESSION_PK : P1_SESSION_PK;
        target.submitEquivocationProof(
            cert,
            cpA,
            cpB,
            _sign(remotePk, CertLib.checkpointDigest(cpA)),
            _sign(remotePk, CertLib.checkpointDigest(cpB))
        );
        if (onA) cm.pubP2Eq = true;
        else cm.pubP1Eq = true;
        if (!localEq && !target.localEquivocated(cm.id)) {
            (,,,,,,,,,,,,,,, uint8 actualOut,) = target.matches(cm.id);
            if (target.lateMirrorClaim(cm.id) || !_isWinAll(actualOut, onA)) {
                ghost_honestWinnerStrippedByLateMirror++;
            }
        }
    }

    function proveLocalEquivocationOnLeg(uint256 idxSeed, bool onA, uint8 stepSeed) external {
        if (matchIds.length == 0) return;
        CoupledMatch storage cm = coupled[matchIds[bound(idxSeed, 0, matchIds.length - 1)]];
        CrossChainGame target = onA ? legA : legB;
        uint64 nowTs = onA ? tA : tB;
        vm.warp(nowTs);

        (CrossChainGame.Status st,,,,, bool localEq,,,,,,,, bytes32 ld,,,) = target.matches(cm.id);
        if (
            (st != CrossChainGame.Status.Locked && st != CrossChainGame.Status.Claiming) || localEq
                || target.localEquivocated(cm.id) || ld == bytes32(0)
        ) return;

        uint8 step = stepSeed % 5;
        CertLib.Checkpoint memory cpA = _checkpointFor(cm, ld, step, bytes32(uint256(303)));
        CertLib.Checkpoint memory cpB = _checkpointFor(cm, ld, step, bytes32(uint256(404)));
        uint256 localPk = onA ? P1_SESSION_PK : P2_SESSION_PK;
        target.proveLocalEquivocation(
            cm.id,
            cpA,
            cpB,
            _sign(localPk, CertLib.checkpointDigest(cpA)),
            _sign(localPk, CertLib.checkpointDigest(cpB))
        );
        if (onA) cm.pubP1Eq = true;
        else cm.pubP2Eq = true;
    }

    function settleOnLeg(uint256 idxSeed, bool onA) external {
        if (matchIds.length == 0) return;
        CoupledMatch storage cm = coupled[matchIds[bound(idxSeed, 0, matchIds.length - 1)]];
        CrossChainGame target = onA ? legA : legB;
        uint64 nowTs = onA ? tA : tB;
        vm.warp(nowTs);

        (CrossChainGame.Status st,,,,, bool localEq,,,,,,,,,,,) = target.matches(cm.id);
        if (st != CrossChainGame.Status.Locked && st != CrossChainGame.Status.Claiming) return;

        CertLib.MatchLiveCert memory cert = _certFor(cm, onA);
        bytes32 ld = CertLib.matchLiveDigest(cert);
        CertLib.OutcomeCert memory oc = _outcomeFor(cm, ld);
        bool isLose = _isLoseAll(oc.outcomeKind, onA);
        if (st == CrossChainGame.Status.Claiming && (localEq || target.localEquivocated(cm.id)) && !isLose) return;
        if (!isLose && nowTs > uint256(cm.matchDeadline) + 6 * uint256(W)) return;

        target.settle(cert, oc, _liveSigsFor(ld, onA), _liveSigsFor(CertLib.outcomeDigest(oc), onA));
        cm.pubOutcomeCert = true;
        _recordTerminal(cm, onA, oc.outcomeKind, false);
    }

    /// @dev Adversarial ISA-CHAIN-1 sequence: poison a Locked leg with a lower-step
    ///      late-mirror LoseAll claim (`cp1` in `(D+2W, D+3W]` or `cp3` in `(D+4W, D+5W]`),
    ///      then verify that the honest winner's timely `cp4` WinAll (or counter-equivocation)
    ///      clears `lateMirrorClaim` and retains full uncapped `WinAll`.
    function poisonLowerStepThenHonestRebut(uint256 idxSeed, bool onA, bool useEquivocation) external {
        if (matchIds.length == 0) return;
        CoupledMatch storage cm = coupled[matchIds[bound(idxSeed, 0, matchIds.length - 1)]];
        CrossChainGame target = onA ? legA : legB;
        uint64 nowTs = onA ? tA : tB;
        vm.warp(nowTs);

        (CrossChainGame.Status st,,,,, bool localEq,,,,,,,,,,,) = target.matches(cm.id);
        if (st != CrossChainGame.Status.Locked || localEq || target.localEquivocated(cm.id)) return;

        CertLib.MatchLiveCert memory cert = _certFor(cm, onA);
        bytes32 ld = CertLib.matchLiveDigest(cert);
        CertLib.Checkpoint memory cp4 = _checkpointFor(cm, ld, 4, bytes32(0));
        uint8 cp4Out = CertLib.deriveClaimOutcome(cp4);
        if (!useEquivocation && !_isWinAll(cp4Out, onA)) return;

        // Pick a lower step (`cp1` or `cp3`) that is LoseAll on this leg and currently in its late-mirror window.
        uint8 poisonStep = 255;
        CertLib.Checkpoint memory cp1 = _checkpointFor(cm, ld, 1, bytes32(0));
        CertLib.Checkpoint memory cp3 = _checkpointFor(cm, ld, 3, bytes32(0));
        if (
            _isLoseAll(CertLib.deriveClaimOutcome(cp1), onA) && nowTs > uint256(cm.matchDeadline) + 2 * uint256(W)
                && nowTs <= uint256(cm.matchDeadline) + 3 * uint256(W)
        ) {
            poisonStep = 1;
        } else if (
            _isLoseAll(CertLib.deriveClaimOutcome(cp3), onA) && nowTs > uint256(cm.matchDeadline) + 4 * uint256(W)
                && nowTs <= uint256(cm.matchDeadline) + 5 * uint256(W)
        ) {
            poisonStep = 3;
        }
        if (poisonStep == 255) return;

        CertLib.Checkpoint memory cpPoison = poisonStep == 1 ? cp1 : cp3;
        target.openClaim(cert, cpPoison, _liveSigsFor(ld, onA), _cpSigsFor(CertLib.checkpointDigest(cpPoison), onA));
        if (cm.pubMaxStep == 255 || poisonStep > cm.pubMaxStep) cm.pubMaxStep = poisonStep;
        assertTrue(target.lateMirrorClaim(cm.id), "poison step must set lateMirrorClaim");

        if (useEquivocation) {
            CertLib.Checkpoint memory eqA = _checkpointFor(cm, ld, 2, bytes32(uint256(701)));
            CertLib.Checkpoint memory eqB = _checkpointFor(cm, ld, 2, bytes32(uint256(702)));
            uint256 remotePk = onA ? P2_SESSION_PK : P1_SESSION_PK;
            target.submitEquivocationProof(
                cert,
                eqA,
                eqB,
                _sign(remotePk, CertLib.checkpointDigest(eqA)),
                _sign(remotePk, CertLib.checkpointDigest(eqB))
            );
            if (onA) cm.pubP2Eq = true;
            else cm.pubP1Eq = true;
            (,,,,,,,,,,,,,,, uint8 eqOut,) = target.matches(cm.id);
            if (target.lateMirrorClaim(cm.id) || !_isWinAll(eqOut, onA)) {
                ghost_honestWinnerStrippedByLateMirror++;
            }
        } else {
            // Timely cp4 at nowTs <= D + 5*W MUST clear lateMirrorClaim and stay uncapped WinAll!
            target.supersedeClaim(cert, cp4, _cpSigsFor(CertLib.checkpointDigest(cp4), onA));
            if (cm.pubMaxStep == 255 || 4 > cm.pubMaxStep) cm.pubMaxStep = 4;
            (,,,,,,,,,,,,,,, uint8 actualOut,) = target.matches(cm.id);
            if (target.lateMirrorClaim(cm.id) || actualOut != cp4Out) {
                ghost_honestWinnerStrippedByLateMirror++;
            }
        }
    }

    /// @dev Online watchtower relay for one leg at its CURRENT monotonic clock
    ///      (never rewinding time). Mirrors any public OutcomeCert, equivocation
    ///      proof, or higher checkpoint observed on the opposite chain.
    function _relayLeg(CoupledMatch storage cm, bool targetIsA) internal {
        if (targetIsA ? cm.terminalA : cm.terminalB) return;
        CrossChainGame target = targetIsA ? legA : legB;
        uint64 nowTs = targetIsA ? tA : tB;
        vm.warp(nowTs);

        (CrossChainGame.Status st,,,,, bool localEq, bool counterEq,,,,,,,, uint8 bestStep, uint8 bestOut,) =
            target.matches(cm.id);
        if (st != CrossChainGame.Status.Locked && st != CrossChainGame.Status.Claiming) return;

        CertLib.MatchLiveCert memory cert = _certFor(cm, targetIsA);
        bytes32 ld = CertLib.matchLiveDigest(cert);

        // 1) Public 3-of-3 OutcomeCert
        if (cm.pubOutcomeCert) {
            CertLib.OutcomeCert memory oc = _outcomeFor(cm, ld);
            bool isLose = _isLoseAll(oc.outcomeKind, targetIsA);
            bool isWin = _isWinAll(oc.outcomeKind, targetIsA);
            bool anyLocalEq = localEq || target.localEquivocated(cm.id);
            bool isPostRebuttalDowngrade = st == CrossChainGame.Status.Claiming && !anyLocalEq
                && _isWinAll(bestOut, targetIsA) && !isWin && !isLose;
            bool canSettle = (st == CrossChainGame.Status.Locked || !anyLocalEq || isLose)
                && (isLose || nowTs <= uint256(cm.matchDeadline) + 6 * uint256(W) || isPostRebuttalDowngrade);
            if (canSettle) {
                target.settle(cert, oc, _liveSigsFor(ld, targetIsA), _liveSigsFor(CertLib.outcomeDigest(oc), targetIsA));
                (CrossChainGame.Status stAfter,,,,,,,,,,,,,,,,) = target.matches(cm.id);
                if (stAfter == CrossChainGame.Status.Settled) {
                    _recordTerminal(cm, targetIsA, oc.outcomeKind, false);
                }
                return;
            }
        }

        // 2) Public local equivocation proof (deadline-free!)
        bool localPubEq = targetIsA ? cm.pubP1Eq : cm.pubP2Eq;
        if (localPubEq && !localEq && !target.localEquivocated(cm.id)) {
            CertLib.Checkpoint memory eqA = _checkpointFor(cm, ld, 2, bytes32(uint256(801)));
            CertLib.Checkpoint memory eqB = _checkpointFor(cm, ld, 2, bytes32(uint256(802)));
            uint256 localPk = targetIsA ? P1_SESSION_PK : P2_SESSION_PK;
            target.proveLocalEquivocation(
                cm.id,
                eqA,
                eqB,
                _sign(localPk, CertLib.checkpointDigest(eqA)),
                _sign(localPk, CertLib.checkpointDigest(eqB))
            );
            (st,,,,, localEq, counterEq,,,,,,,, bestStep, bestOut,) = target.matches(cm.id);
        }

        // 3) Public counter equivocation proof (up to D + 7*W)
        bool remotePubEq = targetIsA ? cm.pubP2Eq : cm.pubP1Eq;
        if (remotePubEq && !counterEq && nowTs <= uint256(cm.matchDeadline) + 7 * uint256(W)) {
            CertLib.Checkpoint memory eqA = _checkpointFor(cm, ld, 2, bytes32(uint256(901)));
            CertLib.Checkpoint memory eqB = _checkpointFor(cm, ld, 2, bytes32(uint256(902)));
            uint256 remotePk = targetIsA ? P2_SESSION_PK : P1_SESSION_PK;
            target.submitEquivocationProof(
                cert,
                eqA,
                eqB,
                _sign(remotePk, CertLib.checkpointDigest(eqA)),
                _sign(remotePk, CertLib.checkpointDigest(eqB))
            );
            return;
        }

        // 4) Public highest checkpoint
        if (cm.pubMaxStep == 255 || localEq || target.localEquivocated(cm.id) || bestStep == type(uint8).max) return;
        CertLib.Checkpoint memory cp = _checkpointFor(cm, ld, cm.pubMaxStep, bytes32(0));
        uint8 rawOut = CertLib.deriveClaimOutcome(cp);
        uint256 stepEnd = uint256(cm.matchDeadline) + (uint256(cm.pubMaxStep) + 1) * uint256(W);

        if (st == CrossChainGame.Status.Locked) {
            if (nowTs <= stepEnd) {
                target.openClaim(
                    cert, cp, _liveSigsFor(ld, targetIsA), _cpSigsFor(CertLib.checkpointDigest(cp), targetIsA)
                );
            } else if (_isLoseAll(rawOut, targetIsA)) {
                uint256 sPlus2 = uint256(cm.matchDeadline) + (uint256(cm.pubMaxStep) + 2) * uint256(W);
                uint256 lateCap = sPlus2 < uint256(cm.matchDeadline) + 6 * uint256(W)
                    ? sPlus2
                    : uint256(cm.matchDeadline) + 6 * uint256(W);
                if (nowTs <= lateCap) {
                    target.openClaim(
                        cert, cp, _liveSigsFor(ld, targetIsA), _cpSigsFor(CertLib.checkpointDigest(cp), targetIsA)
                    );
                }
            }
        } else if (st == CrossChainGame.Status.Claiming && bestStep < cm.pubMaxStep) {
            if (nowTs > uint256(cm.matchDeadline) + 7 * uint256(W)) return;
            bool ok = nowTs <= stepEnd;
            if (!ok) {
                bool prevWin = _isWinAll(bestOut, targetIsA);
                bool rawWin = _isWinAll(rawOut, targetIsA);
                if (prevWin && !rawWin) {
                    ok = true; // Branch A up to D + 7*W
                } else if (_isLoseAll(rawOut, targetIsA)) {
                    uint256 sPlus2 = uint256(cm.matchDeadline) + (uint256(cm.pubMaxStep) + 2) * uint256(W);
                    uint256 lateCap = sPlus2 < uint256(cm.matchDeadline) + 6 * uint256(W)
                        ? sPlus2
                        : uint256(cm.matchDeadline) + 6 * uint256(W);
                    ok = nowTs <= lateCap;
                } else if (target.lateMirrorClaim(cm.id)) {
                    ok = nowTs <= uint256(cm.matchDeadline) + 6 * uint256(W);
                }
            }
            if (ok) {
                target.supersedeClaim(cert, cp, _cpSigsFor(CertLib.checkpointDigest(cp), targetIsA));
            }
        }
    }

    function watchtowerRelayAll() public {
        uint256 n = matchIds.length;
        for (uint256 i = 0; i < n; i++) {
            CoupledMatch storage cm = coupled[matchIds[i]];
            _relayLeg(cm, true);
            _relayLeg(cm, false);
        }
    }

    function settleClaimOnLeg(uint256 idxSeed, bool onA) external {
        if (matchIds.length == 0) return;
        CoupledMatch storage cm = coupled[matchIds[bound(idxSeed, 0, matchIds.length - 1)]];
        // Online watchtower ensures any public proof on the opposite chain is relayed
        // at the current monotonic clock before settlement executes.
        _relayLeg(cm, onA);
        if (onA ? cm.terminalA : cm.terminalB) return;

        CrossChainGame target = onA ? legA : legB;
        uint64 nowTs = onA ? tA : tB;
        vm.warp(nowTs);

        (CrossChainGame.Status st,,,,, bool localEq, bool counterEq,,,,,, uint64 claimEnd,,, uint8 bestOut,) =
            target.matches(cm.id);
        if (st != CrossChainGame.Status.Claiming) return;
        bool immediateLocalForfeit = (localEq || target.localEquivocated(cm.id)) && !counterEq;
        if (!immediateLocalForfeit && nowTs <= claimEnd) return;

        target.settleClaim(cm.id);
        _recordTerminal(cm, onA, bestOut, false);
    }

    function refundTimeoutOnLeg(uint256 idxSeed, bool onA) external {
        if (matchIds.length == 0) return;
        CoupledMatch storage cm = coupled[matchIds[bound(idxSeed, 0, matchIds.length - 1)]];
        _relayLeg(cm, onA);
        if (onA ? cm.terminalA : cm.terminalB) return;

        CrossChainGame target = onA ? legA : legB;
        uint64 nowTs = onA ? tA : tB;
        vm.warp(nowTs);

        (CrossChainGame.Status st,,,,, bool localEq,,,,,,,,,, uint8 bestOut, uint64 timeoutOpens) =
            target.matches(cm.id);
        if (
            (st != CrossChainGame.Status.Locked && st != CrossChainGame.Status.Claiming) || localEq
                || target.localEquivocated(cm.id) || nowTs <= timeoutOpens
        ) return;

        target.refundTimeout(cm.id);
        if (st == CrossChainGame.Status.Claiming) {
            _recordTerminal(cm, onA, bestOut, false);
        } else {
            _recordTerminal(cm, onA, 255, true);
        }
    }

    /// @dev Advance independent clocks `tA` and `tB` monotonically while strictly
    ///      preserving `|tA - tB| <= S`, running online watchtower relays before
    ///      crossing claim/dispute windows so realistic online relay liveness holds
    ///      without ever rewinding timestamps.
    function warpClocks(uint32 stepSeed, int16 skewSeed) external {
        uint64 delta = uint64(bound(stepSeed, 60, 7200));
        // Always give the online watchtower its turn at current clocks before jumping
        // across claim/mirror windows.
        if (delta > 600) {
            watchtowerRelayAll();
        }
        uint64 maxCur = tA > tB ? tA : tB;
        uint64 nextBase = maxCur + delta;
        int256 halfSkew = bound(int256(skewSeed), -int256(uint256(S) / 2), int256(uint256(S) / 2));
        uint64 candA = uint64(uint256(int256(uint256(nextBase)) + halfSkew));
        uint64 candB = uint64(uint256(int256(uint256(nextBase)) - halfSkew));
        // Strictly monotonic and |candA - candB| <= S.
        if (candA < tA) candA = tA;
        if (candB < tB) candB = tB;
        if (candA > candB + S) candA = candB + S;
        if (candB > candA + S) candB = candA + S;
        tA = candA;
        tB = candB;
    }

    /// @dev Monotonically advance clocks to a specific window offset of an existing
    ///      coupled match (`D + windowSlot*W + subOffset`) with random clock skew
    ///      `<= S`, stepping through intermediate watchtower relays so late-mirror
    ///      windows, Branch A/B/C supersedes, equivocations, `settleClaim`, and
    ///      `refundTimeout` are hit densely in every fuzz run.
    function warpToMatchWindow(uint256 idxSeed, uint8 windowSlotSeed, uint16 subOffsetSeed, int16 skewSeed) external {
        if (matchIds.length == 0) return;
        CoupledMatch storage cm = coupled[matchIds[bound(idxSeed, 0, matchIds.length - 1)]];
        uint256 slot = bound(windowSlotSeed, 0, 9);
        uint256 sub = bound(subOffsetSeed, 1, W - 1);
        uint64 targetBase = uint64(uint256(cm.matchDeadline) + slot * uint256(W) + sub);
        uint64 maxCur = tA > tB ? tA : tB;
        if (targetBase <= maxCur) return;

        // Step in <= W/2 increments so online watchtower observes every intermediate window!
        uint64 cursor = maxCur;
        while (cursor < targetBase) {
            watchtowerRelayAll();
            uint64 step = targetBase - cursor > W / 2 ? uint64(W / 2) : (targetBase - cursor);
            cursor += step;
            tA = cursor > tA ? cursor : tA;
            tB = cursor > tB ? cursor : tB;
        }

        int256 halfSkew = bound(int256(skewSeed), -int256(uint256(S) / 2), int256(uint256(S) / 2));
        uint64 candA = uint64(uint256(int256(uint256(targetBase)) + halfSkew));
        uint64 candB = uint64(uint256(int256(uint256(targetBase)) - halfSkew));
        if (candA < tA) candA = tA;
        if (candB < tB) candB = tB;
        if (candA > candB + S) candA = candB + S;
        if (candB > candA + S) candB = candA + S;
        tA = candA;
        tB = candB;
    }

    function setLockOperatorOnLeg(bool onA, bool clearOp) external {
        CrossChainGame target = onA ? legA : legB;
        address curOwner = onA ? ownerA : ownerB;
        address nextOp = clearOp ? address(0) : (onA ? lockOpA : lockOpB);
        vm.prank(curOwner);
        target.setLockOperator(nextOp);
    }

    function rotateOwnershipOnLeg(bool onA) external {
        CrossChainGame target = onA ? legA : legB;
        if (onA) {
            address nextOwner = ownerA == ownerAAlt ? makeAddr("twoLegOwnerAInit") : ownerAAlt;
            vm.prank(ownerA);
            target.transferOwnership(nextOwner);
            vm.prank(nextOwner);
            target.acceptOwnership();
            ownerA = nextOwner;
        } else {
            address nextOwner = ownerB == ownerBAlt ? makeAddr("twoLegOwnerBInit") : ownerBAlt;
            vm.prank(ownerB);
            target.transferOwnership(nextOwner);
            vm.prank(nextOwner);
            target.acceptOwnership();
            ownerB = nextOwner;
        }
    }

    function withdrawForOnLeg(bool onA, bool forTreasury) external {
        CrossChainGame target = onA ? legA : legB;
        address recipient = forTreasury ? (onA ? treasuryA : treasuryB) : (onA ? playerA : playerB);
        if (target.withdrawable(recipient) == 0) return;
        target.withdrawFor(recipient);
    }

    function matchCount() external view returns (uint256) {
        return matchIds.length;
    }
}

/// @notice Coupled 2-leg cross-chain sequence-fuzz invariant suite (ISA-CHAIN-GAP-1):
///         proves across arbitrary interleavings of claims, supersedes, equivocations,
///         settles, timeouts, governance ops, and clock skew `|tA - tB| <= S < W/2`:
///         1) Never both legs WinAll; every WinAll is backed by opposite-leg LoseAll.
///         2) Combined 2-leg operator float never leaks below initial deposit.
///         3) Honest winner liveness against lower-step late-mirror poisoning (ISA-CHAIN-1).
///         4) Exact ETH solvency and `lateMirrorClaim => !WinAll` on both legs.
contract CrossChainGameTwoLegInvariantTest is Test {
    CrossChainGame internal legA;
    CrossChainGame internal legB;
    CrossChainGameTwoLegHandler internal handler;

    address internal ownerAInit = makeAddr("twoLegOwnerAInit");
    address internal ownerBInit = makeAddr("twoLegOwnerBInit");
    address internal treasuryA = makeAddr("twoLegTreasuryA");
    address internal treasuryB = makeAddr("twoLegTreasuryB");

    function setUp() public {
        vm.chainId(84532);
        vm.warp(1_765_000_000);
        bytes32 tag = keccak256("eip155:84532");

        CrossChainGame implA = new CrossChainGame();
        legA = CrossChainGame(
            payable(address(
                    new ERC1967Proxy(
                        address(implA),
                        abi.encodeCall(
                            CrossChainGame.initialize,
                            (
                                tag,
                                ownerAInit,
                                vm.addr(0xA11CE),
                                treasuryA,
                                5000,
                                0.0025 ether,
                                0.005 ether,
                                100 ether,
                                3600,
                                900
                            )
                        )
                    )
                ))
        );
        CrossChainGame implB = new CrossChainGame();
        legB = CrossChainGame(
            payable(address(
                    new ERC1967Proxy(
                        address(implB),
                        abi.encodeCall(
                            CrossChainGame.initialize,
                            (
                                tag,
                                ownerBInit,
                                vm.addr(0xA11CE),
                                treasuryB,
                                5000,
                                0.0025 ether,
                                0.005 ether,
                                100 ether,
                                3600,
                                900
                            )
                        )
                    )
                ))
        );

        vm.deal(ownerAInit, 100 ether);
        vm.deal(ownerBInit, 100 ether);
        vm.prank(ownerAInit);
        legA.poolDeposit{value: 10 ether}();
        vm.prank(ownerBInit);
        legB.poolDeposit{value: 10 ether}();

        handler = new CrossChainGameTwoLegHandler(legA, legB, ownerAInit, ownerBInit);
        targetContract(address(handler));
    }

    function invariant_twoLegFloatConservationAndNoDualWinAll() public view {
        assertEq(handler.ghost_bothLegsWonAll(), 0, "both legs must NEVER settle WinAll simultaneously");
        assertEq(handler.ghost_winAllUnbackedByLoseAll(), 0, "every WinAll must be backed by opposite-leg LoseAll");
        assertEq(
            handler.ghost_honestWinnerStrippedByLateMirror(),
            0,
            "ISA-CHAIN-1: honest winner must never be stripped by lower-step lateMirrorClaim"
        );

        // Count half-settled matches where one leg already paid WinAll (-TRANCHE)
        // while the opposite leg is still live (its STAKE reimbursement is still escrowed).
        uint256 inFlightBacking;
        uint256 n = handler.matchCount();
        for (uint256 i = 0; i < n; i++) {
            bytes32 id = handler.matchIds(i);
            (,,,,,,,,,,,,,, uint8 outA, uint8 outB, bool termA, bool termB, bool refA, bool refB) = handler.coupled(id);
            bool aWin = termA && !refA && (outA == CertLib.HETERO_P1_WINS || outA == CertLib.TIMEOUT_P1_WINS);
            bool bWin = termB && !refB && (outB == CertLib.HETERO_P2_WINS || outB == CertLib.TIMEOUT_P2_WINS);
            assertFalse(aWin && bWin, "coupled pair cannot both be WinAll");
            if (aWin && !termB) inFlightBacking += handler.STAKE();
            if (bWin && !termA) inFlightBacking += handler.STAKE();
        }

        uint256 totalFloat = legA.poolFree() + legA.poolLocked() + legB.poolFree() + legB.poolLocked();
        assertGe(
            totalFloat + inFlightBacking,
            2 * handler.INITIAL_POOL_PER_LEG(),
            "combined 2-leg operator float must never leak below initial deposit"
        );
    }

    function invariant_twoLegClockSkewAndSolvency() public view {
        uint64 tA = handler.tA();
        uint64 tB = handler.tB();
        uint64 diff = tA >= tB ? tA - tB : tB - tA;
        assertLe(diff, handler.S(), "clock skew must stay within S");

        uint256 liveStakesA;
        uint256 liveStakesB;
        uint256 n = handler.matchCount();
        for (uint256 i = 0; i < n; i++) {
            bytes32 id = handler.matchIds(i);
            (CrossChainGame.Status stA,,,, bool isP1A,,, uint128 stakeA,,,,,,,, uint8 outA,) = legA.matches(id);
            if (
                stA == CrossChainGame.Status.Funded || stA == CrossChainGame.Status.Locked
                    || stA == CrossChainGame.Status.Claiming
            ) {
                liveStakesA += stakeA;
            }
            if (legA.lateMirrorClaim(id)) {
                bool aWins = (outA == CertLib.HETERO_P1_WINS || outA == CertLib.TIMEOUT_P1_WINS) && isP1A;
                assertFalse(aWins, "legA lateMirrorClaim must never hold WinAll");
            }

            (CrossChainGame.Status stB,,,, bool isP1B,,, uint128 stakeB,,,,,,,, uint8 outB,) = legB.matches(id);
            if (
                stB == CrossChainGame.Status.Funded || stB == CrossChainGame.Status.Locked
                    || stB == CrossChainGame.Status.Claiming
            ) {
                liveStakesB += stakeB;
            }
            if (legB.lateMirrorClaim(id)) {
                bool bWins = (outB == CertLib.HETERO_P2_WINS || outB == CertLib.TIMEOUT_P2_WINS) && !isP1B;
                assertFalse(bWins, "legB lateMirrorClaim must never hold WinAll");
            }
        }

        assertEq(
            address(legA).balance,
            legA.poolFree() + legA.poolLocked() + legA.prizePoolWei() + liveStakesA
                + legA.withdrawable(handler.playerA()) + legA.withdrawable(treasuryA),
            "legA ETH balance must reconcile"
        );
        assertEq(
            address(legB).balance,
            legB.poolFree() + legB.poolLocked() + legB.prizePoolWei() + liveStakesB
                + legB.withdrawable(handler.playerB()) + legB.withdrawable(treasuryB),
            "legB ETH balance must reconcile"
        );
    }
}
