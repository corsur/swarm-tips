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
    address public lockOperator;
    RevertingCrossChainPlayer public hostilePlayer;

    uint128 public constant STAKE = 0.0025 ether;
    uint128 public constant MAX_TRANCHE = 0.005 ether;
    bytes32 public constant R_MATCHUP = bytes32(uint256(0xE1));

    struct MatchMeta {
        address playerAddr;
        bool playerIsP1;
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

    constructor(CrossChainGame game_, address owner_, address treasury_, address lockOperator_) {
        game = game_;
        owner = owner_;
        treasury = treasury_;
        lockOperator = lockOperator_;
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
            claimWindowSecs: mm.claimWindowSecs,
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
        MatchMeta storage m = meta[id];
        address playerAddr = useHostile ? address(hostilePlayer) : player;
        uint64 nowTs = uint64(vm.getBlockTimestamp());
        uint64 fundDeadline = nowTs + 1 days;
        uint64 matchDeadline = nowTs + 2 days;
        m.playerAddr = playerAddr;
        m.playerIsP1 = playerIsP1;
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

    function createOnly(bool useHostile, bool playerIsP1) external {
        if (game.paused()) return;
        _createFunded(useHostile, playerIsP1);
    }

    function createAndLock(uint128 trancheSeed, bool useHostile, bool playerIsP1) external {
        if (game.paused()) return;
        uint128 tranche = uint128(bound(trancheSeed, 1, game.maxTrancheWei()));
        bool newWindow = vm.getBlockTimestamp() >= uint256(game.trancheWindowStart()) + 1 days;
        uint256 windowLocked = newWindow ? 0 : game.trancheLockedInWindow();
        if (windowLocked + tranche > game.dailyTrancheCapWei()) return;

        bytes32 id = _createFunded(useHostile, playerIsP1);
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
                || nowTs + 2 * uint256(matchSkew) > fundDeadline || nowTs >= matchDeadline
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
        // into `(fundDeadline - 2*matchSkew, fundDeadline]`!
        uint128 tranche = uint128(bound(trancheSeed, 1, mm.maxTrancheAtCreate));
        uint256 exclusiveStart = uint256(fundDeadline) - 2 * uint256(matchSkew) + 1;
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
        if (vm.getBlockTimestamp() + 2 * uint256(matchSkew) > uint256(fundDeadline)) {
            vm.prank(game.operatorSigner());
            try game.lockTranche(cert, opSig) {
                ghost_operatorSignerBypassedLockGuard++;
                return;
            } catch {}
        }

        vm.prank(lockOperator);
        game.lockTranche(cert, opSig);
    }

    function settleOne(uint256 idx, uint8 rawKind) external {
        if (openMatches.length == 0) return;
        idx = bound(idx, 0, openMatches.length - 1);
        bytes32 id = openMatches[idx];
        (CrossChainGame.Status status,,,, bool isP1, bool localEq,,,,, uint64 matchDeadline,,,,,,) = game.matches(id);
        if (status != CrossChainGame.Status.Locked && status != CrossChainGame.Status.Claiming) return;

        uint8 kind = rawKind % 9;
        bool p1Wins = kind == CertLib.HETERO_P1_WINS || kind == CertLib.TIMEOUT_P1_WINS;
        bool p2Wins = kind == CertLib.HETERO_P2_WINS || kind == CertLib.TIMEOUT_P2_WINS;
        bool isLoseAll = (p1Wins && !isP1) || (p2Wins && isP1);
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

        uint256 disputeClose = uint256(matchDeadline) + 7 * uint256(mm.claimWindowSecs);
        if (!isLoseAll && vm.getBlockTimestamp() > disputeClose) {
            // CHAIN-1 / F-01: ANY non-LoseAll settle() (WinAll, KeepStake, HalfBack,
            // ForfeitToTreasury) MUST revert DeadlinePassed past D + 7*W and
            // MUST NEVER override Claiming(LoseAll).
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
            cp = _checkpoint(liveDigest, step, bytes32(uint256(1)));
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
        CertLib.Checkpoint memory cp = _checkpoint(liveDigest, nextStep, bytes32(uint256(1)));
        uint8 rawOutcome = CertLib.deriveClaimOutcome(cp);
        bool isLateMirror = game.lateMirrorClaim(id);
        uint8 capped = (isLateMirror && _isWinAll(rawOutcome, isP1)) ? CertLib.HOMOG_BOTH_CORRECT : rawOutcome;
        uint256 stepEnd = uint256(matchDeadline) + (uint256(nextStep) + 1) * uint256(mm.claimWindowSecs);
        if (nowTs > stepEnd) {
            bool prevWinAll = _isWinAll(bestOutcome, isP1);
            bool newWinAll = _isWinAll(capped, isP1);
            bool newLoseAll = _isLoseAll(capped, isP1);
            if (prevWinAll && !newWinAll) {
                // Branch A (F-01): WinAll -> non-WinAll downgrade allowed up to D + 7*W.
            } else if (newLoseAll) {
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
    }

    /// @dev Counterparty double-signs at the same stepCount -> counter-equivocation slashing.
    function submitCounterEquivocationOne(uint256 idx, uint8 stepSeed) external {
        if (openMatches.length == 0) return;
        idx = bound(idx, 0, openMatches.length - 1);
        bytes32 id = openMatches[idx];
        (CrossChainGame.Status status,,,,,, bool counterEq,,,, uint64 matchDeadline,,,,,,) = game.matches(id);
        MatchMeta memory mm = meta[id];
        uint256 disputeEnd = uint256(matchDeadline) + 7 * uint256(mm.claimWindowSecs);
        if (status != CrossChainGame.Status.Locked && status != CrossChainGame.Status.Claiming) return;
        if (counterEq || vm.getBlockTimestamp() > disputeEnd) return;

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

    function warp(uint256 deltaSeed) external {
        uint256 delta = bound(deltaSeed, 1 minutes, 3 days);
        vm.warp(vm.getBlockTimestamp() + delta);
    }

    function fundPool(uint96 amount) external {
        uint256 amt = bound(amount, 0, 0.015 ether);
        vm.deal(owner, amt);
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
    }

    /// Per-match signer and maxTranche snapshots remain pinned to creation-time
    /// values across arbitrary live `setConfig` rotations and cuts (A1 / A2 / N1).
    function invariant_perMatchSignerAndTrancheSnapshotsImmutable() public view {
        uint256 n = handler.createdCount();
        for (uint256 i = 0; i < n; i++) {
            bytes32 id = keccak256(abi.encode("inv", i));
            (,,,,,,,, uint256 opPkAtCreate, uint128 maxTrancheAtCreate) = handler.meta(id);
            assertEq(
                game.matchOperatorSigner(id), vm.addr(opPkAtCreate), "matchOperatorSigner snapshot must stay pinned"
            );
            assertEq(game.matchMaxTrancheWei(id), maxTrancheAtCreate, "matchMaxTrancheWei snapshot must stay pinned");
        }
    }
}
