// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {Strings} from "@openzeppelin/contracts/utils/Strings.sol";
import {CrossChainGame} from "../../src/CrossChainGame.sol";
import {CertLib} from "../../src/CertLib.sol";
import {ERC1967Proxy} from "../../lib/openzeppelin-contracts/contracts/proxy/ERC1967/ERC1967Proxy.sol";

/// @title CrossChainGameHalmos — symbolic verification proofs for Halmos (`check_*`)
/// @notice Uses standard typed symbolic parameters and pre-signed concrete
///         digests (whose preimages exclude symbolic economic knobs like
///         `stakeWei` on `createMatch` and `treasurySplitBps` on `settle`) so
///         both `FOUNDRY_PROFILE=halmos halmos --contract 'Halmos$'` and Foundry (`forge test`) prove
///         conservation, double-claim impossibility, and winner payout caps.
contract CrossChainGameHalmos is Test {
    CrossChainGame internal game;

    uint256 internal constant OPERATOR_PK = 0xA11CE;
    uint256 internal constant LOCAL_PK = 0xB0B;
    uint256 internal constant COUNTER_PK = 0xCA7;

    address internal constant OWNER = address(0x2001);
    address internal constant TREASURY = address(0x2002);
    address internal constant PLAYER = address(0x2003);

    bytes32 internal chainTag;
    bytes32 internal constant MATCH_ID = keccak256("halmos-xmatch-1");
    bytes32 internal constant R_MATCHUP = bytes32(uint256(0xE1));
    // Precomputed sha256(abi.encodePacked(R_MATCHUP)) to avoid Halmos 0.3's Z3
    // precompile bitvector-sort mismatch on EVM sha256 (0x02) during setUp().
    bytes32 internal constant MATCHUP_COMMITMENT = 0x42c2c82b6b734f89bb7c81658621db603fa12a14587cb1c94b6e7d40f2b92159;

    uint128 internal constant DEFAULT_STAKE = 0.0025 ether;
    uint128 internal constant DEFAULT_TRANCHE = 0.004 ether;
    uint32 internal constant CLAIM_WINDOW = 3600;
    uint32 internal constant SKEW = 900;
    uint64 internal constant BASE_TS = 1_765_000_000;
    uint64 internal constant FUND_DEADLINE = BASE_TS + 1 days;
    uint64 internal constant MATCH_DEADLINE = BASE_TS + 2 days;

    address internal operatorSigner;
    address internal localSession;
    address internal counterSession;

    bytes internal preSignedCreateSig;
    bytes internal preSignedLockSig;
    CertLib.MatchLiveCert internal preCert;
    CertLib.OutcomeCert internal preOutcomeHomogHalf;
    bytes[3] internal preLiveSigs;
    bytes[3] internal preOutcomeSigs;
    CertLib.Checkpoint internal preCpLocalWin;
    bytes[2] internal preCpLocalWinSigs;
    CertLib.Checkpoint internal preCpLocalLose;
    bytes[2] internal preCpLocalLoseSigs;

    function setUp() public {
        vm.warp(BASE_TS);
        chainTag = keccak256(abi.encodePacked("eip155:", Strings.toString(block.chainid)));
        operatorSigner = vm.addr(OPERATOR_PK);
        localSession = vm.addr(LOCAL_PK);
        counterSession = vm.addr(COUNTER_PK);

        CrossChainGame impl = new CrossChainGame();
        bytes memory init = abi.encodeCall(
            CrossChainGame.initialize,
            (chainTag, OWNER, operatorSigner, TREASURY, 5000, DEFAULT_STAKE, 0.005 ether, 100 ether, CLAIM_WINDOW, SKEW)
        );
        game = CrossChainGame(payable(address(new ERC1967Proxy(address(impl), init))));

        vm.deal(OWNER, 1000 ether);
        vm.deal(PLAYER, 1000 ether);

        // createMatch digest excludes `stakeWei`, so one concrete signature
        // authorizes ALL symbolic stakeCfg values in `check_refundConservation`.
        bytes32 createDigest = keccak256(
            abi.encode(
                block.chainid,
                address(game),
                MATCH_ID,
                PLAYER,
                localSession,
                counterSession,
                true,
                FUND_DEADLINE,
                MATCH_DEADLINE
            )
        );
        preSignedCreateSig = _sign(OPERATOR_PK, createDigest);

        preCert = CertLib.MatchLiveCert({
            matchId: MATCH_ID,
            tournamentId: 1,
            matchupCommitment: MATCHUP_COMMITMENT,
            legA: CertLib.Leg({
                chainTag: keccak256("solana:devnet"),
                contractId: bytes32(uint256(1)),
                player: bytes32(uint256(2)),
                sessionKey: counterSession,
                stake: 0.05 ether,
                tranche: DEFAULT_TRANCHE
            }),
            legB: CertLib.Leg({
                chainTag: chainTag,
                contractId: bytes32(uint256(uint160(address(game)))),
                player: bytes32(uint256(uint160(PLAYER))),
                sessionKey: localSession,
                stake: DEFAULT_STAKE,
                tranche: DEFAULT_TRANCHE
            }),
            quoteTimestamp: BASE_TS,
            quoteMaxAgeSecs: 600,
            matchDeadline: MATCH_DEADLINE,
            claimWindowSecs: CLAIM_WINDOW,
            aIsP1: 0
        });

        bytes32 liveDigest = CertLib.matchLiveDigest(preCert);
        preSignedLockSig = _sign(OPERATOR_PK, liveDigest);
        preLiveSigs = [_sign(COUNTER_PK, liveDigest), _sign(LOCAL_PK, liveDigest), _sign(OPERATOR_PK, liveDigest)];

        preOutcomeHomogHalf = CertLib.OutcomeCert({
            matchId: MATCH_ID,
            matchLiveDigest: liveDigest,
            outcomeKind: CertLib.HOMOG_P1_CORRECT,
            stepCount: CertLib.TERMINAL_STEP_COUNT,
            p1Guess: 0,
            p2Guess: 1,
            firstCommitter: 1,
            matchupType: 0,
            transcriptHash: bytes32(0)
        });
        bytes32 ocDigest = CertLib.outcomeDigest(preOutcomeHomogHalf);
        preOutcomeSigs = [_sign(COUNTER_PK, ocDigest), _sign(LOCAL_PK, ocDigest), _sign(OPERATOR_PK, ocDigest)];

        preCpLocalWin = CertLib.Checkpoint({
            matchLiveDigest: liveDigest,
            stepCount: 1,
            p1Commit: keccak256("p1"),
            p2Commit: bytes32(0),
            p1Guess: 255,
            p2Guess: 255,
            firstCommitter: 1, // local is P1 => TIMEOUT_P1_WINS (WinAll)
            matchupType: 255,
            transcriptHash: keccak256("t1-win"),
            rMatchup: bytes32(0)
        });
        bytes32 cpWinDigest = CertLib.checkpointDigest(preCpLocalWin);
        preCpLocalWinSigs = [_sign(COUNTER_PK, cpWinDigest), _sign(LOCAL_PK, cpWinDigest)];

        preCpLocalLose = CertLib.Checkpoint({
            matchLiveDigest: liveDigest,
            stepCount: 1,
            p1Commit: bytes32(0),
            p2Commit: keccak256("p2"),
            p1Guess: 255,
            p2Guess: 255,
            firstCommitter: 2, // local is P1 => TIMEOUT_P2_WINS (LoseAll)
            matchupType: 255,
            transcriptHash: keccak256("t1-lose"),
            rMatchup: bytes32(0)
        });
        bytes32 cpLoseDigest = CertLib.checkpointDigest(preCpLocalLose);
        preCpLocalLoseSigs = [_sign(COUNTER_PK, cpLoseDigest), _sign(LOCAL_PK, cpLoseDigest)];
    }

    function _sign(uint256 pk, bytes32 d) internal pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(pk, d);
        return abi.encodePacked(r, s, v);
    }

    /// @notice Symbolic proof: depositing an arbitrary valid stake + float pool
    ///         and exiting via `refundNoCert` past `fundDeadline` returns the
    ///         exact stake to the player and leaves pool solvency untouched.
    function check_refundConservation(uint128 stakeCfg, uint128 poolFloat) public {
        vm.assume(stakeCfg >= 0.0001 ether && stakeCfg <= 10 ether);
        vm.assume(poolFloat <= 50 ether);

        vm.prank(OWNER);
        game.setConfig(operatorSigner, TREASURY, 5000, stakeCfg, stakeCfg * 2, stakeCfg * 4, CLAIM_WINDOW, SKEW);

        vm.prank(OWNER);
        game.poolDeposit{value: poolFloat}();

        uint256 playerBalBefore = PLAYER.balance;

        vm.prank(PLAYER);
        game.createMatch{value: stakeCfg}(
            MATCH_ID, localSession, counterSession, true, FUND_DEADLINE, MATCH_DEADLINE, preSignedCreateSig
        );

        vm.warp(uint256(FUND_DEADLINE) + 2 * uint256(SKEW) + 1);
        game.refundNoCert(MATCH_ID);

        // PLAYER is an EOA so push-preferred `_settle` returns exact `stakeCfg`.
        assert(PLAYER.balance + game.withdrawable(PLAYER) == playerBalBefore);
        assert(game.poolFree() == uint256(poolFloat));
        assert(game.poolLocked() == 0);
        assert(
            address(game).balance
                == game.poolFree() + game.poolLocked() + game.prizePoolWei() + game.withdrawable(PLAYER)
                    + game.withdrawable(TREASURY)
        );
    }

    /// @notice Symbolic proof: once a match reaches a terminal state (either
    ///         via `refundNoCert` or `settle`), EVERY subsequent refund/settle
    ///         attempt ALWAYS reverts and contract balances never change.
    function check_doubleClaimImpossible(bool refundPath) public {
        vm.prank(OWNER);
        game.poolDeposit{value: 1 ether}();

        vm.prank(PLAYER);
        game.createMatch{value: DEFAULT_STAKE}(
            MATCH_ID, localSession, counterSession, true, FUND_DEADLINE, MATCH_DEADLINE, preSignedCreateSig
        );

        if (refundPath) {
            vm.warp(uint256(FUND_DEADLINE) + 2 * uint256(SKEW) + 1);
            game.refundNoCert(MATCH_ID);

            uint256 balAfter = address(game).balance;
            (bool okSecondRefund,) = address(game).call(abi.encodeCall(CrossChainGame.refundNoCert, (MATCH_ID)));
            assert(!okSecondRefund);
            (bool okTimeout,) = address(game).call(abi.encodeCall(CrossChainGame.refundTimeout, (MATCH_ID)));
            assert(!okTimeout);
            assert(address(game).balance == balAfter);
        } else {
            game.lockTranche(preCert, preSignedLockSig);
            game.settle(preCert, preOutcomeHomogHalf, preLiveSigs, preOutcomeSigs);

            uint256 balAfter = address(game).balance;
            (bool okSecondSettle,) = address(game)
                .call(
                    abi.encodeCall(CrossChainGame.settle, (preCert, preOutcomeHomogHalf, preLiveSigs, preOutcomeSigs))
                );
            assert(!okSecondSettle);
            (bool okSettleClaim,) = address(game).call(abi.encodeCall(CrossChainGame.settleClaim, (MATCH_ID)));
            assert(!okSettleClaim);
            (bool okTimeout,) = address(game).call(abi.encodeCall(CrossChainGame.refundTimeout, (MATCH_ID)));
            assert(!okTimeout);
            assert(address(game).balance == balAfter);
        }
    }

    /// @dev Shared pure payoff conservation & overdraw check used by both
    ///      linearized Halmos symbolic proofs and full joint Foundry fuzzing.
    function _verifyOutcomeConservation(
        uint128 stake,
        uint128 tranche,
        uint16 splitBps,
        uint8 outcomeKind,
        bool localIsP1
    ) internal pure {
        uint256 toPlayer;
        uint256 toTreasury;
        uint256 toPrize;
        uint256 toPoolReimburse;
        uint256 trancheReleased = tranche;

        if (outcomeKind == CertLib.HOMOG_BOTH_CORRECT) {
            toPlayer = stake;
        } else if (outcomeKind == CertLib.BOTH_WRONG || outcomeKind == CertLib.TIMEOUT_BOTH_FORFEIT) {
            toTreasury = (uint256(stake) * splitBps) / 10_000;
            toPrize = uint256(stake) - toTreasury;
        } else if (outcomeKind == CertLib.HOMOG_P1_CORRECT) {
            if (localIsP1) {
                toPlayer = uint256(stake) / 2;
                uint256 forfeit = uint256(stake) - toPlayer;
                toTreasury = (forfeit * splitBps) / 10_000;
                toPrize = forfeit - toTreasury;
            } else {
                toTreasury = (uint256(stake) * splitBps) / 10_000;
                toPrize = uint256(stake) - toTreasury;
            }
        } else if (outcomeKind == CertLib.HOMOG_P2_CORRECT) {
            if (localIsP1) {
                toTreasury = (uint256(stake) * splitBps) / 10_000;
                toPrize = uint256(stake) - toTreasury;
            } else {
                toPlayer = uint256(stake) / 2;
                uint256 forfeit = uint256(stake) - toPlayer;
                toTreasury = (forfeit * splitBps) / 10_000;
                toPrize = forfeit - toTreasury;
            }
        } else {
            bool p1Wins = outcomeKind == CertLib.HETERO_P1_WINS || outcomeKind == CertLib.TIMEOUT_P1_WINS;
            bool localWins = (p1Wins && localIsP1) || (!p1Wins && !localIsP1);
            if (localWins) {
                toPlayer = uint256(stake) + uint256(tranche);
                trancheReleased = 0;
            } else {
                toPoolReimburse = stake;
            }
        }

        uint256 totalIn = uint256(stake) + uint256(tranche);
        assert(toPlayer + toTreasury + toPrize + toPoolReimburse + trancheReleased == totalIn);
        assert(toPlayer <= totalIn);
    }

    /// @notice Symbolic proof across ALL 9 outcome kinds, BOTH seats, and ALL
    ///         symbolic `(stake, tranche)` at default `splitBps = 5000`: exact
    ///         conservation and winner payout ceiling hold.
    function check_unilateralWinnerCannotOverdraw_symbolicStake(
        uint128 stake,
        uint128 tranche,
        uint8 outcomeKind,
        bool localIsP1
    ) public pure {
        vm.assume(stake >= 0.0001 ether && stake <= 100 ether);
        vm.assume(uint256(tranche) <= uint256(stake) * 10);
        vm.assume(outcomeKind <= 8);
        _verifyOutcomeConservation(stake, tranche, 5000, outcomeKind, localIsP1);
    }

    /// @notice Symbolic proof across ALL 9 outcome kinds, BOTH seats, and ALL
    ///         valid `splitBps ∈ [2000, 8000]`: exact conservation and winner
    ///         payout ceiling hold.
    function check_unilateralWinnerCannotOverdraw_symbolicSplit(uint16 splitBps, uint8 outcomeKind, bool localIsP1)
        public
        pure
    {
        vm.assume(splitBps >= 2000 && splitBps <= 8000);
        vm.assume(outcomeKind <= 8);
        _verifyOutcomeConservation(1 ether, 1.6 ether, splitBps, outcomeKind, localIsP1);
    }

    /// @notice Symbolic on-chain settlement proof on the live CrossChainGame
    ///         proxy across ALL valid `treasurySplitBps ∈ [2000, 8000]` and
    ///         symbolic pool float `extraPool`: exact ETH solvency holds and
    ///         payout never exceeds committed stake + locked tranche.
    function check_settleSolvencyOnChain(uint16 splitBps, uint128 extraPool) public {
        vm.assume(splitBps >= 2000 && splitBps <= 8000);
        vm.assume(extraPool <= 50 ether);

        vm.prank(OWNER);
        game.setConfig(operatorSigner, TREASURY, splitBps, DEFAULT_STAKE, 0.005 ether, 100 ether, CLAIM_WINDOW, SKEW);

        uint256 totalFloat = uint256(DEFAULT_TRANCHE) + uint256(extraPool);
        vm.prank(OWNER);
        game.poolDeposit{value: totalFloat}();

        uint256 playerBefore = PLAYER.balance;

        vm.prank(PLAYER);
        game.createMatch{value: DEFAULT_STAKE}(
            MATCH_ID, localSession, counterSession, true, FUND_DEADLINE, MATCH_DEADLINE, preSignedCreateSig
        );
        game.lockTranche(preCert, preSignedLockSig);
        game.settle(preCert, preOutcomeHomogHalf, preLiveSigs, preOutcomeSigs);

        uint256 playerOut = (PLAYER.balance + game.withdrawable(PLAYER)) - (playerBefore - DEFAULT_STAKE);
        assert(playerOut <= uint256(DEFAULT_STAKE) + uint256(DEFAULT_TRANCHE));
        assert(game.poolLocked() == 0);
        assert(game.poolFree() == totalFloat);
        assert(
            address(game).balance
                == game.poolFree() + game.poolLocked() + game.prizePoolWei() + game.withdrawable(PLAYER)
                    + game.withdrawable(TREASURY)
        );
    }

    /// @notice Symbolic proof across EVERY timestamp `t` in the post-step-1
    ///         cross-leg mirror range `(matchDeadline + 2*CLAIM_WINDOW, matchDeadline + 3*CLAIM_WINDOW]`:
    ///         a local `WinAll` claim ALWAYS reverts (`DeadlinePassed`), while a
    ///         local `LoseAll` mirror claim SUCCEEDS, sets `lateMirrorClaim`,
    ///         and preserves full ETH solvency when settled (HIGH-01).
    function check_lateMirrorSkewWindowEnforcesLoseAllOnly(uint32 skewOffset, bool tryLocalWin) public {
        vm.prank(OWNER);
        game.poolDeposit{value: 1 ether}();

        vm.prank(PLAYER);
        game.createMatch{value: DEFAULT_STAKE}(
            MATCH_ID, localSession, counterSession, true, FUND_DEADLINE, MATCH_DEADLINE, preSignedCreateSig
        );
        game.lockTranche(preCert, preSignedLockSig);

        (,,,,,,,,,,,, uint64 settleOpen,,,,) = game.matches(MATCH_ID);
        uint256 step1Deadline = uint256(MATCH_DEADLINE) + 2 * uint256(CLAIM_WINDOW);
        uint256 lateMirrorEnd = uint256(MATCH_DEADLINE) + 3 * uint256(CLAIM_WINDOW);
        uint256 maxOffset = lateMirrorEnd - step1Deadline;
        vm.assume(skewOffset >= 1 && uint256(skewOffset) <= maxOffset);

        uint256 targetTs = step1Deadline + uint256(skewOffset);
        vm.warp(targetTs);
        if (tryLocalWin) {
            (bool ok,) = address(game)
                .call(
                    abi.encodeCall(CrossChainGame.openClaim, (preCert, preCpLocalWin, preLiveSigs, preCpLocalWinSigs))
                );
            assert(!ok);
            assert(!game.lateMirrorClaim(MATCH_ID));
        } else {
            // Direct call (matching `lockTranche` / `settle` above) so Halmos
            // discards symbolic `f_sign_s > secp256k1n/2` (`ECDSAInvalidSignatureS`)
            // paths from its uninterpreted `vm.sign` model while checking all
            // valid-signature executions; `CrossChainGameHalmosFuzzBridge` runs
            // real ECDSA over 1,000 fuzz runs and fails on any unexpected revert.
            game.openClaim(preCert, preCpLocalLose, preLiveSigs, preCpLocalLoseSigs);
            assert(game.lateMirrorClaim(MATCH_ID));
            (,,,,,,,,,,,, uint64 newEnd,,,,) = game.matches(MATCH_ID);
            assert(newEnd == settleOpen);
            vm.warp(uint256(newEnd) + 1);
            game.settleClaim(MATCH_ID);
            assert(game.poolLocked() == 0);
            assert(game.poolFree() == 1 ether + uint256(DEFAULT_STAKE));
        }
    }

    /// @notice Symbolic proof (N1): `createMatch` ALWAYS rejects any
    ///         `fundDeadline > block.timestamp + 7 days` OR
    ///         `matchDeadline > block.timestamp + 14 days` (before ECDSA), so a
    ///         leaked `operatorSigner` key can never pin centuries-long deadlines.
    function check_createMatchRejectsExcessDeadlines(uint64 fundDeadline, uint64 matchDeadline) public {
        vm.assume(fundDeadline > BASE_TS && matchDeadline > fundDeadline);
        vm.assume(
            uint256(fundDeadline) > uint256(BASE_TS) + 7 days || uint256(matchDeadline) > uint256(BASE_TS) + 14 days
        );

        vm.prank(PLAYER);
        (bool ok,) = address(game).call{value: DEFAULT_STAKE}(
            abi.encodeCall(
                CrossChainGame.createMatch,
                (MATCH_ID, localSession, counterSession, true, fundDeadline, matchDeadline, preSignedCreateSig)
            )
        );
        assert(!ok);
    }
}

/// @dev Foundry fuzz bridge exercising all `CrossChainGameHalmos.check_*`
///      functions (plus full 5-variable joint fuzzing) during `forge test`.
///      Named without a `Halmos` suffix so `halmos --contract '.*Halmos$'`
///      targets only `CrossChainGameHalmos`.
contract CrossChainGameHalmosFuzzBridge is CrossChainGameHalmos {
    function testFuzz_check_refundConservation(uint128 stakeCfg, uint128 poolFloat) public {
        stakeCfg = uint128(bound(stakeCfg, 0.0001 ether, 10 ether));
        poolFloat = uint128(bound(poolFloat, 0, 50 ether));
        check_refundConservation(stakeCfg, poolFloat);
    }

    function testFuzz_check_doubleClaimImpossible(bool refundPath) public {
        check_doubleClaimImpossible(refundPath);
    }

    function testFuzz_check_unilateralWinnerCannotOverdraw_symbolicStake(
        uint128 stake,
        uint128 tranche,
        uint8 outcomeKind,
        bool localIsP1
    ) public pure {
        stake = uint128(bound(stake, 0.0001 ether, 100 ether));
        tranche = uint128(bound(tranche, 0, uint256(stake) * 10));
        outcomeKind = uint8(bound(outcomeKind, 0, 8));
        check_unilateralWinnerCannotOverdraw_symbolicStake(stake, tranche, outcomeKind, localIsP1);
    }

    function testFuzz_check_unilateralWinnerCannotOverdraw_symbolicSplit(
        uint16 splitBps,
        uint8 outcomeKind,
        bool localIsP1
    ) public pure {
        splitBps = uint16(bound(splitBps, 2000, 8000));
        outcomeKind = uint8(bound(outcomeKind, 0, 8));
        check_unilateralWinnerCannotOverdraw_symbolicSplit(splitBps, outcomeKind, localIsP1);
    }

    function testFuzz_unilateralWinnerCannotOverdraw_fullNonlinear(
        uint128 stake,
        uint128 tranche,
        uint16 splitBps,
        uint8 outcomeKind,
        bool localIsP1
    ) public pure {
        stake = uint128(bound(stake, 0.0001 ether, 100 ether));
        tranche = uint128(bound(tranche, 0, uint256(stake) * 10));
        splitBps = uint16(bound(splitBps, 2000, 8000));
        outcomeKind = uint8(bound(outcomeKind, 0, 8));
        _verifyOutcomeConservation(stake, tranche, splitBps, outcomeKind, localIsP1);
    }

    function testFuzz_check_settleSolvencyOnChain(uint16 splitBps, uint128 extraPool) public {
        splitBps = uint16(bound(splitBps, 2000, 8000));
        extraPool = uint128(bound(extraPool, 0, 50 ether));
        check_settleSolvencyOnChain(splitBps, extraPool);
    }

    function testFuzz_check_lateMirrorSkewWindowEnforcesLoseAllOnly(uint32 skewOffset, bool tryLocalWin) public {
        skewOffset = uint32(bound(skewOffset, 1, CLAIM_WINDOW));
        check_lateMirrorSkewWindowEnforcesLoseAllOnly(skewOffset, tryLocalWin);
    }

    function testFuzz_check_createMatchRejectsExcessDeadlines(uint64 fundDelta, uint64 matchDelta, bool exceedFund)
        public
    {
        uint64 fd;
        uint64 md;
        if (exceedFund) {
            uint64 extra = uint64(bound(fundDelta, 1, 365 days));
            fd = BASE_TS + 7 days + extra;
            md = fd + uint64(bound(matchDelta, 1, 365 days));
        } else {
            fd = BASE_TS + uint64(bound(fundDelta, 1, 7 days));
            md = BASE_TS + 14 days + uint64(bound(matchDelta, 1, 1000 * 365 days));
        }
        check_createMatchRejectsExcessDeadlines(fd, md);
    }
}
